use getnotic_engine::link_download::site_cookies::BrowserCookie;
use serde::Deserialize;
use smol::{
    Task, Timer,
    future::race,
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use std::{io, time::Duration};
const PORT: u16 = 48631;
const EXTENSION_ORIGIN: &str = "chrome-extension://dgjnhlnenoemcnheodmceegomhjjcogb";
const MAX_BODY: usize = 56 * 1024;
const MAX_HEADERS: usize = 8192;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Capture {
    WebLink {
        url: String,
        #[serde(default)]
        cookies: Option<Vec<BrowserCookie>>,
    },
    Media {
        url: String,
        #[serde(default)]
        cookies: Option<Vec<BrowserCookie>>,
    },
}

pub(super) type Delivery = (Capture, async_channel::Sender<u16>);

pub(super) struct Bridge {
    _server: Task<()>,
}

impl Bridge {
    pub fn start() -> io::Result<(Self, async_channel::Receiver<Delivery>)> {
        Self::listen(PORT)
    }

    fn listen(port: u16) -> io::Result<(Self, async_channel::Receiver<Delivery>)> {
        let listener = TcpListener::try_from(std::net::TcpListener::bind((
            std::net::Ipv4Addr::LOCALHOST,
            port,
        ))?)?;
        Self::serve(listener)
    }

    fn serve(listener: TcpListener) -> io::Result<(Self, async_channel::Receiver<Delivery>)> {
        let port = listener.local_addr()?.port();
        let (send, receive) = async_channel::bounded(1);
        let server = smol::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                race(
                    async {
                        let _ = handle(&mut stream, port, &send).await;
                    },
                    async {
                        Timer::after(Duration::from_secs(8)).await;
                    },
                )
                .await;
            }
        });
        Ok((Self { _server: server }, receive))
    }
}

async fn respond(stream: &mut TcpStream, code: u16, origin: Option<&str>) -> io::Result<()> {
    let cors = origin.map_or_else(String::new, |origin| format!(
        "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Methods: POST\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nAccess-Control-Expose-Headers: X-GetNotic-Capture\r\nX-GetNotic-Capture: 1\r\n"
    ));
    let reason = match code {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        409 => "Conflict",
        413 => "Content Too Large",
        _ => "Unavailable",
    };
    stream.write_all(format!("HTTP/1.1 {code} {reason}\r\n{cors}Cache-Control: no-store\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_accepts_only_expected_extension_and_validated_site_cookies() {
        let listener =
            TcpListener::try_from(std::net::TcpListener::bind("127.0.0.1:0").unwrap()).unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let (_bridge, receive) = Bridge::serve(listener).unwrap();
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(3)))
                .http_status_as_error(false)
                .build(),
        );
        let origin = EXTENSION_ORIGIN;
        let other = "chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let request = |sender: &str, body: &str| {
            agent
                .post(format!("{root}/capture"))
                .header("Origin", sender)
                .header("Content-Type", "application/json")
                .send(body)
                .unwrap()
                .status()
                .as_u16()
        };
        let public_media = r#"{"kind":"media","url":"https://example.test"}"#;
        assert_eq!(request("https://example.test", public_media), 403);
        assert_eq!(request(other, public_media), 403);
        let probe = agent
            .options(format!("{root}/capture"))
            .header("Origin", origin)
            .call()
            .unwrap();
        assert_eq!(probe.status().as_u16(), 204);
        assert_eq!(probe.headers().get("X-GetNotic-Capture").unwrap(), "1");
        assert_eq!(
            request(
                origin,
                r#"{"kind":"media","url":"https://example.test","cookies":[{"name":"session"}]}"#
            ),
            400
        );
        let worker = smol::spawn(async move {
            let (capture, reply) = receive.recv().await.unwrap();
            assert!(
                matches!(capture, Capture::WebLink { url, cookies: None } if url == "https://example.test")
            );
            reply.send(202).await.unwrap();
            let (capture, reply) = receive.recv().await.unwrap();
            assert!(
                matches!(capture, Capture::Media { url, cookies: Some(cookies) } if url == "https://example.test" && cookies.len() == 1 && cookies[0].value == "fixture")
            );
            reply.send(202).await.unwrap();
        });
        assert_eq!(
            request(
                origin,
                r#"{"kind":"web_link","url":"https://example.test"}"#
            ),
            202
        );
        assert_eq!(
            request(
                origin,
                r#"{"kind":"web","url":"https://example.test","html":"<main>Fixture</main>"}"#
            ),
            400
        );
        assert_eq!(
            request(
                origin,
                r#"{"kind":"media","url":"https://example.test","cookies":[{"domain":"example.test","path":"/","name":"session","value":"fixture","secure":true,"httpOnly":true,"hostOnly":true}] }"#
            ),
            202
        );
        smol::block_on(worker);
    }
}

async fn handle(
    stream: &mut TcpStream,
    port: u16,
    send: &async_channel::Sender<Delivery>,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    let (end, length, origin) = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        bytes.extend_from_slice(&chunk[..n]);
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut req = httparse::Request::new(&mut headers);
        let end = match req.parse(&bytes) {
            Ok(httparse::Status::Complete(end)) if end <= MAX_HEADERS => end,
            Ok(httparse::Status::Partial) if bytes.len() < MAX_HEADERS => continue,
            _ => return respond(stream, 400, None).await,
        };
        let header = |name: &str| {
            let mut matches = req
                .headers
                .iter()
                .filter(|header| header.name.eq_ignore_ascii_case(name));
            let value = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            std::str::from_utf8(value.value).ok()
        };
        let Some(origin) = header("origin").filter(|origin| *origin == EXTENSION_ORIGIN) else {
            return respond(stream, 403, None).await;
        };
        let origin = Some(origin);
        if header("host") != Some(format!("127.0.0.1:{port}").as_str())
            || req.path != Some("/capture")
            || req
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("transfer-encoding"))
        {
            return respond(stream, 400, origin).await;
        }
        if req.method == Some("OPTIONS") {
            return respond(stream, 204, origin).await;
        }
        if req.method != Some("POST")
            || req.headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case("cookie")
                    || h.name.eq_ignore_ascii_case("authorization")
            })
        {
            return respond(stream, 403, origin).await;
        }
        if header("content-type") != Some("application/json") {
            return respond(stream, 400, origin).await;
        }
        let Some(length) = header("content-length").and_then(|n| n.parse::<usize>().ok()) else {
            return respond(stream, 400, origin).await;
        };
        if length > MAX_BODY {
            return respond(stream, 413, origin).await;
        }
        break (end, length, origin.unwrap().to_owned());
    };
    if bytes.len() > end + length {
        return respond(stream, 400, Some(&origin)).await;
    }
    // Bytes already read after the header are part of the body.
    let initial = bytes.len();
    bytes.resize(end + length, 0);
    stream.read_exact(&mut bytes[initial..]).await?;
    let Ok(capture) = serde_json::from_slice::<Capture>(&bytes[end..]) else {
        return respond(stream, 400, Some(&origin)).await;
    };
    let (reply, result) = async_channel::bounded(1);
    let code = if send.try_send((capture, reply)).is_ok() {
        result.recv().await.unwrap_or(503)
    } else {
        503
    };
    respond(stream, code, Some(&origin)).await
}
