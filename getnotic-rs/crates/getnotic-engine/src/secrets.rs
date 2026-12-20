//! API keys and the keys that seal screen images and
//! recent dictations live in the system credential store (Windows Credential
//! Manager, the Secret Service on Linux), never in `settings.json` or the
//! library.

use anyhow::{Context as _, Result};
use getnotic_ai::getnotic_auth;
use parking_lot::Mutex;

const SERVICE: &str = "com.getnotic.GetNotic";
const OPENAI_COMPATIBLE: &str = "openai-compatible-api-key";
static GETNOTIC_LOGIN: Mutex<()> = Mutex::new(());
static GETNOTIC_REFRESH: Mutex<()> = Mutex::new(());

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
        .join(login_file_name(
            "getnotic-token",
            &getnotic_core::config::Config::global().base_url(),
        ))
}

fn login_file_name(name: &str, base: &str) -> String {
    use sha2::{Digest as _, Sha256};
    format!(
        "{name}-{}",
        hex::encode(Sha256::digest(base.trim_end_matches('/').as_bytes()))
    )
}

pub(crate) fn entry(account: &str) -> Result<keyring::Entry> {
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
        .join(login_file_name(
            "getnotic-user-id",
            &getnotic_core::config::Config::global().base_url(),
        ))
}

/// Saves the QR login: the bearer token and the account's user id, which the
/// transcription WebSocket sends with it. A blank value removes both.
pub fn save_getnotic_login(token: &str, user_id: &str) -> Result<()> {
    let _login = GETNOTIC_LOGIN.lock();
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

/// Run on a background thread before opening an official transcription session.
pub fn refresh_getnotic_login() -> Option<(String, String)> {
    let _refresh = GETNOTIC_REFRESH.lock();
    let (token, user_id) = {
        let _login = GETNOTIC_LOGIN.lock();
        getnotic_token().zip(getnotic_user_id())?
    };
    if !getnotic_auth::has_expiry(&token) {
        return Some((token, user_id));
    }
    let config = getnotic_core::config::Config::global();
    let refreshed = getnotic_auth::refresh_token(&config.base_url(), &token);
    let _login = GETNOTIC_LOGIN.lock();
    let current = getnotic_token().zip(getnotic_user_id())?;
    // Sign-in or sign-out may have changed the credentials while the request ran.
    if current.0 != token || current.1 != user_id {
        return Some(current);
    }
    match refreshed.and_then(|new_token| {
        write_private(&getnotic_token_file(), &new_token, "the GetNotic token")?;
        Ok(new_token)
    }) {
        Ok(new_token) => Some((new_token, user_id)),
        Err(err) => {
            log::debug!("GetNotic token refresh unavailable: {err}");
            Some(current)
        }
    }
}

fn write_private(path: &std::path::Path, value: &str, what: &str) -> Result<()> {
    use std::io::Write as _;
    let parent = path.parent().context("missing GetNotic data directory")?;
    std::fs::create_dir_all(parent).context("creating the GetNotic data directory")?;
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).with_context(|| format!("saving {what}"))?;
    temp.write_all(value.trim().as_bytes())
        .with_context(|| format!("saving {what}"))?;
    temp.persist(path)
        .map_err(|err| err.error)
        .with_context(|| format!("installing {what}"))?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_credentials_are_isolated_by_server() {
        let local = login_file_name("getnotic-token", "http://localhost:3000");
        assert_eq!(
            local,
            login_file_name("getnotic-token", "http://localhost:3000/")
        );
        assert_ne!(
            local,
            login_file_name("getnotic-token", "http://8.216.45.201:3000")
        );
        assert_ne!(
            local,
            login_file_name("getnotic-token", "https://getnotic.com")
        );
        assert_ne!(
            local,
            login_file_name("getnotic-user-id", "http://localhost:3000")
        );
        assert!(!local.contains("localhost"));
    }
}
