//! GetNotic QR login transport. UI owns presentation and polling cadence.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::time::{Duration, Instant};

pub const DEFAULT_BASE_URL: &str = "https://getnotic.com";

#[derive(Clone, Debug, Deserialize)]
pub struct QrSession {
    pub session_id: String,
    #[serde(default)]
    pub qr_code: String,
    #[serde(default)]
    pub expires_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct QrStatus {
    pub status: String,
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiResponse<T> {
    success: bool,
    #[serde(default)]
    message: Option<String>,
    data: Option<T>,
}

#[derive(Debug, thiserror::Error)]
pub enum QrLoginError {
    #[error("QR login timed out")]
    Timeout,
    #[error("QR login expired")]
    Expired,
    #[error("QR login failed: {0}")]
    Failed(String),
    #[error(transparent)]
    Transport(#[from] anyhow::Error),
}

/// Polls until the server returns a token. The callback runs after each poll.
pub fn wait_for_token(
    base_url: &str,
    session: &QrSession,
    timeout: Duration,
    mut on_status: impl FnMut(&QrStatus),
) -> Result<String, QrLoginError> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let status = poll_qr(base_url, &session.session_id).map_err(QrLoginError::Transport)?;
        on_status(&status);
        match status.status.to_ascii_lowercase().as_str() {
            "authorized" | "confirmed" | "success" => {
                return status.token.filter(|v| !v.trim().is_empty()).ok_or_else(|| {
                    QrLoginError::Failed("server confirmed login without a token".into())
                });
            }
            "expired" => return Err(QrLoginError::Expired),
            "failed" | "rejected" => return Err(QrLoginError::Failed(status.status)),
            _ => std::thread::sleep(Duration::from_secs(2)),
        }
    }
    Err(QrLoginError::Timeout)
}

pub fn qr_status_message(error: &QrLoginError) -> String {
    match error {
        QrLoginError::Timeout => "QR code expired. Click Retry to sign in again.".into(),
        QrLoginError::Expired => "QR code expired. Click Retry to sign in again.".into(),
        QrLoginError::Failed(message) => format!("QR login failed: {message}"),
        QrLoginError::Transport(error) => format!("QR login unavailable: {error}"),
    }
}

pub fn create_qr(base_url: &str, device_info: &str) -> Result<QrSession> {
    let url = format!("{}/api/v1/auth/qr-code", base_url.trim_end_matches('/'));
    let device_info = serde_json::json!({
        "device_info": device_info
        ,"client_ip": ""
    });
    let response = ureq::post(&url)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .send_json(device_info)
        .context("creating GetNotic QR login")?;
    let envelope: ApiResponse<QrSession> = response.into_body().read_json().context("decoding GetNotic QR login")?;
    if !envelope.success {
        bail!(envelope.message.unwrap_or_else(|| "GetNotic QR login failed".into()));
    }
    envelope.data.context("GetNotic QR response had no data")
}

pub fn poll_qr(base_url: &str, session_id: &str) -> Result<QrStatus> {
    if session_id.trim().is_empty() || session_id.contains('/') {
        bail!("invalid QR session id");
    }
    let url = format!("{}/api/v1/auth/qr-status/{}", base_url.trim_end_matches('/'), session_id);
    let response = ureq::get(&url)
        .header("Accept", "application/json")
        .call()
        .context("polling GetNotic QR login")?;
    let envelope: ApiResponse<QrStatus> = response.into_body().read_json().context("decoding GetNotic QR status")?;
    if !envelope.success {
        bail!(envelope.message.unwrap_or_else(|| "GetNotic QR status failed".into()));
    }
    envelope.data.context("GetNotic QR status response had no data")
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_path_injection_session() {
        assert!(super::poll_qr("https://example.test", "a/b").is_err());
    }

    #[test]
    fn parses_nested_qr_response() {
        let body = r#"{"success":true,"data":{"session_id":"qr_1","qr_code":"data:image/png;base64,abc","expires_at":123}}"#;
        let response: super::ApiResponse<super::QrSession> = serde_json::from_str(body).unwrap();
        let qr = response.data.unwrap();
        assert_eq!(qr.session_id, "qr_1");
        assert_eq!(qr.expires_at, 123);
    }
}
