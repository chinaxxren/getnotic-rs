//! Subscription CLI integrations used as text-model providers.

pub mod claude;
pub mod codex;

/// Failures a subscription plan reports to the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error(
        "Claude Code isn't installed on this PC. Install it, sign in by running claude in a terminal, then choose Claude plan again under Settings → Models → Think."
    )]
    ClaudeNotInstalled,
    #[error(
        "Claude Code isn't signed in. Run claude in a terminal and sign in with your Claude account. GetNotic never sees your Claude sign-in."
    )]
    ClaudeSignInRequired,
    #[error("Your Claude plan's usage limit was reached. {0}")]
    ClaudeUsageLimitReached(String),
    #[error("{0}")]
    ClaudeFailed(String),
}
