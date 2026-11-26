//! Platform-specific HTML extraction informed by the ChubbySkills capture flows.
use super::*;
use serde::Deserialize as _;
use serde_json::Value;
use url::Url;

pub(super) fn find_node(root: &Handle, mut matches: impl FnMut(&Handle) -> bool) -> Option<Handle> {
    let mut nodes = vec![root.clone()];
    while let Some(node) = nodes.pop() {
        if matches(&node) {
            return Some(node);
        }
        nodes.extend(node.children.borrow().iter().rev().cloned());
    }
    None
}

pub(super) fn x_post(body: &Handle, source: &Url) -> Option<(Handle, Handle)> {
    let (_, status) = source.path().split_once("/status/")?;
    let id = status.split('/').next()?;
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let article = find_node(body, |node| {
        tag(node).as_deref() == Some("article")
            && find_node(node, |anchor| {
                attr(anchor, "href")
                    .and_then(|href| source.join(&href).ok())
                    .is_some_and(|url| {
                        url.host_str() == source.host_str()
                            && url
                                .path()
                                .split_once("/status/")
                                .is_some_and(|(_, path)| path.split('/').next() == Some(id))
                    })
            })
            .is_some()
    })?;
    let content = find_node(&article, |node| {
        attr(node, "data-testid").as_deref() == Some("tweetText")
            || (attr(node, "dir").as_deref() == Some("auto")
                && has_own_class(node, "whitespace-pre-wrap"))
    })?;
    Some((article, content))
}

pub(super) fn x_document(article: &Handle, content: &Handle, source: &Url) -> Option<Document> {
    let mut blocks = Vec::new();
    container(
        content,
        &Ctx {
            preserve_lines: true,
            ..Ctx::default()
        },
        &mut blocks,
    );
    blocks.retain(|block| {
        !matches!(block.kind, BlockKind::Text) || !block.text.text.trim().is_empty()
    });
    for block in &mut blocks {
        if matches!(block.kind, BlockKind::Text)
            && let Some(rest) = block.text.text.strip_prefix("· ")
            && !rest.trim().is_empty()
        {
            block.kind = BlockKind::Bullet;
            block.text = block.text.slice("· ".len()..block.text.text.len());
        }
    }
    let title: String = blocks
        .iter()
        .find(|block| !block.text.text.trim().is_empty())?
        .text
        .text
        .trim()
        .chars()
        .take(80)
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut nodes = vec![article.clone()];
    while let Some(node) = nodes.pop() {
        if tag(&node).as_deref() == Some("img")
            && let Some(src) = attr(&node, "src").and_then(|src| source.join(&src).ok())
            && src.host_str() == Some("pbs.twimg.com")
            && src.path().starts_with("/media/")
            && seen.insert(src)
        {
            blocks.extend(image(&node));
        }
        nodes.extend(node.children.borrow().iter().rev().cloned());
    }
    Some(Document {
        blocks,
        title: RichText::plain(title),
        ..Default::default()
    })
}

fn initial_state(html: &str) -> Option<Value> {
    let (_, expression) = html.split_once("window.__INITIAL_STATE__")?;
    let expression = expression.trim_start().strip_prefix('=')?.trim_start();
    if !expression.starts_with('{') {
        return None;
    }
    let mut data = Vec::new();
    let bytes = expression.as_bytes();
    let (mut index, mut depth, mut quoted, mut escaped) = (0, 0usize, false, false);
    while index < bytes.len() {
        let byte = bytes[index];
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => depth = depth.checked_sub(1)?,
                b'u' if bytes[index..].starts_with(b"undefined") => {
                    data.extend_from_slice(b"null");
                    index += "undefined".len();
                    continue;
                }
                _ => {}
            }
        }
        data.push(byte);
        if depth == 0 {
            return Value::deserialize(&mut serde_json::Deserializer::from_slice(&data)).ok();
        }
        index += 1;
    }
    None
}

pub(super) fn xiaohongshu(
    html: &str,
    url: &Url,
    metadata: impl Fn(&str) -> Option<String>,
) -> Option<Document> {
    let id = url.path().trim_end_matches('/').rsplit('/').next()?;
    let state = initial_state(html);
    let notes = state
        .as_ref()
        .and_then(|state| state.pointer("/note/noteDetailMap"));
    let note = notes
        .and_then(|notes| notes.get(id))
        .and_then(|entry| entry.get("note"));
    let desc = note
        .and_then(|note| note["desc"].as_str())
        .filter(|text| !text.trim().is_empty());
    let mut blocks: Vec<Block> = if let Some(desc) = desc {
        desc.lines()
            .filter(|line| !line.trim().is_empty())
            .map(Block::text)
            .collect()
    } else {
        let desc = metadata("og:description")?;
        if desc.trim().is_empty() {
            return None;
        }
        vec![
            Block::text("网页仅提供预览 / Page preview"),
            Block::text(&desc),
        ]
    };
    let title = note
        .and_then(|note| note["title"].as_str())
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| metadata("og:title"))
        .unwrap_or_default();
    let mut images: Vec<&str> = note
        .and_then(|note| note["imageList"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|image| {
            ["urlDefault", "url"]
                .iter()
                .find_map(|key| image[key].as_str().filter(|url| !url.is_empty()))
                .or_else(|| {
                    image["infoList"]
                        .as_array()?
                        .iter()
                        .find_map(|info| info["url"].as_str())
                })
        })
        .collect();
    let cover = metadata("og:image");
    if images.is_empty() {
        images.extend(cover.as_deref());
    }
    let mut seen = std::collections::HashSet::new();
    for src in images {
        if let Ok(mut src) = url.join(src)
            && src.scheme() == "https"
            && src.username().is_empty()
            && src.password().is_none()
        {
            normalize_web_image_url(&mut src);
            if seen.insert(src.clone()) {
                blocks.push(Block::new(
                    BlockKind::Image {
                        src_kind: "src".into(),
                        src: src.into(),
                        width: None,
                        height: None,
                        caption: None,
                        crop: None,
                    },
                    RichText::default(),
                ));
            }
        }
    }
    let title: String = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect();
    Some(Document {
        blocks,
        title: RichText::plain(if title.is_empty() {
            "xiaohongshu.com"
        } else {
            &title
        }),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_selects_article_container_and_rejects_block_pages() {
        let url = Url::parse("https://mp.weixin.qq.com/s/fixture").unwrap();
        let html = r#"<h1 id="activity-name">文章标题</h1><div id="js_content" style="visibility: hidden; opacity: 0;"><p>正文</p><p style="visibility:hidden">隐藏推荐</p>
            <img data-src="https://mmbiz.qpic.cn/test/0"></div><p>推荐关注</p>"#;
        let doc = web_document(html, &url).unwrap();
        assert_eq!(doc.title.text, "文章标题");
        assert_eq!(doc.plain_text(), "正文");
        assert_eq!(doc.asset_sources(), ["https://mmbiz.qpic.cn/test/0"]);
        assert!(web_document("<main>请在微信客户端打开</main>", &url).is_none());
    }

    #[test]
    fn x_selects_target_post_from_streamed_html_and_preserves_lines() {
        let url = Url::parse("https://x.com/ada/status/123").unwrap();
        let html = r#"<meta property="og:title" content="Ada on X"><h1>Post</h1>
            <div hidden><article><div dir="auto" class="whitespace-pre-wrap">导言
第二行 <a href="https://example.com/ref">项目</a>
· 第一项
· 第二项</div><a href="/ada/status/123/photo/1"><img src="https://pbs.twimg.com/media/picture"></a></article>
            <article><div dir="auto" class="whitespace-pre-wrap">不相关评论</div><a href="/bob/status/456">链接</a></article></div>"#;
        let doc = web_document(html, &url).unwrap();
        let md = crate::markdown::export(&doc, &Default::default()).text;
        assert!(
            md.contains("第二行 [项目](https://example.com/ref)"),
            "{md}"
        );
        assert!(md.contains("- 第一项\n- 第二项"), "{md}");
        assert!(!md.contains("不相关评论"));
        assert_eq!(
            doc.asset_sources(),
            ["https://pbs.twimg.com/media/picture?format=jpg&name=large"]
        );
    }

    #[test]
    fn xiaohongshu_uses_exact_note_id_and_labels_metadata_preview() {
        let url = Url::parse("https://www.xiaohongshu.com/explore/123").unwrap();
        let html = r#"<meta property="og:description" content="预览内容"><script>
            window.__INITIAL_STATE__ = {"unused":undefined,"note":{"noteDetailMap":{
            "456":{"note":{"desc":"其他笔记"}},
            "123":{"note":{"title":"标题","desc":"正文里保留 undefined { 字符}\n第二段",
            "imageList":[{"urlDefault":"https://sns-webpic.xhscdn.com/photo"}]}}}}};</script>"#;
        let doc = web_document(html, &url).unwrap();
        assert_eq!(doc.title.text, "标题");
        assert_eq!(doc.plain_text(), "正文里保留 undefined { 字符}\n第二段");
        assert_eq!(doc.asset_sources(), ["https://sns-webpic.xhscdn.com/photo"]);
        let other = url.join("/explore/789").unwrap();
        let doc = web_document(html, &other).unwrap();
        assert!(doc.plain_text().starts_with("网页仅提供预览"));
    }
}
