//! In-memory diagnostics for existing HTTP traffic.
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use ureq::http::{Request, Response};
use ureq::middleware::MiddlewareNext;
use ureq::{Agent, Body, Error, SendBody};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpNotice {
    Slow,
    Timeout,
    ConnectionFailed,
}

static LAST_NOTICE: Mutex<Option<(Instant, HttpNotice)>> = Mutex::new(None);

pub fn recent_notice() -> Option<HttpNotice> {
    LAST_NOTICE
        .lock()
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(5))
        .map(|(_, notice)| notice)
}

pub fn default_agent() -> Agent {
    Agent::new_with_config(Agent::config_builder().middleware(observe).build())
}

pub fn observe(request: Request<SendBody>, next: MiddlewareNext) -> Result<Response<Body>, Error> {
    let remote = !getnotic_core::access::is_loopback_url(&request.uri().to_string());
    let started = Instant::now();
    let result = next.handle(request);
    if remote && let Some(notice) = classify(&result, started.elapsed()) {
        *LAST_NOTICE.lock() = Some((Instant::now(), notice));
    }
    result
}

fn classify(result: &Result<Response<Body>, Error>, elapsed: Duration) -> Option<HttpNotice> {
    match result {
        Err(Error::Timeout(_)) => Some(HttpNotice::Timeout),
        Err(Error::Io(err)) if err.kind() == std::io::ErrorKind::TimedOut => {
            Some(HttpNotice::Timeout)
        }
        Err(
            Error::HostNotFound
            | Error::ConnectionFailed
            | Error::ConnectProxyFailed(_)
            | Error::Io(_),
        ) => Some(HttpNotice::ConnectionFailed),
        // Time to response headers includes server work, so call this a slow response.
        Ok(response) if response.status().is_success() && elapsed >= Duration::from_secs(3) => {
            Some(HttpNotice::Slow)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn business_status_codes_are_not_transport_failures() {
        assert_eq!(
            classify(
                &Err(Error::Io(std::io::ErrorKind::TimedOut.into())),
                Duration::ZERO
            ),
            Some(HttpNotice::Timeout)
        );
        for status in [401, 404, 429, 500] {
            assert_eq!(
                classify(&Err(Error::StatusCode(status)), Duration::from_secs(5)),
                None
            );
        }
        assert_eq!(
            classify(&Err(Error::ConnectionFailed), Duration::ZERO),
            Some(HttpNotice::ConnectionFailed)
        );
    }
}
