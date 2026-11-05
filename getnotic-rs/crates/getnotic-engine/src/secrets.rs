//! API keys, private calendar links and the keys that seal screen images and
//! recent dictations live in the system credential store (Windows Credential
//! Manager, the Secret Service on Linux), never in `settings.json` or the
//! library.

use anyhow::{Context as _, Result};

const SERVICE: &str = "com.getnotic.GetNotic";
const OPENAI_COMPATIBLE: &str = "openai-compatible-api-key";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderSecret {
    OpenAi,
    Deepgram,
    Groq,
    GetNotic,
}

impl ProviderSecret {
    fn account(self) -> &'static str {
        match self {
            Self::OpenAi => OPENAI_COMPATIBLE,
            Self::Deepgram => "deepgram-api-key",
            Self::Groq => "groq-api-key",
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

/// The ChatGPT plan's session, registration and per-install id, under the
/// account names the Mac uses in its Keychain (`chatgpt-plan-*`). They are
/// kept nowhere else: without a credential store the sign-in fails.
pub struct PlanStore;

impl getnotic_ai::plans::chatgpt::Store for PlanStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        match entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err).context("reading the ChatGPT sign-in"),
        }
    }

    fn set(&self, account: &str, value: Option<&str>) -> Result<()> {
        let entry = entry(account)?;
        match value {
            Some(value) => entry
                .set_password(value)
                .context("saving the ChatGPT sign-in"),
            None => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(err) => Err(err).context("removing the ChatGPT sign-in"),
            },
        }
    }
}

/// Lets Think and Settings keep the ChatGPT plan in the credential store.
/// Tokens are split across items: Credential Manager keeps at most 1,280
/// characters in one.
pub fn install_plan_store() {
    getnotic_ai::plans::chatgpt::install_store(std::sync::Arc::new(
        getnotic_ai::plans::chatgpt::Chunked::new(PlanStore),
    ));
}

/// Reads the legacy screenshot key for old transcript records.
pub fn screen_image_key(create: bool) -> Result<[u8; getnotic_core::screen::IMAGE_KEY_BYTES]> {
    sealing_key("screenshot-key", "screen image key", create)
}

const KEY_BYTES: usize = 32;
const _: () = assert!(KEY_BYTES == getnotic_core::screen::IMAGE_KEY_BYTES);

fn sealing_key(account: &'static str, what: &str, create: bool) -> Result<[u8; KEY_BYTES]> {
    static CACHE: parking_lot::Mutex<Vec<(&'static str, [u8; KEY_BYTES])>> =
        parking_lot::Mutex::new(Vec::new());
    let mut cache = CACHE.lock();
    if let Some((_, key)) = cache.iter().find(|(cached, _)| *cached == account) {
        return Ok(*key);
    }
    let entry = entry(account)?;
    let key = match entry.get_password() {
        Ok(stored) => {
            decode_key(&stored).with_context(|| format!("the stored {what} is not readable"))?
        }
        Err(keyring::Error::NoEntry) if create => {
            let key = getnotic_core::screen::new_image_key();
            entry
                .set_password(&hex::encode(key))
                .with_context(|| format!("saving the {what}"))?;
            // Read it back: a store that silently drops secrets must not
            // leave files that nothing can open.
            let stored = entry
                .get_password()
                .with_context(|| format!("reading the {what} back"))?;
            anyhow::ensure!(
                decode_key(&stored) == Some(key),
                "the credential store did not keep the {what}"
            );
            key
        }
        Err(keyring::Error::NoEntry) => anyhow::bail!("no {what} has been created"),
        Err(err) => return Err(err).with_context(|| format!("reading the {what}")),
    };
    cache.push((account, key));
    Ok(key)
}

fn decode_key(stored: &str) -> Option<[u8; KEY_BYTES]> {
    hex::decode(stored.trim()).ok()?.try_into().ok()
}

const CALENDAR_LINKS: &str = "calendar-links";

/// Private calendar links (iCal feeds and CalDAV collections), one per line.
/// They grant read access to the user's calendar, so like API keys they live
/// only in the credential store.
pub fn calendar_links() -> Result<Vec<String>> {
    match entry(CALENDAR_LINKS)?.get_password() {
        Ok(stored) => Ok(stored
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()),
        Err(keyring::Error::NoEntry) => Ok(Vec::new()),
        Err(err) => Err(err).context("reading the calendar links"),
    }
}

/// Saves the links, or removes the entry when there are none.
pub fn save_calendar_links(links: &[String]) -> Result<()> {
    let entry = entry(CALENDAR_LINKS)?;
    let joined = links
        .iter()
        .map(|link| link.trim())
        .filter(|link| !link.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if joined.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err).context("removing the calendar links"),
        }
    } else {
        entry
            .set_password(&joined)
            .context("saving the calendar links")
    }
}
