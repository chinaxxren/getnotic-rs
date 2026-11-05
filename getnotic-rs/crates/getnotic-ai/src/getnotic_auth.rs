//! GetNotic QR login transport. UI owns presentation and polling cadence.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::time::{Duration, Instant};

/// Local GetNotic service used for QR login and meeting-library requests.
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
    /// A number from the server (the web client reads `data.user_id ?? 0`).
    #[serde(default)]
    pub user_id: Option<serde_json::Value>,
}

impl QrStatus {
    /// The account id as text, or None when missing or 0.
    pub fn user_id(&self) -> Option<String> {
        match &self.user_id {
            Some(serde_json::Value::Number(n)) => Some(n.to_string()),
            Some(serde_json::Value::String(s)) => Some(s.trim().to_string()),
            _ => None,
        }
        .filter(|id| !id.is_empty() && id != "0")
    }
}

/// A confirmed QR login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrLogin {
    pub token: String,
    pub user_id: String,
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

/// Polls until the server returns a token and user id. The callback runs after each poll.
pub fn wait_for_token(
    base_url: &str,
    session: &QrSession,
    timeout: Duration,
    mut on_status: impl FnMut(&QrStatus),
) -> Result<QrLogin, QrLoginError> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let status = poll_qr(base_url, &session.session_id).map_err(QrLoginError::Transport)?;
        on_status(&status);
        match status.status.to_ascii_lowercase().as_str() {
            "authorized" | "confirmed" | "success" => {
                let user_id = status.user_id().ok_or_else(|| {
                    QrLoginError::Failed("server confirmed login without a user id".into())
                })?;
                let token = status
                    .token
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| {
                        QrLoginError::Failed("server confirmed login without a token".into())
                    })?;
                return Ok(QrLogin { token, user_id });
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
    let envelope: ApiResponse<QrSession> = response
        .into_body()
        .read_json()
        .context("decoding GetNotic QR login")?;
    if !envelope.success {
        bail!(
            envelope
                .message
                .unwrap_or_else(|| "GetNotic QR login failed".into())
        );
    }
    envelope.data.context("GetNotic QR response had no data")
}

pub fn poll_qr(base_url: &str, session_id: &str) -> Result<QrStatus> {
    if session_id.trim().is_empty() || session_id.contains('/') {
        bail!("invalid QR session id");
    }
    let url = format!(
        "{}/api/v1/auth/qr-status/{}",
        base_url.trim_end_matches('/'),
        session_id
    );
    let response = ureq::get(&url)
        .header("Accept", "application/json")
        .call()
        .context("polling GetNotic QR login")?;
    let envelope: ApiResponse<QrStatus> = response
        .into_body()
        .read_json()
        .context("decoding GetNotic QR status")?;
    if !envelope.success {
        bail!(
            envelope
                .message
                .unwrap_or_else(|| "GetNotic QR status failed".into())
        );
    }
    envelope
        .data
        .context("GetNotic QR status response had no data")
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

    #[test]
    fn confirmed_status_carries_the_user_id() {
        let body = r#"{"success":true,"data":{"status":"confirmed","token":"t","user_id":42}}"#;
        let response: super::ApiResponse<super::QrStatus> = serde_json::from_str(body).unwrap();
        let status = response.data.unwrap();
        assert_eq!(status.user_id().as_deref(), Some("42"));
        let missing: super::QrStatus =
            serde_json::from_str(r#"{"status":"confirmed","token":"t","user_id":0}"#).unwrap();
        assert_eq!(missing.user_id(), None);
    }
}
