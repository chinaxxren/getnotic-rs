use std::{cell::Cell, fmt};
use uuid::Uuid;

thread_local! {
    static RUN_ID: Cell<Option<Uuid>> = const { Cell::new(None) };
}

/// Correlate synchronous work on a single download worker, without retaining task data.
pub fn with_download_run<T>(id: Uuid, work: impl FnOnce() -> T) -> T {
    struct Reset(Option<Uuid>);
    impl Drop for Reset {
        fn drop(&mut self) {
            RUN_ID.set(self.0);
        }
    }
    let _reset = Reset(RUN_ID.replace(Some(id)));
    work()
}

pub fn download_event(details: fmt::Arguments<'_>) {
    if let Some(id) = RUN_ID.get() {
        log::info!(target: "getnotic_engine::link_download", "run_id={id} {details}");
    }
}

// Do not emit raw downloader output: it can contain signed URLs and profile paths.
pub(super) fn stderr_signals(stderr: &str) -> impl fmt::Debug {
    let stderr = stderr.to_ascii_lowercase();
    const SIGNALS: &[(&str, &str)] = &[
        ("http error 401", "http_401"),
        ("http error 403", "http_403"),
        ("http error 404", "http_404"),
        ("http error 429", "http_429"),
        ("http error 503", "http_503"),
        ("confirm you're not a bot", "bot_challenge"),
        ("sign in", "sign_in"),
        ("private video", "private_video"),
        ("members-only", "members_only"),
        ("age-restricted", "age_restricted"),
        ("failed to decrypt", "cookie_decryption"),
        ("cookie database", "cookie_database"),
        ("failed to load cookies", "cookie_load"),
        ("keychain", "keychain"),
        ("keyring", "keyring"),
        ("no supported javascript runtime", "missing_js_runtime"),
        ("signature solving failed", "signature_challenge"),
        ("older than 90 days", "old_downloader"),
        ("requested format is not available", "format_unavailable"),
        ("unsupported url", "unsupported_url"),
        ("certificate verify failed", "tls_certificate"),
        ("timed out", "network_timeout"),
    ];
    SIGNALS
        .iter()
        .filter_map(|&(needle, label)| stderr.contains(needle).then_some(label))
        .collect::<Vec<_>>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_signals_never_include_raw_downloader_output() {
        let signals = format!(
            "{:?}",
            stderr_signals(
                "ERROR: HTTP Error 403: https://example.test/video?token=SECRET\nWARNING: failed to decrypt /home/user/Browser Profile/Cookies\nAuthorization: PRIVATE"
            )
        );
        assert_eq!(signals, r#"["http_403", "cookie_decryption"]"#);
        assert_eq!(
            format!("{:?}", stderr_signals("unrecognized sensitive text")),
            "[]"
        );
    }
}
