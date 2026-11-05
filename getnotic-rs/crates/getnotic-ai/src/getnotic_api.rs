//! Authenticated GetNotic meeting HTTP API.
use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct MeetingSummary {
    pub id: String,
    #[serde(
        default = "default_note_title",
        deserialize_with = "deserialize_note_title"
    )]
    pub title: String,
    #[serde(default)]
    pub status: String,
}

fn default_note_title() -> String {
    "New Note".into()
}

fn deserialize_note_title<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(default_note_title))
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    success: bool,
    #[serde(default)]
    message: Option<String>,
    data: Option<T>,
}

#[derive(Debug, Deserialize)]
struct MeetingListData {
    #[serde(default)]
    meetings: Vec<MeetingSummary>,
    #[serde(default)]
    total: usize,
}

const MEETINGS_PAGE_SIZE: usize = 10;

pub struct GetNoticApi {
    base_url: String,
    token: String,
}

impl GetNoticApi {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').into(),
            token: token.into(),
        }
    }
    pub fn list_meetings(&self) -> Result<Vec<MeetingSummary>> {
        let mut meetings = Vec::new();
        let mut page = 1;
        loop {
            let url = meetings_list_url(&self.base_url, page);
            let response = ureq::get(&url)
                .header("Authorization", format!("Bearer {}", self.token))
                .call()
                .context("listing GetNotic meetings")?;
            let envelope: Envelope<MeetingListData> = response
                .into_body()
                .read_json()
                .context("decoding GetNotic meetings")?;
            if !envelope.success {
                bail!(
                    envelope
                        .message
                        .unwrap_or_else(|| "GetNotic meetings request failed".into())
                );
            }
            let Some(data) = envelope.data else {
                break;
            };
            let done = data.meetings.is_empty() || page >= data.total.div_ceil(MEETINGS_PAGE_SIZE);
            meetings.extend(data.meetings);
            if done {
                break;
            }
            page += 1;
        }
        Ok(meetings)
    }
    pub fn download_meeting(&self, id: u64) -> Result<Vec<u8>> {
        let response = ureq::get(&format!("{}/api/v1/meetings/{id}/download", self.base_url))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("downloading GetNotic meeting")?;
        response
            .into_body()
            .with_config()
            .limit(128 * 1024 * 1024)
            .read_to_vec()
            .context("reading GetNotic meeting")
    }
}

fn meetings_list_url(base_url: &str, page: usize) -> String {
    format!(
        "{}/api2/meetings/list?page={page}&pageSize={MEETINGS_PAGE_SIZE}",
        base_url.trim_end_matches('/')
    )
}

#[cfg(test)]
mod tests {
    use super::{Envelope, MeetingListData, MeetingSummary, meetings_list_url};

    #[test]
    fn uses_the_api2_paged_meeting_list_route() {
        assert_eq!(
            meetings_list_url("http://192.168.3.186:3000/", 2),
            "http://192.168.3.186:3000/api2/meetings/list?page=2&pageSize=10"
        );
    }

    #[test]
    fn missing_or_empty_title_defaults_to_new_note() {
        let missing: MeetingSummary = serde_json::from_str(r#"{"id": "1"}"#).unwrap();
        assert_eq!(missing.title, "New Note");

        let empty: MeetingSummary = serde_json::from_str(r#"{"id": "2","title":"  "}"#).unwrap();
        assert_eq!(empty.title, "New Note");

        let null: MeetingSummary = serde_json::from_str(r#"{"id": "3","title":null}"#).unwrap();
        assert_eq!(null.title, "New Note");
    }

    #[test]
    fn decodes_title_from_the_paged_meetings_response() {
        let response: Envelope<MeetingListData> = serde_json::from_str(
            r#"{"success":true,"code":1,"data":{"meetings":[{"id":"1637","title":"接口标题"}],"limit":10,"offset":0,"total":94}}"#,
        )
        .unwrap();
        let data = response.data.unwrap();
        assert_eq!(data.meetings[0].id, "1637");
        assert_eq!(data.meetings[0].title, "接口标题");
        assert_eq!(data.total, 94);
    }
}
