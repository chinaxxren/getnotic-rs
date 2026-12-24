//! Authenticated GetNotic meeting HTTP API.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct FolderNote {
    pub id: String,
    pub title: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NoteFolder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub notes: Vec<FolderNote>,
}

#[derive(Serialize)]
struct FolderChange<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    add: Vec<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remove: Vec<u64>,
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClassroomBookmark {
    pub id: String,
    pub meeting_id: u64,
    #[serde(default)]
    pub source_ranges: Vec<BookmarkSourceRange>,
    #[serde(default)]
    pub transcript_text: String,
    #[serde(default)]
    pub translation_text: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub time_label: String,
    #[serde(default)]
    pub timestamp: f64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkSourceRange {
    pub utterance_id: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewClassroomBookmark {
    pub source_ranges: Vec<BookmarkSourceRange>,
    pub transcript_text: String,
    pub translation_text: String,
    pub speaker: String,
    pub time_label: String,
    pub timestamp: i64,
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
    pub fn list_note_folders(&self) -> Result<Vec<NoteFolder>> {
        let envelope: Envelope<Vec<NoteFolder>> = crate::network::default_agent()
            .get(note_folders_url(&self.base_url)?.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("listing GetNotic note folders")?
            .into_body()
            .read_json()
            .context("decoding GetNotic note folders")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic note folders request failed".into())
            );
        }
        Ok(envelope.data.unwrap_or_default())
    }
    pub fn create_note_folder(&self, name: &str, meeting_id: Option<&str>) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            bail!("folder name cannot be empty");
        }
        let add = meeting_id
            .map(|id| id.parse::<u64>().context("invalid GetNotic meeting id"))
            .transpose()?
            .into_iter()
            .collect();
        self.mutate_note_folder(
            None,
            "POST",
            Some(FolderChange {
                name: Some(name),
                add,
                remove: Vec::new(),
            }),
        )?
        .context("GetNotic folder response has no id")
    }
    pub fn rename_note_folder(&self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            bail!("folder name cannot be empty");
        }
        self.mutate_note_folder(
            Some(id),
            "PATCH",
            Some(FolderChange {
                name: Some(name),
                add: Vec::new(),
                remove: Vec::new(),
            }),
        )?;
        Ok(())
    }
    pub fn delete_note_folder(&self, id: &str) -> Result<()> {
        self.mutate_note_folder(id.into(), "DELETE", None)?;
        Ok(())
    }
    pub fn set_note_folder_membership(
        &self,
        folder_id: &str,
        meeting_id: &str,
        included: bool,
    ) -> Result<()> {
        let meeting_id = meeting_id
            .parse::<u64>()
            .context("invalid GetNotic meeting id")?;
        self.mutate_note_folder(
            Some(folder_id),
            "PATCH",
            Some(FolderChange {
                name: None,
                add: if included {
                    vec![meeting_id]
                } else {
                    Vec::new()
                },
                remove: if included {
                    Vec::new()
                } else {
                    vec![meeting_id]
                },
            }),
        )?;
        Ok(())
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
    pub fn list_meeting_bookmarks(&self, id: &str) -> Result<Vec<ClassroomBookmark>> {
        let envelope: Envelope<Vec<ClassroomBookmark>> = crate::network::default_agent()
            .get(self.bookmarks_url(id)?.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("loading GetNotic classroom bookmarks")?
            .into_body()
            .read_json()
            .context("decoding GetNotic classroom bookmarks")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic classroom bookmarks request failed".into())
            );
        }
        Ok(envelope.data.unwrap_or_default())
    }
    pub fn create_meeting_bookmark(
        &self,
        id: &str,
        bookmark: &NewClassroomBookmark,
    ) -> Result<ClassroomBookmark> {
        let envelope: Envelope<ClassroomBookmark> = crate::network::default_agent()
            .post(self.bookmarks_url(id)?.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(bookmark)
            .context("creating GetNotic classroom bookmark")?
            .into_body()
            .read_json()
            .context("decoding GetNotic classroom bookmark")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic classroom bookmark request failed".into())
            );
        }
        envelope
            .data
            .context("GetNotic classroom bookmark response has no data")
    }
    pub fn delete_meeting_bookmark(&self, id: &str, bookmark_id: &str) -> Result<()> {
        let mut url = self.bookmarks_url(id)?;
        url.path_segments_mut()
            .expect("URL path segments remain available")
            .push(bookmark_id);
        let envelope: Envelope<serde_json::Value> = crate::network::default_agent()
            .delete(url.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("deleting GetNotic classroom bookmark")?
            .into_body()
            .read_json()
            .context("decoding GetNotic classroom bookmark deletion")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic classroom bookmark delete failed".into())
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
    pub fn ask_ai(&self, id: &str, question: &str, transcript_context: &str) -> Result<String> {
        let envelope: Envelope<AskAiAnswer> = crate::network::default_agent()
            .post(self.ask_ai_url(id, "")?.as_str())
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "question": question, "transcript_context": transcript_context }))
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
    fn bookmarks_url(&self, id: &str) -> Result<url::Url> {
        let mut url = url::Url::parse(&self.base_url).context("invalid GetNotic base URL")?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("GetNotic base URL cannot accept a path"))?
            .extend(["api2", "meetings", id, "bookmarks"]);
        Ok(url)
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

    fn mutate_note_folder(
        &self,
        id: Option<&str>,
        method: &str,
        body: Option<FolderChange<'_>>,
    ) -> Result<Option<String>> {
        let mut url = note_folders_url(&self.base_url)?;
        if let Some(id) = id {
            url.path_segments_mut()
                .expect("URL path segments remain available")
                .push(id);
        }
        let request = crate::network::default_agent();
        let response = match (method, body) {
            ("POST", Some(body)) => request
                .post(url.as_str())
                .header("Authorization", format!("Bearer {}", self.token))
                .send_json(body),
            ("PATCH", Some(body)) => request
                .patch(url.as_str())
                .header("Authorization", format!("Bearer {}", self.token))
                .send_json(body),
            ("DELETE", None) => request
                .delete(url.as_str())
                .header("Authorization", format!("Bearer {}", self.token))
                .call(),
            _ => bail!("unsupported note folder mutation"),
        }
        .context("sending GetNotic note folder mutation")?;
        let envelope: Envelope<String> = response
            .into_body()
            .read_json()
            .context("decoding GetNotic note folder mutation")?;
        if !envelope.success {
            bail!(
                envelope
                    .message
                    .unwrap_or_else(|| "GetNotic note folder update failed".into())
            );
        }
        Ok(envelope.data)
    }
}

fn meetings_list_url(base_url: &str, page: usize) -> String {
    format!(
        "{}/api2/meetings/list?page={page}&pageSize={MEETINGS_PAGE_SIZE}",
        base_url.trim_end_matches('/')
    )
}

fn note_folders_url(base_url: &str) -> Result<url::Url> {
    let mut url = url::Url::parse(base_url).context("invalid GetNotic base URL")?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("GetNotic base URL cannot accept a path"))?
        .extend(["api", "note-folders"]);
    Ok(url)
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
        BookmarkSourceRange, Envelope, FolderChange, ManualNoteData, MeetingListData,
        MeetingSummary, NewClassroomBookmark, NoteFolder, manual_note_url, meetings_list_url,
        note_folders_url,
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
    fn decodes_web_note_folders_and_uses_the_web_route() {
        assert_eq!(
            note_folders_url("http://127.0.0.1:3000/").unwrap().as_str(),
            "http://127.0.0.1:3000/api/note-folders"
        );
        let response: Envelope<Vec<NoteFolder>> = serde_json::from_str(
            r#"{"success":true,"data":[{"id":"7","name":"Work","notes":[{"id":"42","title":"Plan","createdAt":1793804554}]}]}"#,
        )
        .unwrap();
        let folders = response.data.unwrap();
        assert_eq!(folders[0].id, "7");
        assert_eq!(folders[0].notes[0].id, "42");
        assert_eq!(
            serde_json::to_value(FolderChange {
                name: None,
                add: vec![42],
                remove: Vec::new(),
            })
            .unwrap(),
            serde_json::json!({ "add": [42] })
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
    fn classroom_ask_sends_excerpts_separately_from_the_question() {
        use crate::http::testing::{Reply, StubServer};
        let server = StubServer::start(|_| {
            Reply::Json(
                200,
                serde_json::json!({
                    "success": true, "data": {"answer": "OK"}
                }),
            )
        });
        let api = super::GetNoticApi::new(server.url(""), "test-token");
        let context = "第一段\n\n---\n\n第二段";
        assert_eq!(api.ask_ai("42", "解释一下", context).unwrap(), "OK");
        assert_eq!(
            server.last_json("/api2/meetings/42/ask-ai"),
            serde_json::json!({"question": "解释一下", "transcript_context": context})
        );
    }

    #[test]
    fn classroom_bookmark_payload_uses_web_field_names() {
        let bookmark = NewClassroomBookmark {
            source_ranges: vec![BookmarkSourceRange {
                utterance_id: "u1".into(),
                start: 2,
                end: 6,
            }],
            transcript_text: "你好".into(),
            translation_text: "Hello".into(),
            speaker: "Speaker 1".into(),
            time_label: "00:12".into(),
            timestamp: 1_793_000_012,
        };
        assert_eq!(
            serde_json::to_value(bookmark).unwrap(),
            serde_json::json!({
                "sourceRanges": [{"utteranceId":"u1", "start":2, "end":6}],
                "transcriptText":"你好", "translationText":"Hello", "speaker":"Speaker 1",
                "timeLabel":"00:12", "timestamp":1_793_000_012
            })
        );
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
