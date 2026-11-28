//! Fetch web pages with scoped site cookies and persist extracted article assets.
use anyhow::{Context as _, Result, ensure};
use getnotic_document_core::{
    model::{Block, BlockKind, Document, Marks, RichText},
    paste::web_document,
};
use std::{
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
};
use url::Url;

pub(crate) const WECHAT_HOST: &str = "mp.weixin.qq.com";
const ARTICLE_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) enum Capture {
    Page(Document),
    NeedsBrowser,
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => match ip.octets() {
            [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0 | 168, ..]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _] => false,
            _ => true,
        },
        IpAddr::V6(ip) => match ip.segments() {
            [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] => false,
            [0x2000..=0x3fff, ..] => true,
            _ => false,
        },
    }
}

#[derive(Debug)]
pub(crate) struct PublicResolver;

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if addresses.iter().all(|socket| public_ip(socket.ip())) {
            Ok(addresses)
        } else {
            Err(ureq::Error::HostNotFound)
        }
    }
}

pub(crate) fn safe_source(mut url: Url) -> Url {
    url.set_query(None);
    url.set_fragment(None);
    url
}

pub(crate) fn fetch(url: &str, cancel: &AtomicBool) -> Result<Capture> {
    let agent =
        ureq::Agent::with_parts(fetch_config(), DefaultConnector::default(), PublicResolver);
    let session =
        getnotic_engine::link_download::site_cookies::WebSession::load(&Url::parse(url)?)?;
    fetch_with(
        &agent,
        proxy_agent().as_ref(),
        url,
        session.as_ref(),
        cancel,
    )
}

pub(crate) fn fetch_config() -> ureq::config::Config {
    request_config(None)
}

fn request_config(proxy: Option<ureq::Proxy>) -> ureq::config::Config {
    ureq::Agent::config_builder()
        .middleware(getnotic_ai::network::observe)
        .proxy(proxy)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
}

pub(crate) fn proxy_agent() -> Option<ureq::Agent> {
    let proxy = ureq::Proxy::try_from_env()?;
    Some(ureq::Agent::new_with_config(request_config(Some(proxy))))
}

pub(crate) fn request_agent<'a>(
    direct: &'a ureq::Agent,
    proxied: Option<&'a ureq::Agent>,
    url: &Url,
) -> &'a ureq::Agent {
    // A proxy resolves the target itself; never give it arbitrary page or image hosts.
    if url.scheme() == "https"
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some("x.com" | "pbs.twimg.com" | WECHAT_HOST | "mmbiz.qpic.cn")
        )
    {
        proxied.unwrap_or(direct)
    } else {
        direct
    }
}

pub(crate) fn fetch_with(
    agent: &ureq::Agent,
    proxied: Option<&ureq::Agent>,
    url: &str,
    session: Option<&getnotic_engine::link_download::site_cookies::WebSession>,
    cancel: &AtomicBool,
) -> Result<Capture> {
    fetch_with_cookie_provider(
        agent,
        proxied,
        url,
        |target| session.and_then(|session| session.header(target)),
        cancel,
    )
}

pub(crate) fn fetch_with_cookie_provider(
    agent: &ureq::Agent,
    proxied: Option<&ureq::Agent>,
    url: &str,
    mut cookie_for: impl FnMut(&Url) -> Option<String>,
    cancel: &AtomicBool,
) -> Result<Capture> {
    let initial_url = Url::parse(url)?;
    let mut url = initial_url.clone();
    let mut send_cookies = true;
    let mut sent_site_cookies = false;
    let mut retried_without_cookies = false;
    let mut redirects = 0;
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled");
        getnotic_engine::link_download::validate_url(url.as_str())
            .map_err(|_| anyhow::anyhow!("Invalid web address"))?;
        let route = request_agent(agent, proxied, &url);
        let mut request = route
            .get(url.as_str())
            .header("Accept", "text/html, application/xhtml+xml");
        if url.host_str() == Some(WECHAT_HOST) {
            request = request.header("User-Agent", ARTICLE_USER_AGENT);
        }
        let cookie = send_cookies.then(|| cookie_for(&url)).flatten();
        let authenticated = cookie.is_some();
        sent_site_cookies |= authenticated;
        if let Some(cookie) = cookie {
            let mut value = ureq::http::HeaderValue::from_str(&cookie)
                .map_err(|_| getnotic_engine::link_download::Failure::SiteCookiesInvalid)?;
            value.set_sensitive(true);
            request = request.header(ureq::http::header::COOKIE, value);
        }
        let response = request.call().map_err(|error| {
            let reason = match error {
                ureq::Error::HostNotFound => "dns",
                ureq::Error::Timeout(_) => "timeout",
                ureq::Error::Io(_) | ureq::Error::ConnectionFailed => "connection",
                ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "tls",
                _ => "protocol",
            };
            log::info!(
                "web_capture event=page_request_failed reason={reason} proxy={}",
                !std::ptr::eq(route, agent)
            );
            anyhow::anyhow!(getnotic_i18n::tr("Could not read the public web page"))
        })?;
        let mut response = response;
        log::info!(
            "web_capture event=page_response status={} proxy={} site_cookies={authenticated}",
            response.status().as_u16(),
            !std::ptr::eq(route, agent)
        );
        match response.status().as_u16() {
            301 | 302 | 303 | 307 | 308 => {
                ensure!(redirects < 5, "Too many redirects");
                let next = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .context("Invalid redirect")?;
                let next = url.join(next)?;
                ensure!(
                    url.scheme() != "https" || next.scheme() == "https",
                    "Insecure redirect"
                );
                url = next;
                redirects += 1;
                continue;
            }
            401 | 403 if authenticated => {
                return Err(getnotic_engine::link_download::Failure::SiteCookiesRejected.into());
            }
            401 | 403 => return Ok(Capture::NeedsBrowser),
            200..=299 => {}
            status => anyhow::bail!("HTTP {status}"),
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        ensure!(
            matches!(
                content_type
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "text/html" | "application/xhtml+xml"
            ),
            "The link did not return an HTML page"
        );
        let charset = content_type
            .split(';')
            .skip(1)
            .find_map(|p| {
                let (key, value) = p.trim().split_once('=')?;
                key.eq_ignore_ascii_case("charset")
                    .then_some(value.trim().trim_matches(['\'', '"']))
            })
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()));
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "HTML is larger than 4 MiB");
        let (html, _, _) = charset.unwrap_or(encoding_rs::UTF_8).decode(&bytes);
        if let Some(doc) = web_document(&html, &safe_source(url.clone())) {
            return Ok(Capture::Page(doc));
        }
        if sent_site_cookies && !retried_without_cookies {
            // Some sites return an empty or login shell for stale cookies even
            // though the same article is still public without a session.
            log::info!("web_capture event=page_retry_without_site_cookies");
            send_cookies = false;
            url = initial_url.clone();
            retried_without_cookies = true;
            redirects = 0;
            continue;
        }
        return Ok(Capture::NeedsBrowser);
    }
}

pub(crate) fn import_html(path: &Path, url: &str) -> Result<Document> {
    ensure!(
        path.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "html" | "htm")),
        "Choose an HTML file"
    );
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "HTML is larger than 4 MiB");
    parse_html(&String::from_utf8_lossy(&bytes), url)
}

pub(crate) fn parse_html(html: &str, url: &str) -> Result<Document> {
    web_document(html, &safe_source(Url::parse(url)?)).context("No page content found")
}

pub(crate) fn remove_cached_images(cached: &std::collections::HashMap<String, PathBuf>) {
    for path in cached.values() {
        let _ = std::fs::remove_file(path);
    }
}

pub(crate) fn save(mut doc: Document, url: &str, cancel: &AtomicBool) -> Result<(String, String)> {
    let url = safe_source(Url::parse(url)?);
    ensure!(!doc.plain_text().trim().is_empty(), "No page content found");
    // Reuse the saved site session for same-origin article assets.
    let session = getnotic_engine::link_download::site_cookies::WebSession::load(&url)?;
    if doc
        .asset_sources()
        .iter()
        .any(|src| src.starts_with("data:image/"))
    {
        validate_embedded_images(&mut doc.blocks);
        getnotic_document_editor::editor::image::localize_pasted_images(&mut doc.blocks);
    }
    let agent =
        ureq::Agent::with_parts(fetch_config(), DefaultConnector::default(), PublicResolver);
    let proxied = proxy_agent();
    let start = Instant::now();
    let mut remaining = 32 * 1024 * 1024;
    let mut attempts = 0;
    let mut cached = std::collections::HashMap::new();
    let mut image_count = 0;
    let mut saved_count = 0;
    localize_remote_images(&mut doc.blocks, &mut |src| {
        image_count += 1;
        if let Some(path) = cached.get(src) {
            saved_count += 1;
            return Some(PathBuf::clone(path));
        }
        if attempts >= 32 || remaining == 0 || cancel.load(Ordering::Relaxed) {
            return None;
        }
        let timeout = Duration::from_secs(25)
            .checked_sub(start.elapsed())?
            .min(Duration::from_secs(8));
        attempts += 1;
        let (bytes, ext) = fetch_image(
            &agent,
            proxied.as_ref(),
            session.as_ref(),
            url.as_str(),
            src,
            remaining.min(4 * 1024 * 1024),
            timeout,
        )?;
        remaining -= bytes.len();
        let path = getnotic_document_editor::editor::image::store_image(&bytes, ext).ok()?;
        cached.insert(src.to_owned(), path.clone());
        saved_count += 1;
        Some(path)
    });
    log::info!(
        "web_capture event=images remote={image_count} attempts={attempts} saved={saved_count}"
    );
    if cancel.load(Ordering::Relaxed) {
        remove_cached_images(&cached);
        anyhow::bail!("Cancelled");
    }
    doc.blocks.push(Block::text(&format!("Source: {url}")));
    let result = (|| {
        let mut store = getnotic_document_core::store::Store::open()?;
        store.create_from(&doc)
    })();
    let id = match result {
        Ok(id) => id,
        Err(error) => {
            remove_cached_images(&cached);
            return Err(error);
        }
    };
    Ok((id, doc.title.text))
}

pub(crate) fn fetch_image(
    agent: &ureq::Agent,
    proxied: Option<&ureq::Agent>,
    session: Option<&getnotic_engine::link_download::site_cookies::WebSession>,
    referer: &str,
    src: &str,
    limit: usize,
    timeout: Duration,
) -> Option<(Vec<u8>, &'static str)> {
    let mut url = Url::parse(src).ok()?;
    if url.scheme() == "http" {
        // Upgrade legacy article image URLs before requesting them.
        url.set_scheme("https").ok()?;
    }
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    getnotic_document_core::paste::normalize_web_image_url(&mut url);
    let start = Instant::now();
    let mut redirects = 0;
    let mut response = loop {
        let mut request = request_agent(agent, proxied, &url)
            .get(url.as_str())
            .config()
            .timeout_global(Some(timeout.checked_sub(start.elapsed())?))
            .build()
            .header("Accept", "image/png, image/jpeg, image/webp")
            .header("Referer", referer);
        if let Some(cookie) = session.and_then(|session| session.header(&url)) {
            let value = ureq::http::HeaderValue::from_str(&cookie).ok()?;
            request = request.header(ureq::http::header::COOKIE, value);
        }
        let response = request.call().ok()?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) || redirects >= 3 {
            break response;
        }
        url = url
            .join(response.headers().get("location")?.to_str().ok()?)
            .ok()?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        url.set_fragment(None);
        redirects += 1;
    };
    image_response(
        response.status().as_u16(),
        response.body_mut().as_reader(),
        limit,
    )
}

pub(crate) fn image_response(
    status: u16,
    reader: impl Read,
    limit: usize,
) -> Option<(Vec<u8>, &'static str)> {
    if status != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > limit {
        return None;
    }
    let format = image::guess_format(&bytes).ok()?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::WebP => "webp",
        _ => return None,
    };
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
        .into_dimensions()
        .ok()?;
    if !(w > 1 && h > 1 && w <= 4096 && h <= 4096) {
        return None;
    }
    if ext == "webp" {
        // Use the same local formats as the manual editor.
        let decoded = image::load_from_memory_with_format(&bytes, format).ok()?;
        return encode_webp_asset(decoded, limit);
    }
    Some((bytes, ext))
}

pub(crate) fn encode_webp_asset(
    decoded: image::DynamicImage,
    limit: usize,
) -> Option<(Vec<u8>, &'static str)> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    if decoded.color().has_alpha() {
        decoded.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
        let bytes = bytes.into_inner();
        return (bytes.len() <= limit).then_some((bytes, "png"));
    }
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88)
        .encode_image(&decoded)
        .ok()?;
    let bytes = bytes.into_inner();
    (bytes.len() <= limit).then_some((bytes, "jpg"))
}

pub(crate) fn localize_remote_images(
    blocks: &mut [Block],
    resolve: &mut impl FnMut(&str) -> Option<PathBuf>,
) {
    for block in blocks {
        localize_remote_images(&mut block.children, resolve);
        if let BlockKind::Table(table) = &mut block.kind {
            for cell in table.rows.iter_mut().flatten() {
                localize_remote_images(&mut cell.blocks, resolve);
            }
        }
        let BlockKind::Image { src, caption, .. } = &mut block.kind else {
            continue;
        };
        if !src.starts_with("http://") && !src.starts_with("https://") {
            continue;
        }
        if let Some(path) = resolve(src) {
            *src = path.to_string_lossy().into_owned();
        } else {
            let mut text = RichText::default();
            text.push(
                caption.as_deref().unwrap_or("Image"),
                Marks {
                    link: Some(src.clone()),
                    ..Default::default()
                },
            );
            block.kind = BlockKind::Text;
            block.text = text;
        }
    }
}

pub(crate) fn validate_embedded_images(blocks: &mut Vec<Block>) {
    use base64::Engine as _;
    blocks.retain_mut(|block| {
        validate_embedded_images(&mut block.children);
        if let BlockKind::Table(table) = &mut block.kind {
            for cell in table.rows.iter_mut().flatten() {
                validate_embedded_images(&mut cell.blocks);
            }
        }
        let BlockKind::Image { src, .. } = &block.kind else {
            return true;
        };
        if !src.starts_with("data:image/") {
            return true;
        }
        let Some((mime, payload)) = src
            .strip_prefix("data:image/")
            .and_then(|s| s.split_once(";base64,"))
        else {
            return false;
        };
        let format = match mime {
            "jpeg" => image::ImageFormat::Jpeg,
            "png" => image::ImageFormat::Png,
            _ => return false,
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload) else {
            return false;
        };
        image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
            .into_dimensions()
            .is_ok_and(|(w, h)| w > 0 && h > 0 && w <= 4096 && h <= 4096)
    });
}
