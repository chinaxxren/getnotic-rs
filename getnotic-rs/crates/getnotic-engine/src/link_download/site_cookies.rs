use super::{Failure, Request};
use std::io::Write;
use tempfile::NamedTempFile;

const HEADER: &str = "# Netscape HTTP Cookie File";
const HTTP_ONLY: &str = "#HttpOnly_";
const MAX_BROWSER_COOKIES: usize = 256;
const MAX_BROWSER_COOKIE_BYTES: usize = 48 * 1024;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserCookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub secure: bool,
    pub http_only: bool,
    pub host_only: bool,
    #[serde(default)]
    pub expiration_date: Option<f64>,
}
const MAX_BROWSER_EXPORT_BYTES: usize = 2 * 1024 * 1024;

fn host(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let url::Host::Domain(host) = url.host()? else {
        return None;
    };
    (url.scheme() == "https"
        && host.contains('.')
        && !host.ends_with('.')
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| host.to_owned())
}

fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    request_path.starts_with(cookie_path)
        && (request_path.len() == cookie_path.len()
            || cookie_path.ends_with('/')
            || request_path.as_bytes().get(cookie_path.len()) == Some(&b'/'))
}

pub fn supports(url: &str) -> bool {
    host(url).is_some()
}

fn scoped(input: &str, host: &str, now: u64) -> Result<String, Failure> {
    let mut lines = input.lines();
    if !matches!(lines.next(), Some(HEADER | "# HTTP Cookie File")) {
        return Err(Failure::SiteCookiesInvalid);
    }
    let mut out = format!("{HEADER}\n");
    for line in lines {
        let (prefix, line) = if let Some(line) = line.strip_prefix(HTTP_ONLY) {
            (HTTP_ONLY, line)
        } else if line.trim().is_empty() || line.starts_with('#') {
            continue;
        } else {
            ("", line)
        };
        let fields: Vec<_> = line.split('\t').collect();
        let [domain, subdomains, path, secure, expiry, name, value] = fields.as_slice() else {
            return Err(Failure::SiteCookiesInvalid);
        };
        let domain = domain.to_ascii_lowercase();
        let expiry = if expiry.is_empty() {
            0
        } else {
            expiry
                .parse::<u64>()
                .map_err(|_| Failure::SiteCookiesInvalid)?
        };
        let matches = match (*subdomains, domain.strip_prefix('.')) {
            ("FALSE", None) => host == domain,
            ("TRUE", Some(parent)) => {
                host == parent || host.strip_suffix(parent).is_some_and(|p| p.ends_with('.'))
            }
            _ => false,
        };
        if matches
            && (expiry == 0 || expiry > now)
            && path.starts_with('/')
            && matches!(*secure, "TRUE" | "FALSE")
            && !name.is_empty()
            && !name
                .bytes()
                .any(|b| b.is_ascii_control() || matches!(b, b' ' | b'=' | b';'))
            && !value.bytes().any(|b| b.is_ascii_control() || b == b';')
            && !path.bytes().any(|b| b.is_ascii_control())
        {
            // Narrow inherited cookies to this host and never send them over HTTP.
            out.push_str(&format!(
                "{prefix}{host}\tFALSE\t{path}\tTRUE\t{expiry}\t{name}\t{value}\n"
            ));
        }
    }
    if out.len() == HEADER.len() + 1 {
        return Err(Failure::SiteCookiesInvalid);
    }
    Ok(out)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn entry(host: &str) -> Result<keyring::Entry, Failure> {
    crate::secrets::entry(&format!("media-site-cookies:{host}"))
        .map_err(|_| Failure::SiteCookiesStorage)
}

pub fn update_from_browser(url: &str, cookies: &[BrowserCookie]) -> Result<(), Failure> {
    let host = host(url).ok_or(Failure::SiteCookiesInvalid)?;
    if cookies.is_empty() {
        return remove(url);
    }

    let cookies = browser_cookie_jar(url, cookies)?;
    entry(&host)?
        .set_password(&cookies)
        .map_err(|_| Failure::SiteCookiesStorage)
}

fn browser_cookie_jar(url: &str, cookies: &[BrowserCookie]) -> Result<String, Failure> {
    let host = host(url).ok_or(Failure::SiteCookiesInvalid)?;
    if cookies.is_empty() || cookies.len() > MAX_BROWSER_COOKIES {
        return Err(Failure::SiteCookiesInvalid);
    }
    let page = url::Url::parse(url).map_err(|_| Failure::SiteCookiesInvalid)?;
    let now = now();
    let mut input = format!("{HEADER}\n");
    for cookie in cookies {
        let domain = cookie.domain.trim_start_matches('.').to_ascii_lowercase();
        let host_matches = host == domain
            || host
                .strip_suffix(&domain)
                .is_some_and(|prefix| prefix.ends_with('.'));
        if domain.is_empty()
            || domain.ends_with('.')
            || domain.contains(['/', '\\', ':', '@'])
            || !host_matches
            || (cookie.host_only && host != domain)
            || !cookie.path.starts_with('/')
            || !path_matches(page.path(), &cookie.path)
            || cookie
                .name
                .bytes()
                .any(|b| b.is_ascii_control() || matches!(b, b' ' | b'=' | b';' | b'\t'))
            || cookie.name.is_empty()
            || cookie
                .value
                .bytes()
                .any(|b| b.is_ascii_control() || b == b';')
        {
            return Err(Failure::SiteCookiesInvalid);
        }
        let expiry = match cookie.expiration_date {
            Some(expiry) if expiry.is_finite() && expiry > now as f64 => expiry.floor() as u64,
            Some(_) => continue,
            None => 0,
        };
        let domain_field = if cookie.host_only {
            domain
        } else {
            format!(".{domain}")
        };
        if cookie.http_only {
            input.push_str(HTTP_ONLY);
        }
        input.push_str(&format!(
            "{domain_field}\t{}\t{}\tTRUE\t{expiry}\t{}\t{}\n",
            if cookie.host_only { "FALSE" } else { "TRUE" },
            cookie.path,
            cookie.name,
            cookie.value
        ));
        if input.len() > MAX_BROWSER_COOKIE_BYTES {
            return Err(Failure::SiteCookiesInvalid);
        }
    }
    scoped(&input, &host, now).map_err(|_| Failure::SiteCookiesInvalid)
}

pub fn remove(url: &str) -> Result<(), Failure> {
    let host = host(url).ok_or(Failure::SiteCookiesInvalid)?;
    match entry(&host)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(Failure::SiteCookiesStorage),
    }
}

/// Only explicitly imported cookies, scoped to the original HTTPS origin.
pub struct WebSession {
    origin: url::Origin,
    cookies: String,
}

impl WebSession {
    pub fn load(url: &url::Url) -> Result<Option<Self>, Failure> {
        let Some(host) = host(url.as_str()) else {
            return Ok(None);
        };
        let Ok(cookies) = entry(&host)?.get_password() else {
            return Ok(None);
        };
        let cookies = scoped(&cookies, &host, now()).map_err(|_| Failure::SiteCookiesRejected)?;
        Ok(Some(Self {
            origin: url.origin(),
            cookies,
        }))
    }

    /// Create an origin-scoped session from a bounded Netscape export without
    /// persisting it. Used only by the ignored local verification test.
    pub fn from_netscape(url: &url::Url, input: &str) -> Result<Self, Failure> {
        if input.len() > MAX_BROWSER_EXPORT_BYTES {
            return Err(Failure::SiteCookiesInvalid);
        }
        let host = host(url.as_str()).ok_or(Failure::SiteCookiesInvalid)?;
        let cookies = scoped(input, &host, now()).map_err(|_| Failure::SiteCookiesInvalid)?;
        Ok(Self {
            origin: url.origin(),
            cookies,
        })
    }

    pub fn header(&self, target: &url::Url) -> Option<String> {
        if target.origin() != self.origin
            || !target.username().is_empty()
            || target.password().is_some()
        {
            return None;
        }
        let mut cookies: Vec<_> = self
            .cookies
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let path = fields.nth(2)?;
                let expires = fields.nth(1)?.parse::<u64>().ok()?;
                let name = fields.next()?;
                let value = fields.next()?;
                let rest = target.path().strip_prefix(path)?;
                if (expires != 0 && expires <= now())
                    || !(rest.is_empty() || path.ends_with('/') || rest.starts_with('/'))
                {
                    return None;
                }
                Some((path.len(), format!("{name}={value}")))
            })
            .collect();
        cookies.sort_by_key(|(len, _)| std::cmp::Reverse(*len));
        (!cookies.is_empty()).then(|| {
            cookies
                .into_iter()
                .map(|(_, pair)| pair)
                .collect::<Vec<_>>()
                .join("; ")
        })
    }
}

pub(super) fn for_request(request: &Request) -> Result<Option<NamedTempFile>, Failure> {
    if request.cookie.is_some() {
        return Ok(None);
    }
    prepare(&request.url, now(), |host| {
        // Public downloads still work without an installed/unlocked credential store.
        entry(host).ok()?.get_password().ok()
    })
}

fn prepare(
    url: &str,
    now: u64,
    read: impl FnOnce(&str) -> Option<String>,
) -> Result<Option<NamedTempFile>, Failure> {
    let Some(host) = host(url) else {
        return Ok(None);
    };
    let Some(cookies) = read(&host) else {
        return Ok(None);
    };
    let cookies = scoped(&cookies, &host, now).map_err(|_| Failure::SiteCookiesRejected)?;
    let mut file = NamedTempFile::new().map_err(|_| Failure::SiteCookiesStorage)?;
    file.write_all(cookies.as_bytes())
        .map_err(|_| Failure::SiteCookiesStorage)?;
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_session_only_applies_to_matching_origin_and_cookie_path() {
        let start = url::Url::parse("https://example.test/article").unwrap();
        let session = WebSession {
            origin: start.origin(),
            cookies: format!(
                "{HEADER}\nexample.test\tFALSE\t/\tTRUE\t0\tsession\tfixture\n#HttpOnly_example.test\tFALSE\t/article\tTRUE\t0\tnarrow\tfixture\nexample.test\tFALSE\t/\tTRUE\t1\told\tfixture\n"
            ),
        };
        assert_eq!(
            session.header(&start).as_deref(),
            Some("narrow=fixture; session=fixture")
        );
        assert_eq!(
            session.header(&start.join("/articles").unwrap()).as_deref(),
            Some("session=fixture")
        );
        for target in [
            "https://other.example.test/article",
            "https://example.test:444/article",
            "http://example.test/article",
        ] {
            assert!(session.header(&url::Url::parse(target).unwrap()).is_none());
        }
    }

    #[test]
    fn browser_export_session_is_ephemeral_and_scoped_to_its_page_origin() {
        let page = url::Url::parse("https://media.example.test/article").unwrap();
        let input = format!("{HEADER}\nmedia.example.test\tFALSE\t/\tTRUE\t0\tsession\tfixture\n");
        let session = WebSession::from_netscape(&page, &input).unwrap();
        assert_eq!(session.header(&page).as_deref(), Some("session=fixture"));
        assert!(
            session
                .header(&url::Url::parse("https://other.example.test/article").unwrap())
                .is_none()
        );
        assert!(matches!(
            WebSession::from_netscape(
                &page,
                &format!("{HEADER}\nother.example.test\tFALSE\t/\tTRUE\t0\tx\ty\n")
            ),
            Err(Failure::SiteCookiesInvalid)
        ));
    }

    #[test]
    fn browser_cookie_update_keeps_only_cookies_applicable_to_the_page() {
        let url = "https://news.example.test/article/123";
        let jar = browser_cookie_jar(
            url,
            &[
                BrowserCookie {
                    domain: ".example.test".into(),
                    path: "/".into(),
                    name: "parent".into(),
                    value: "fixture".into(),
                    secure: false,
                    http_only: true,
                    host_only: false,
                    expiration_date: None,
                },
                BrowserCookie {
                    domain: "news.example.test".into(),
                    path: "/article".into(),
                    name: "article".into(),
                    value: "fixture".into(),
                    secure: true,
                    http_only: false,
                    host_only: true,
                    expiration_date: None,
                },
            ],
        )
        .unwrap();
        assert!(jar.contains("#HttpOnly_news.example.test\tFALSE\t/\tTRUE\t0\tparent\tfixture"));
        assert!(jar.contains("news.example.test\tFALSE\t/article\tTRUE\t0\tarticle\tfixture"));
        assert!(
            !jar.contains("example.test\tTRUE"),
            "cookies are narrowed to the page host"
        );
        assert_eq!(
            browser_cookie_jar(
                url,
                &[BrowserCookie {
                    domain: "other.test".into(),
                    path: "/".into(),
                    name: "session".into(),
                    value: "not-for-this-page".into(),
                    secure: true,
                    http_only: false,
                    host_only: true,
                    expiration_date: None,
                }]
            )
            .unwrap_err(),
            Failure::SiteCookiesInvalid
        );
    }

    #[test]
    fn import_keeps_only_applicable_cookies_and_narrows_their_scope() {
        let input = format!(
            "{HEADER}\r\n#HttpOnly_.example.test\tTRUE\t/watch\tFALSE\t0\tsession\towned\r\nexample.test\tFALSE\t/\tTRUE\t0\tparent_only\tx\r\nother.example.test\tFALSE\t/\tTRUE\t0\tother\tx\r\nnotexample.test\tFALSE\t/\tTRUE\t0\tunrelated\tx\r\n.media.example.test\tTRUE\t/\tTRUE\t1\texpired\tx\r\n"
        );
        let cookies = scoped(&input, "media.example.test", 2).unwrap();
        assert_eq!(
            cookies,
            format!(
                "{HEADER}\n#HttpOnly_media.example.test\tFALSE\t/watch\tTRUE\t0\tsession\towned\n"
            )
        );
        assert!(scoped(&cookies, "other.example.test", 2).is_err());
        assert!(scoped(&input, "badexample.test", 2).is_err());
        assert!(!supports("http://media.example.test/watch"));
        assert!(!supports("https://127.0.0.1/watch"));
        assert_eq!(
            host("https://MEDIA.example.test/other"),
            Some("media.example.test".into())
        );
    }

    #[test]
    fn tasks_reuse_only_their_host_and_drop_the_working_copy() {
        let read = |host: &str| {
            (host == "media.example.test").then(|| {
                format!("{HEADER}\nmedia.example.test\tFALSE\t/\tTRUE\t5\tsession\tfixture\n")
            })
        };
        for path in ["first", "second"] {
            let file = prepare(&format!("https://media.example.test/{path}"), 1, read)
                .unwrap()
                .unwrap();
            let path = file.path().to_owned();
            assert!(
                std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("\tsession\tfixture\n")
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                    0
                );
            }
            drop(file);
            assert!(!path.exists());
        }
        for url in [
            "https://other.example.test",
            "https://child.media.example.test",
            "http://media.example.test",
        ] {
            assert!(prepare(url, 1, read).unwrap().is_none());
        }
        assert_eq!(
            prepare("https://media.example.test", 5, read).unwrap_err(),
            Failure::SiteCookiesRejected
        );
    }
}
