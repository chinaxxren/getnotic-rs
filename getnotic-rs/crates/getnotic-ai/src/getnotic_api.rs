//! Authenticated GetNotic meeting HTTP API.
use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct MeetingSummary { pub id: u64, #[serde(default)] pub title: String, #[serde(default)] pub status: String }

#[derive(Debug, Deserialize)]
struct Envelope<T> { success: bool, #[serde(default)] message: Option<String>, data: Option<T> }

pub struct GetNoticApi { base_url: String, token: String }

impl GetNoticApi {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self { Self { base_url: base_url.into().trim_end_matches('/').into(), token: token.into() } }
    pub fn list_meetings(&self) -> Result<Vec<MeetingSummary>> {
        let response = ureq::get(&format!("{}/api/v1/meetings", self.base_url)).header("Authorization", format!("Bearer {}", self.token)).call().context("listing GetNotic meetings")?;
        let envelope: Envelope<Vec<MeetingSummary>> = response.into_body().read_json().context("decoding GetNotic meetings")?;
        if !envelope.success { bail!(envelope.message.unwrap_or_else(|| "GetNotic meetings request failed".into())); }
        Ok(envelope.data.unwrap_or_default())
    }
    pub fn download_meeting(&self, id: u64) -> Result<Vec<u8>> {
        let response = ureq::get(&format!("{}/api/v1/meetings/{id}/download", self.base_url)).header("Authorization", format!("Bearer {}", self.token)).call().context("downloading GetNotic meeting")?;
        response.into_body().with_config().limit(128 * 1024 * 1024).read_to_vec().context("reading GetNotic meeting")
    }
}
