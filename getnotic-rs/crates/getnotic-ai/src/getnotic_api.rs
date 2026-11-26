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
    #[serde(default, rename = "createdAt")]
    pub created_at: Option<i64>,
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

#[derive(Debug, Deserialize)]
struct ManualNoteData {
    #[serde(default)]
    exists: bool,
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct ShareTokenData {
    share_token: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskAiMessage {
    pub id: i64,
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskAiHistory {
    #[serde(default)]
    pub messages: Vec<AskAiMessage>,
    #[serde(default)]
    pub has_earlier: bool,
    #[serde(default)]
    pub next_before_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AskAiAnswer {
    pub answer: String,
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
            let response = crate::network::default_agent()
                .get(&url)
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
        let response = crate::network::default_agent()
            .get(&format!("{}/api/v1/meetings/{id}/download", self.base_url))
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
    pub fn rename_meeting(&self, id: &str, title: &str) -> Result<()> {
        self.mutate_meeting("PUT", id, Some(serde_json::json!({ "title": title })))
            .context("renaming GetNotic meeting")
    }
    pub fn delete_meeting(&self, id: &str) -> Result<()> {
        self.mutate_meeting("DELETE", id, None)
            .context("deleting GetNotic meeting")
    }
    pub fn create_share_token(&self, id: &str) -> Result<String> {
        let url = format!("{}/api2/share/meetings/{id}/token", self.base_url);
        let envelope: Envelope<ShareTokenData> = crate::network::default_agent()
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send_empty()
            .context("creating GetNotic share token")?
            .into_body()
            .read_json()
            .context("decoding GetNotic share token")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic share request failed".into())
            );
        }
        envelope
            .data
            .map(|data| data.share_token)
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("GetNotic share response had no token"))
    }
    pub fn manual_note(&self, id: &str) -> Result<Option<String>> {
        let url = self.manual_note_url(id)?;
        let envelope: Envelope<ManualNoteData> = crate::network::default_agent()
            .get(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("loading GetNotic manual note")?
            .into_body()
            .read_json()
            .context("decoding GetNotic manual note")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic manual note request failed".into())
            );
        }
        Ok(envelope
            .data
            .filter(|data| data.exists)
            .map(|data| data.content))
    }
    pub fn save_manual_note(&self, id: &str, content: &str) -> Result<()> {
        let url = self.manual_note_url(id)?;
        let envelope: Envelope<serde_json::Value> = crate::network::default_agent()
            .put(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "content": content }))
            .context("saving GetNotic manual note")?
            .into_body()
            .read_json()
            .context("decoding GetNotic manual note response")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic manual note save failed".into())
            );
        }
        Ok(())
    }
    pub fn ask_ai_history(
        &self,
        id: &str,
        limit: usize,
        before_id: Option<i64>,
    ) -> Result<AskAiHistory> {
        let mut url = self.ask_ai_url(id, "history")?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("limit", &limit.to_string());
            if let Some(before_id) = before_id {
                query.append_pair("before_id", &before_id.to_string());
            }
        }
        let envelope: Envelope<AskAiHistory> = crate::network::default_agent()
            .get(url.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("loading meeting Ask AI history")?
            .into_body()
            .read_json()
            .context("decoding meeting Ask AI history")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "Ask AI history request failed".into())
            );
        }
        envelope.data.context("Ask AI history response has no data")
    }
    pub fn ask_ai(&self, id: &str, question: &str) -> Result<String> {
        let envelope: Envelope<AskAiAnswer> = crate::network::default_agent()
            .post(self.ask_ai_url(id, "")?.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "question": question }))
            .context("sending meeting Ask AI question")?
            .into_body()
            .read_json()
            .context("decoding meeting Ask AI answer")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "Ask AI request failed".into())
            );
        }
        let answer = envelope.data.context("Ask AI response has no data")?.answer;
        if answer.trim().is_empty() {
            bail!("Ask AI returned an empty answer");
        }
        Ok(answer)
    }
    fn ask_ai_url(&self, id: &str, suffix: &str) -> Result<url::Url> {
        let mut url = url::Url::parse(&self.base_url).context("invalid GetNotic base URL")?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("GetNotic base URL cannot accept a path"))?
            .extend(["api2", "meetings", id, "ask-ai"]);
        if !suffix.is_empty() {
            url.path_segments_mut()
                .expect("URL path segments remain available")
                .push(suffix);
        }
        Ok(url)
    }
    fn manual_note_url(&self, id: &str) -> Result<String> {
        manual_note_url(&self.base_url, id)
    }
    fn mutate_meeting(
        &self,
        method: &str,
        id: &str,
        body: Option<serde_json::Value>,
    ) -> Result<()> {
        let mut url = url::Url::parse(&self.base_url).context("invalid GetNotic base URL")?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("GetNotic base URL cannot accept a path"))?
            .extend(["api", "meetings", id]);
        if method == "PUT" {
            url.path_segments_mut()
                .expect("URL path segments remain available")
                .push("title");
        }
        let response = if let Some(body) = body {
            crate::network::default_agent()
                .put(url.as_str())
                .header("Authorization", format!("Bearer {}", self.token))
                .send_json(body)
        } else {
            crate::network::default_agent()
                .delete(url.as_str())
                .header("Authorization", format!("Bearer {}", self.token))
                .call()
        }
        .context("sending GetNotic meeting mutation")?;
        let envelope: Envelope<serde_json::Value> = response
            .into_body()
            .read_json()
            .context("decoding GetNotic meeting mutation")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic meeting update failed".into())
            );
        }
        Ok(())
    }
}

fn meetings_list_url(base_url: &str, page: usize) -> String {
    format!(
        "{}/api2/meetings/list?page={page}&pageSize={MEETINGS_PAGE_SIZE}",
        base_url.trim_end_matches('/')
    )
}

fn manual_note_url(base_url: &str, id: &str) -> Result<String> {
    let mut url = url::Url::parse(base_url).context("invalid GetNotic base URL")?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("GetNotic base URL cannot accept a path"))?
        .extend(["api2", "meetings", id, "manual-note"]);
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        Envelope, ManualNoteData, MeetingListData, MeetingSummary, manual_note_url,
        meetings_list_url,
    };

    #[test]
    fn manual_note_route_and_web_response_shape_are_supported() {
        assert_eq!(
            manual_note_url("http://127.0.0.1:3000/", "meeting 42").unwrap(),
            "http://127.0.0.1:3000/api2/meetings/meeting%2042/manual-note"
        );
        let payload: Envelope<ManualNoteData> = serde_json::from_str(
            r#"{"success":true,"data":{"exists":true,"content":"bring the adapter"}}"#,
        )
        .unwrap();
        let note = payload.data.unwrap();
        assert!(note.exists);
        assert_eq!(note.content, "bring the adapter");
    }

    #[test]
    fn decodes_meeting_ask_ai_history_page_in_web_order() {
        let response: Envelope<super::AskAiHistory> = serde_json::from_str(
            r#"{"success":true,"data":{"messages":[{"id":11,"role":"user","content":"Question","createdAt":1700000000},{"id":12,"role":"assistant","content":"Answer","createdAt":1700000001}],"hasEarlier":true,"nextBeforeId":11}}"#,
        )
        .unwrap();
        let history = response.data.unwrap();
        assert_eq!(history.messages.len(), 2);
        assert_eq!(history.messages[0].role, "user");
        assert_eq!(history.messages[1].content, "Answer");
        assert!(history.has_earlier);
        assert_eq!(history.next_before_id, Some(11));
    }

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
            r#"{"success":true,"code":1,"data":{"meetings":[{"id":"1637","title":"接口标题","startTime":1793804554,"createdAt":1793804554}],"limit":10,"offset":0,"total":94}}"#,
        )
        .unwrap();
        let data = response.data.unwrap();
        assert_eq!(data.meetings[0].id, "1637");
        assert_eq!(data.meetings[0].title, "接口标题");
        assert_eq!(data.meetings[0].created_at, Some(1793804554));
        assert_eq!(data.total, 94);
    }
}
