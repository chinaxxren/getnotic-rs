use std::time::Duration;

/// Failures callers branch on. Wording follows the macOS `TextEngineError`,
/// `LlamaServer.ServerError` and `ModelDownloadManager` messages.
#[derive(Debug, thiserror::Error)]
pub enum AiError {
    /// The server is remote and its origin is not approved (or not HTTPS).
    #[error("{0}")]
    ConsentRequired(String),
    #[error("Can't reach {0}. Verify that the configured LLM server is available.")]
    ServerUnreachable(String),
    #[error("LLM server returned HTTP {code}: {detail}")]
    HttpStatus {
        code: u16,
        detail: String,
        retry_after: Option<Duration>,
    },
    #[error("LLM server error: {0}")]
    BadResponse(String),
    /// The reply hit `max_tokens`; `partial` holds the visible text so far.
    #[error("LLM server error: response was truncated at the model output limit")]
    Truncated { partial: String },
    #[error("No Think model is selected. Pick one in Settings → Models.")]
    NoModel,
    #[error("Model {0} is not downloaded yet (Settings → Models).")]
    ModelMissing(String),
    #[error("Local LLM server failed to start: {0}")]
    ServerStart(String),
    /// Messages contain "cancelled" so callers can recognize them in text.
    #[error("The operation was cancelled.")]
    Cancelled,
    #[error("{0}")]
    Unavailable(String),
}

impl AiError {
    /// Stable, locale-independent identifier for diagnostics and task records.
    pub const fn code(&self) -> &'static str {
        match self {
            AiError::ConsentRequired(_) => "consent_required",
            AiError::ServerUnreachable(_) => "server_unreachable",
            AiError::HttpStatus { .. } => "http_status",
            AiError::BadResponse(_) => "bad_response",
            AiError::Truncated { .. } => "response_truncated",
            AiError::NoModel => "model_not_selected",
            AiError::ModelMissing(_) => "model_missing",
            AiError::ServerStart(_) => "server_start_failed",
            AiError::Cancelled => "cancelled",
            AiError::Unavailable(_) => "unavailable",
        }
    }

    /// 408/409/425/429/5xx and transport failures (`TextEngineError.isRetryable`).
    pub fn is_retryable(&self) -> bool {
        match self {
            AiError::ServerUnreachable(_) => true,
            AiError::HttpStatus { code, .. } => {
                matches!(code, 408 | 409 | 425 | 429) || (500..=599).contains(code)
            }
            _ => false,
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            AiError::HttpStatus { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
}

/// The [`AiError`] inside an `anyhow::Error`, if any.
pub fn ai_error(err: &anyhow::Error) -> Option<&AiError> {
    err.downcast_ref::<AiError>()
}

/// Safe identifier for logs. Unknown errors deliberately lose their message,
/// which may contain provider response bodies, prompts, or private URLs.
pub fn diagnostic_code(err: &anyhow::Error) -> &'static str {
    ai_error(err).map_or("operation_failed", AiError::code)
}

pub(crate) fn is_cancelled(err: &anyhow::Error) -> bool {
    matches!(ai_error(err), Some(AiError::Cancelled))
}

/// Shared cancellation check for setup, downloads and inference jobs.
pub(crate) fn check_cancelled(cancel: &std::sync::atomic::AtomicBool) -> anyhow::Result<()> {
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        Err(AiError::Cancelled.into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::AiError;
    use std::{collections::HashSet, time::Duration};

    #[test]
    fn model_failure_codes_are_stable_and_never_include_error_details() {
        let errors = [
            AiError::ConsentRequired("https://host.invalid/?token=private".into()),
            AiError::ServerUnreachable("https://host.invalid/?token=private".into()),
            AiError::HttpStatus {
                code: 429,
                detail: "private provider response".into(),
                retry_after: Some(Duration::from_secs(2)),
            },
            AiError::BadResponse("private provider response".into()),
            AiError::Truncated {
                partial: "private generated text".into(),
            },
            AiError::NoModel,
            AiError::ModelMissing("private-model-path".into()),
            AiError::ServerStart("private server output".into()),
            AiError::Cancelled,
            AiError::Unavailable("private detail".into()),
        ];
        let codes: HashSet<_> = errors.iter().map(AiError::code).collect();
        assert_eq!(codes.len(), errors.len());
        assert!(codes.iter().all(|code| !code.contains("private")));
        assert_eq!(errors[2].code(), "http_status");
        assert!(errors[2].is_retryable());
        assert!(!errors[3].is_retryable());
        let private_error = anyhow::anyhow!("provider replied with token=private");
        assert_eq!(super::diagnostic_code(&private_error), "operation_failed");
        assert_eq!(
            super::diagnostic_code(&anyhow::Error::new(AiError::HttpStatus {
                code: 429,
                detail: "token=private".into(),
                retry_after: None,
            })),
            "http_status"
        );
    }
}
