//! API keys and the keys that seal screen images and
//! recent dictations live in the system credential store (Windows Credential
//! Manager, the Secret Service on Linux), never in `settings.json` or the
//! library.

use anyhow::{Context as _, Result};

const SERVICE: &str = "com.getnotic.GetNotic";
const OPENAI_COMPATIBLE: &str = "openai-compatible-api-key";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderSecret {
    OpenAi,
    GetNotic,
}

impl ProviderSecret {
    fn account(self) -> &'static str {
        match self {
            Self::OpenAi => OPENAI_COMPATIBLE,
            Self::GetNotic => "getnotic-transcription-token",
        }
    }
}

pub fn read_provider_secret(provider: ProviderSecret) -> Option<String> {
    entry(provider.account())
        .ok()?
        .get_password()
        .ok()
        .filter(|value| !value.trim().is_empty())
}

pub fn save_provider_secret(provider: ProviderSecret, value: &str) -> Result<()> {
    let credential = entry(provider.account())?;
    if value.trim().is_empty() {
        match credential.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error).context("removing provider secret"),
        }
    } else {
        credential
            .set_password(value.trim())
            .context("saving provider secret")
    }
}

use getnotic_core::settings::RemoteTranscriptionProvider;

fn live_account(provider: RemoteTranscriptionProvider, base: &str) -> Result<String> {
    match provider {
        RemoteTranscriptionProvider::DeepgramLive => crate::deepgram::credential_account(base),
        RemoteTranscriptionProvider::GroqLive => crate::groq::credential_account(base),
        _ => anyhow::bail!("Save a live transcription provider first"),
    }
}

pub fn save_live_provider_key(
    provider: RemoteTranscriptionProvider,
    base: &str,
    key: &str,
) -> Result<()> {
    anyhow::ensure!(!key.trim().is_empty(), "Enter your API key");
    entry(&live_account(provider, base)?)?
        .set_password(key.trim())
        .context("saving live transcription API key")
}

pub(crate) fn live_provider_key(
    provider: RemoteTranscriptionProvider,
    base: &str,
) -> Option<String> {
    entry(&live_account(provider, base).ok()?)
        .ok()?
        .get_password()
        .ok()
        .filter(|key| !key.trim().is_empty())
}

fn getnotic_token_file() -> std::path::PathBuf {
    getnotic_core::LibraryPaths::resolve(None)
        .root()
        .join("getnotic-token")
}

fn entry(account: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, account).context("the system credential store is not available")
}

/// Saves (or, when blank, removes) the key for the OpenAI-compatible server.
pub fn save_openai_api_key(key: &str) -> Result<()> {
    save_provider_secret(ProviderSecret::OpenAi, key)
}

pub fn openai_api_key() -> Option<String> {
    read_provider_secret(ProviderSecret::OpenAi)
}

fn getnotic_user_id_file() -> std::path::PathBuf {
    getnotic_core::LibraryPaths::resolve(None)
        .root()
        .join("getnotic-user-id")
}

/// Saves the QR login: the bearer token and the account's user id, which the
/// transcription WebSocket sends with it. A blank value removes both.
pub fn save_getnotic_login(token: &str, user_id: &str) -> Result<()> {
    if token.trim().is_empty() || user_id.trim().is_empty() {
        remove_private(&getnotic_token_file(), "the GetNotic token")?;
        return remove_private(&getnotic_user_id_file(), "the GetNotic user id");
    }
    write_private(&getnotic_user_id_file(), user_id, "the GetNotic user id")?;
    write_private(&getnotic_token_file(), token, "the GetNotic token")
}

pub fn getnotic_token() -> Option<String> {
    read_private(&getnotic_token_file())
}

pub fn getnotic_user_id() -> Option<String> {
    read_private(&getnotic_user_id_file())
}

fn write_private(path: &std::path::Path, value: &str, what: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("creating the GetNotic data directory")?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, value.trim()).with_context(|| format!("saving {what}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&temp, path).with_context(|| format!("installing {what}"))
}

fn remove_private(path: &std::path::Path, what: &str) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("removing {what}")),
    }
}

fn read_private(path: &std::path::Path) -> Option<String> {
    let value = std::fs::read_to_string(path).ok()?.trim().to_string();
    (!value.is_empty()).then_some(value)
}
