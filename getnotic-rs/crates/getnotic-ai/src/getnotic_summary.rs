//! A meeting's summary and mind map from the GetNotic server, as the web
//! meeting page loads them (`useMeetingSummaryGenerate.ts`,
//! `useMeetingSummaryMarkdown.ts`, `MeetingRightMindmapTab.tsx`).
//!
//! After a live recording the server writes the summary in the background:
//! the latest `auto` job is looked up (404 while it is not created yet), then
//! polled once a second until it succeeds or fails, and the Markdown is
//! downloaded. The mind map is read, or generated from the summary when none
//! exists yet. Every JSON response is `{success, message, data}`.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// How often a pending job is checked (`AUTO_SUMMARY_POLL_INTERVAL_MS`).
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long a pending job is waited for (`AUTO_SUMMARY_POLL_TIMEOUT_MS`).
pub const POLL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long a job that does not exist yet is looked for again
/// (`AUTO_SUMMARY_LATEST_LOOKUP_TIMEOUT_MS`).
pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    message: Option<String>,
    data: Option<T>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SummaryJob {
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Idle,
    Pending,
    Success,
    Failed,
}

impl SummaryJob {
    /// `normalizeSummaryJobStatus`.
    pub fn state(&self) -> JobStatus {
        match self.status.as_deref().unwrap_or_default().trim().to_uppercase().as_str() {
            "PENDING" | "PROCESSING" | "RETRY_PENDING" => JobStatus::Pending,
            "SUCCESS" => JobStatus::Success,
            "FAILED" => JobStatus::Failed,
            _ => JobStatus::Idle,
        }
    }

    /// `normalizeAutoSummaryJobError`: a short transcript reads as such.
    pub fn error_message(&self) -> Option<String> {
        let raw = [&self.error_code, &self.code, &self.error]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let lower = raw.to_lowercase();
        if ["transcription_too_short", "transcript_too_short", "too short", "brief session", "longer meeting", "太短"]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return Some("会议内容太短，无法生成总结".into());
        }
        self.error.clone().map(|e| e.trim().to_string()).filter(|e| !e.is_empty())
    }
}

#[derive(Debug, Default, Deserialize)]
struct MindmapData {
    #[serde(default)]
    mindmap_markdown: Option<String>,
}

/// A template group (`SummaryGroupItem`): 课堂, 会议, recently used…
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryGroup {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub group_type: Option<String>,
    #[serde(default)]
    pub visible: Option<bool>,
}

/// A summary template (`SummaryTemplateItem`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryTemplate {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub intro: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub visible: Option<bool>,
}

impl SummaryTemplate {
    /// The template's one-line description, as the picker shows it.
    pub fn blurb(&self) -> String {
        self.intro
            .as_deref()
            .or(self.description.as_deref())
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}

#[derive(Debug, Default, Deserialize)]
struct GroupList {
    #[serde(default)]
    groups: Vec<SummaryGroup>,
}

#[derive(Debug, Default, Deserialize)]
struct TemplateList {
    #[serde(default)]
    templates: Vec<SummaryTemplate>,
}

/// The web page's summary language and type for `submit`.
const SUMMARY_LANGUAGE: &str = "zh-CN";
const SUMMARY_TYPE: &str = "meeting";

/// Visible groups in the web page's order (`pickGroupIds`): 课堂 (102) first,
/// then the others by id, and 最近使用 (0, `virtual_recent`) last.
pub fn ordered_groups(groups: &[SummaryGroup]) -> Vec<SummaryGroup> {
    let priority = |g: &SummaryGroup| {
        let name = g.name.trim().to_lowercase();
        if g.id == Some(102) || name == "lecture" || name == "课堂" {
            0
        } else if g.id == Some(0) {
            2
        } else {
            1
        }
    };
    let mut visible: Vec<SummaryGroup> = groups
        .iter()
        .filter(|g| g.visible != Some(false) && g.id.is_some())
        .cloned()
        .collect();
    visible.sort_by_key(|g| (priority(g), g.id.unwrap_or(0)));
    visible
}

/// The first visible template (`pickTemplateId`).
pub fn first_template(templates: &[SummaryTemplate]) -> Option<i64> {
    templates.iter().find(|t| t.visible != Some(false)).and_then(|t| t.id)
}

/// What the summary tab shows.
#[derive(Clone, Debug, PartialEq)]
pub enum SummaryState {
    /// The server has no summary and is not writing one.
    None,
    Ready(String),
    Failed(String),
}

/// An HTTP error with its status, so callers can tell "not yet" from failure.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
}

#[derive(Clone)]
pub struct SummaryClient {
    base_url: String,
    token: String,
}

impl SummaryClient {
    pub fn new(base_url: &str, token: &str) -> Self {
        Self { base_url: base_url.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    /// Template groups, with recently used ones
    /// (`/api2/summary/groups?include_recent=true&recent_limit=5`).
    pub fn groups(&self) -> Result<Vec<SummaryGroup>, ApiError> {
        let list: GroupList = self.get_json("/api2/summary/groups?include_recent=true&recent_limit=5")?;
        Ok(ordered_groups(&list.groups))
    }

    /// Up to 20 templates of a group (`/api2/summary/templates/{id}?limit=20`).
    pub fn templates(&self, group_id: i64) -> Result<Vec<SummaryTemplate>, ApiError> {
        let list: TemplateList = self.get_json(&format!("/api2/summary/templates/{group_id}?limit=20"))?;
        Ok(list.templates)
    }

    /// Asks the server to write a summary with `template_id`
    /// (`POST /api2/summary/submit`); `regenerate` replaces an existing one.
    pub fn submit(&self, meeting_id: &str, template_id: i64, language: &str, regenerate: bool) -> Result<(), ApiError> {
        let language = if language.trim().is_empty() { SUMMARY_LANGUAGE } else { language.trim() };
        let meeting: i64 = check_id(meeting_id)?
            .parse()
            .map_err(|_| ApiError { status: None, message: "invalid GetNotic meeting id".into() })?;
        let response = ureq::post(&self.url("/api2/summary/submit"))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({
                "meetingId": meeting,
                "templateId": template_id,
                "language": language,
                "summaryType": SUMMARY_TYPE,
                "regenerate": regenerate,
            }))
            .map_err(http_error)?;
        let text = response.into_body().read_to_string().map_err(|e| ApiError { status: None, message: e.to_string() })?;
        envelope_data::<serde_json::Value>(&text).map(|_| ())
    }

    fn get_json<T: serde::de::DeserializeOwned + Default>(&self, path: &str) -> Result<T, ApiError> {
        let response = ureq::get(&self.url(path))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .map_err(http_error)?;
        let text = response.into_body().read_to_string().map_err(|e| ApiError { status: None, message: e.to_string() })?;
        envelope_data(&text)
    }

    /// The latest automatic summary job of server meeting `meeting_id`.
    pub fn latest_job(&self, meeting_id: &str) -> Result<SummaryJob, ApiError> {
        self.get_json(&format!(
            "/api2/summaries/summary/jobs/latest?meeting_id={}&summary_type=auto",
            check_id(meeting_id)?
        ))
    }

    pub fn job(&self, job_id: &str) -> Result<SummaryJob, ApiError> {
        self.get_json(&format!("/api2/summaries/summary/jobs/{}", check_id(job_id)?))
    }

    /// The newest summary Markdown; `None` when the server has none (404).
    pub fn download(&self, meeting_id: &str) -> Result<Option<String>, ApiError> {
        let result = ureq::get(&self.url(&format!("/api2/summaries/summary/download/{}", check_id(meeting_id)?)))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        match result {
            Ok(response) => {
                let text = response
                    .into_body()
                    .with_config()
                    .limit(16 * 1024 * 1024)
                    .read_to_string()
                    .map_err(|e| ApiError { status: None, message: e.to_string() })?;
                Ok(Some(text.trim().to_string()).filter(|t| !t.is_empty()))
            }
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(err) => Err(http_error(err)),
        }
    }

    /// Waits for the automatic summary as the web page does, then downloads
    /// it. `on_pending` runs once the server is known to be writing it.
    pub fn wait_for_summary(&self, meeting_id: &str, mut on_pending: impl FnMut()) -> SummaryState {
        let started = Instant::now();
        let job = loop {
            match self.latest_job(meeting_id) {
                Ok(job) => break job,
                Err(err) if err.status == Some(404) && started.elapsed() < LOOKUP_TIMEOUT => {
                    on_pending();
                    std::thread::sleep(POLL_INTERVAL);
                }
                // No job: an existing summary (written by hand) still shows.
                Err(err) if err.status == Some(404) => return self.downloaded(meeting_id),
                Err(err) => return SummaryState::Failed(err.message),
            }
        };
        let job = match job.state() {
            JobStatus::Pending => {
                on_pending();
                match job.job_id.as_deref().filter(|id| !id.trim().is_empty()) {
                    Some(id) => match self.poll(id) {
                        Ok(job) => job,
                        Err(err) => return SummaryState::Failed(err.message),
                    },
                    None => job,
                }
            }
            _ => job,
        };
        match job.state() {
            JobStatus::Failed => SummaryState::Failed(job.error_message().unwrap_or_else(|| "总结生成失败".into())),
            JobStatus::Pending => SummaryState::Failed("总结生成超时，请稍后再打开".into()),
            _ => self.downloaded(meeting_id),
        }
    }

    fn poll(&self, job_id: &str) -> Result<SummaryJob, ApiError> {
        let started = Instant::now();
        loop {
            std::thread::sleep(POLL_INTERVAL);
            let job = self.job(job_id)?;
            if job.state() != JobStatus::Pending || started.elapsed() >= POLL_TIMEOUT {
                return Ok(job);
            }
        }
    }

    fn downloaded(&self, meeting_id: &str) -> SummaryState {
        match self.download(meeting_id) {
            Ok(Some(markdown)) => SummaryState::Ready(markdown),
            Ok(None) => SummaryState::None,
            Err(err) => SummaryState::Failed(err.message),
        }
    }

    /// The saved mind map; `None` when it was not generated yet (404).
    pub fn mindmap(&self, meeting_id: &str) -> Result<Option<String>, ApiError> {
        match self.get_json::<MindmapData>(&format!("/api2/summaries/summary/mindmap/{}", check_id(meeting_id)?)) {
            Ok(data) => Ok(data.mindmap_markdown.map(|m| m.trim().to_string()).filter(|m| !m.is_empty())),
            Err(err) if err.status == Some(404) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Generates the mind map from the summary (`POST …/mindmap`).
    pub fn generate_mindmap(&self, meeting_id: &str) -> Result<String, ApiError> {
        let id: u64 = check_id(meeting_id)?
            .parse()
            .map_err(|_| ApiError { status: None, message: "invalid GetNotic meeting id".into() })?;
        let response = ureq::post(&self.url("/api2/summaries/summary/mindmap"))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "meeting_id": id, "source_file_name": "" }))
            .map_err(http_error)?;
        let text = response.into_body().read_to_string().map_err(|e| ApiError { status: None, message: e.to_string() })?;
        let data: MindmapData = envelope_data(&text)?;
        data.mindmap_markdown
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .ok_or_else(|| ApiError { status: None, message: "思维导图生成结果为空".into() })
    }
}

fn check_id(id: &str) -> Result<&str, ApiError> {
    let id = id.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(ApiError { status: None, message: "invalid GetNotic id".into() });
    }
    Ok(id)
}

fn http_error(err: ureq::Error) -> ApiError {
    match err {
        ureq::Error::StatusCode(401) => ApiError { status: Some(401), message: "登录已过期，请重新登录".into() },
        ureq::Error::StatusCode(code) => ApiError { status: Some(code), message: format!("请求失败（HTTP {code}）") },
        other => ApiError { status: None, message: other.to_string() },
    }
}

/// `asSuccessData`: `data` of a successful envelope, else its message.
fn envelope_data<T: serde::de::DeserializeOwned + Default>(text: &str) -> Result<T, ApiError> {
    let envelope: Envelope<T> = serde_json::from_str(text)
        .context("decoding GetNotic response")
        .map_err(|e| ApiError { status: None, message: format!("{e:#}") })?;
    if !envelope.success {
        let message = envelope.message.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
        return Err(ApiError { status: None, message: message.unwrap_or_else(|| "请求失败".into()) });
    }
    Ok(envelope.data.unwrap_or_default())
}

/// A mind map node parsed from the server's Markdown outline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapNode {
    pub text: String,
    pub children: Vec<MindmapNode>,
}

/// Reads `# title`, `## branch` and `- item` lines (any indent) as a tree.
pub fn parse_mindmap(markdown: &str) -> Result<MindmapNode> {
    let mut stack: Vec<(usize, MindmapNode)> = vec![(0, MindmapNode::default())];
    for line in markdown.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() || trimmed.trim_start().starts_with("```") {
            continue;
        }
        let (depth, text) = if let Some(rest) = trimmed.trim_start().strip_prefix('#') {
            let hashes = 1 + rest.chars().take_while(|c| *c == '#').count();
            (hashes, rest.trim_start_matches('#').trim())
        } else {
            let indent = trimmed.chars().take_while(|c| c.is_whitespace()).count();
            let body = trimmed.trim_start();
            let body = body
                .strip_prefix("- ")
                .or_else(|| body.strip_prefix("* "))
                .or_else(|| body.strip_prefix("+ "))
                .unwrap_or(body);
            (10 + indent / 2, body.trim())
        };
        let text = text.replace("**", "");
        if text.is_empty() {
            continue;
        }
        while stack.len() > 1 && stack.last().is_some_and(|(d, _)| *d >= depth) {
            let (_, node) = stack.pop().expect("stack has a node");
            stack.last_mut().expect("root remains").1.children.push(node);
        }
        stack.push((depth, MindmapNode { text, children: Vec::new() }));
    }
    while stack.len() > 1 {
        let (_, node) = stack.pop().expect("stack has a node");
        stack.last_mut().expect("root remains").1.children.push(node);
    }
    let mut root = stack.pop().map(|(_, n)| n).unwrap_or_default();
    if root.children.is_empty() {
        bail!("empty mind map");
    }
    // A single `#` title becomes the root.
    if root.children.len() == 1 {
        root = root.children.remove(0);
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_status_and_errors_read_like_the_web_page() {
        let job = |status: &str| SummaryJob { status: Some(status.into()), ..Default::default() };
        assert_eq!(job("processing").state(), JobStatus::Pending);
        assert_eq!(job("RETRY_PENDING").state(), JobStatus::Pending);
        assert_eq!(job("SUCCESS").state(), JobStatus::Success);
        assert_eq!(job("failed").state(), JobStatus::Failed);
        assert_eq!(job("").state(), JobStatus::Idle);
        let short = SummaryJob { error_code: Some("TRANSCRIPTION_TOO_SHORT".into()), ..Default::default() };
        assert_eq!(short.error_message().as_deref(), Some("会议内容太短，无法生成总结"));
    }

    #[test]
    fn envelopes_return_data_or_the_message() {
        let ok: SummaryJob =
            envelope_data(r#"{"success":true,"data":{"job_id":"j1","status":"PENDING"}}"#).unwrap();
        assert_eq!(ok.job_id.as_deref(), Some("j1"));
        let err = envelope_data::<SummaryJob>(r#"{"success":false,"message":"no"}"#).unwrap_err();
        assert_eq!(err.message, "no");
    }

    #[test]
    fn mindmap_markdown_becomes_a_tree() {
        let root = parse_mindmap("# 会议\n## 议题一\n- 要点 A\n  - 细节\n- 要点 B\n## 议题二\n").unwrap();
        assert_eq!(root.text, "会议");
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.children[0].children.len(), 2);
        assert_eq!(root.children[0].children[0].children[0].text, "细节");
        assert!(parse_mindmap("\n\n").is_err());
    }

    #[test]
    fn ids_cannot_change_the_path() {
        assert!(check_id("1611").is_ok());
        assert!(check_id("../x").is_err());
        assert!(check_id("1?a=b").is_err());
    }

    #[test]
    fn groups_order_like_the_web_page_and_the_first_visible_template_wins() {
        let group = |id: i64, name: &str| SummaryGroup { id: Some(id), name: name.into(), ..Default::default() };
        let hidden = SummaryGroup { visible: Some(false), ..group(5, "隐藏") };
        let order: Vec<i64> = ordered_groups(&[group(0, "最近使用"), group(7, "会议"), hidden, group(102, "课堂"), group(3, "访谈")])
            .iter()
            .filter_map(|g| g.id)
            .collect();
        assert_eq!(order, vec![102, 3, 7, 0]);
        let template = |id: i64, visible: Option<bool>| SummaryTemplate { id: Some(id), visible, ..Default::default() };
        assert_eq!(first_template(&[template(1, Some(false)), template(2, None)]), Some(2));
        assert_eq!(first_template(&[]), None);
    }
}
