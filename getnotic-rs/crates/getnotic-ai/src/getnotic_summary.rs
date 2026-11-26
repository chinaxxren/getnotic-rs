//! A meeting's summary and mind map from the GetNotic server, as the web
//! meeting page loads them (`useMeetingSummaryGenerate.ts`,
//! `useMeetingSummaryMarkdown.ts`, `MeetingRightMindmapTab.tsx`).
//!
//! After a live recording with account auto-summary enabled, the latest `auto`
//! job is looked up (404 while it is not created yet), polled until terminal,
//! and the Markdown is downloaded. Other detail opens load existing Markdown
//! directly. The mind map is read, or generated from the summary when none
//! exists yet. Every JSON response is `{success, message, data}`.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use aliyun_oss::client::OSSClient;
use aliyun_oss::config::credentials::{Credentials, StaticCredentialsProvider};
use aliyun_oss::error::{ErrorContext, OssError, OssErrorKind};
use aliyun_oss::http::client::{HttpClient, HttpRequest, HttpResponse};
use aliyun_oss::signer::{Signer, SigningRequest, v1::V1Signer};
use aliyun_oss::types::region::Region;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::Deserialize;
use url::Url;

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

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MeetingImportTask {
    #[serde(default)]
    pub task_id: i64,
    #[serde(default)]
    pub meeting_id: Option<i64>,
    #[serde(default)]
    pub source_type: String,
    #[serde(default)]
    pub source_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub current_stage: String,
    #[serde(default)]
    pub error_code: String,
    #[serde(default)]
    pub post_processing_state: String,
    #[serde(default)]
    pub post_processing_reason: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MeetingImportUploadGrant {
    pub session_id: String,
    pub object_key: String,
    pub endpoint: String,
    pub bucket: String,
    pub part_size: u64,
    pub concurrency: usize,
    pub credentials: MeetingImportUploadCredentials,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MeetingImportUploadCredentials {
    pub access_key_id: String,
    pub access_key_secret: String,
    pub security_token: String,
    pub expiration: String,
}

#[derive(Default, Deserialize)]
struct MeetingImportTaskList {
    #[serde(default)]
    items: Vec<MeetingImportTask>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Idle,
    Pending,
    Success,
    Failed,
    Cancelled,
}

impl SummaryJob {
    /// `normalizeSummaryJobStatus`.
    pub fn state(&self) -> JobStatus {
        match self
            .status
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_uppercase()
            .as_str()
        {
            "PENDING" | "PROCESSING" | "RETRY_PENDING" => JobStatus::Pending,
            "SUCCESS" => JobStatus::Success,
            "FAILED" => JobStatus::Failed,
            "CANCELLED" => JobStatus::Cancelled,
            _ => JobStatus::Idle,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct MindmapData {
    #[serde(default)]
    mindmap_markdown: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct UserSettings {
    auto_summary_enabled: Option<bool>,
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
    pub name_key: Option<String>,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub display_order: Option<i64>,
    #[serde(default)]
    pub template_count: Option<i64>,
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
    pub image_url: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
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

    pub fn icon_url(&self) -> Option<&str> {
        self.image_url
            .as_deref()
            .or(self.icon_url.as_deref())
            .or(self.icon.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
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
/// then 课堂 and the remaining groups by server display order.
pub fn ordered_groups(groups: &[SummaryGroup]) -> Vec<SummaryGroup> {
    let priority = |g: &SummaryGroup| {
        let name = g.name.trim().to_lowercase();
        if g.id == Some(0) || g.group_type.as_deref() == Some("virtual_recent") {
            0
        } else if g.id == Some(102) || name == "lecture" || name == "课堂" {
            1
        } else {
            2
        }
    };
    let mut visible: Vec<SummaryGroup> = groups
        .iter()
        .filter(|g| g.visible != Some(false) && g.id.is_some())
        .cloned()
        .collect();
    visible.sort_by_key(|g| {
        (
            priority(g),
            g.display_order.unwrap_or(i64::MAX),
            g.id.unwrap_or(0),
        )
    });
    visible
}

/// The first visible template (`pickTemplateId`).
pub fn first_template(templates: &[SummaryTemplate]) -> Option<i64> {
    templates
        .iter()
        .find(|t| t.visible != Some(false))
        .and_then(|t| t.id)
}

/// What the summary tab shows.
#[derive(Clone, Debug, PartialEq)]
pub enum SummaryState {
    /// The server has no summary and is not writing one.
    None,
    Ready(String),
    QuotaExhausted,
    TranscriptTooShort,
    Failed(String),
}

fn summary_failure(code: Option<&str>, message: String) -> SummaryState {
    match code {
        Some(code) if code.eq_ignore_ascii_case("summary_quota_exhausted") => {
            SummaryState::QuotaExhausted
        }
        Some(code) if code.eq_ignore_ascii_case("transcription_too_short") => {
            SummaryState::TranscriptTooShort
        }
        _ => SummaryState::Failed(message),
    }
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
    agent: ureq::Agent,
}

impl SummaryClient {
    pub fn new(base_url: &str, token: &str) -> Self {
        let mut config = ureq::Agent::config_builder()
            .middleware(crate::network::observe)
            .timeout_global(Some(Duration::from_secs(120)));
        if bypass_server_proxy(base_url) {
            config = config.proxy(None);
        }
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            agent: ureq::Agent::new_with_config(config.build()),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    pub fn create_import_url(&self, url: &str) -> Result<MeetingImportTask, ApiError> {
        let response = self
            .agent
            .post(&self.url("/api2/imports/urls"))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "url": url.trim(), "title": "" }))
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| ApiError {
                status: None,
                message: err.to_string(),
            })?;
        envelope_data(&text)
    }

    pub fn import_task(&self, task_id: i64) -> Result<MeetingImportTask, ApiError> {
        self.get_json(&format!("/api2/imports/{task_id}"))
    }

    pub fn import_tasks(&self, limit: usize) -> Result<Vec<MeetingImportTask>, ApiError> {
        let list: MeetingImportTaskList =
            self.get_json(&format!("/api2/imports?limit={}", limit.clamp(1, 100)))?;
        Ok(list.items)
    }

    pub fn retry_import_task(&self, task_id: i64) -> Result<MeetingImportTask, ApiError> {
        let response = self
            .agent
            .post(&self.url(&format!("/api2/imports/{task_id}/retry")))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_empty()
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| ApiError {
                status: None,
                message: err.to_string(),
            })?;
        envelope_data(&text)
    }

    pub fn create_import_upload_session(
        &self,
        filename: &str,
        content_type: &str,
        size: u64,
    ) -> Result<MeetingImportUploadGrant, ApiError> {
        let response = self
            .agent
            .post(&self.url("/api2/imports/upload-sessions"))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({
                "filename": filename,
                "content_type": content_type,
                "size": size,
            }))
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| ApiError {
                status: None,
                message: err.to_string(),
            })?;
        envelope_data(&text)
    }

    pub fn refresh_import_upload_session(
        &self,
        session_id: &str,
    ) -> Result<MeetingImportUploadGrant, ApiError> {
        let response = self
            .agent
            .post(&self.url(&format!(
                "/api2/imports/upload-sessions/{session_id}/refresh"
            )))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_empty()
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| ApiError {
                status: None,
                message: err.to_string(),
            })?;
        envelope_data(&text)
    }

    pub fn complete_import_upload_session(
        &self,
        session_id: &str,
    ) -> Result<MeetingImportTask, ApiError> {
        let response = self
            .agent
            .post(&self.url(&format!(
                "/api2/imports/upload-sessions/{session_id}/complete"
            )))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_empty()
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| ApiError {
                status: None,
                message: err.to_string(),
            })?;
        envelope_data(&text)
    }

    /// Uses the same upload-session → OSS multipart → task workflow as the Web client.
    pub fn upload_import_file(
        &self,
        path: &Path,
        content_type: &str,
        mut on_progress: impl FnMut(f32),
    ) -> Result<MeetingImportTask> {
        let size = std::fs::metadata(path)?.len();
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("recording");
        let mut grant = self
            .create_import_upload_session(filename, content_type, size)
            .map_err(anyhow::Error::from)
            .context("requesting import upload session")?;
        let file = std::fs::File::open(path)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let client = oss_client(&grant)?;
            let bucket = client.bucket(grant.bucket.clone())?;
            let upload_id = bucket
                .initiate_multipart_upload(grant.object_key.clone())?
                .content_type(content_type)
                .send()
                .await
                .context("starting OSS multipart upload")?
                .upload_id;
            let result =
                upload_oss_parts(file, size, &mut grant, &upload_id, self, &mut on_progress)
                    .await
                    .context("uploading OSS multipart parts");
            let parts = match result {
                Ok(parts) => parts,
                Err(error) => {
                    if let Ok(client) = oss_client(&grant)
                        && let Ok(bucket) = client.bucket(grant.bucket.clone())
                    {
                        if let Ok(abort) =
                            bucket.abort_multipart_upload(grant.object_key.clone(), upload_id)
                        {
                            let _ = abort.send().await;
                        }
                    }
                    return Err(error);
                }
            };
            let client = oss_client(&grant)?;
            let bucket = client.bucket(grant.bucket.clone())?;
            let mut complete =
                bucket.complete_multipart_upload(grant.object_key.clone(), upload_id)?;
            for part in parts {
                complete = complete.part(part.number as i32, part.etag);
            }
            complete
                .send()
                .await
                .context("completing OSS multipart upload")?;
            Ok::<_, anyhow::Error>(())
        })?;
        log::info!("recording upload: submitting completed OSS upload");
        let task = self
            .complete_import_upload_session(&grant.session_id)
            .map_err(anyhow::Error::from)
            .or_else(|error| {
                if error
                    .downcast_ref::<ApiError>()
                    .is_some_and(|error| error.status.is_none())
                {
                    self.complete_import_upload_session(&grant.session_id)
                        .map_err(anyhow::Error::from)
                        .context("retrying import upload session completion")
                } else {
                    Err(error)
                }
            })
            .context("completing import upload session")?;
        log::info!(
            "recording upload: import task created task={} status={} stage={} error_code={}",
            task.task_id,
            task.status,
            task.current_stage,
            task.error_code,
        );
        on_progress(100.);
        Ok(task)
    }

    /// Template groups, with recently used ones
    /// (`/api2/summary/groups?include_recent=true&recent_limit=5`).
    pub fn groups(&self) -> Result<Vec<SummaryGroup>, ApiError> {
        self.groups_for_language("zh-CN")
    }

    pub fn groups_for_language(
        &self,
        accept_language: &str,
    ) -> Result<Vec<SummaryGroup>, ApiError> {
        let list: GroupList = self.get_json_with_language(
            "/api2/summary/groups?include_recent=true&recent_limit=5",
            accept_language,
        )?;
        Ok(ordered_groups(&list.groups))
    }

    /// Up to 20 templates of a group (`/api2/summary/templates/{id}?limit=20`).
    pub fn templates(&self, group_id: i64) -> Result<Vec<SummaryTemplate>, ApiError> {
        self.templates_for_language(group_id, "zh-CN")
    }

    pub fn templates_for_language(
        &self,
        group_id: i64,
        accept_language: &str,
    ) -> Result<Vec<SummaryTemplate>, ApiError> {
        let list: TemplateList = self.get_json_with_language(
            &format!("/api2/summary/templates/{group_id}?limit=20"),
            accept_language,
        )?;
        Ok(list.templates)
    }

    /// Submits the requested template and waits for the job before downloading.
    pub fn submit(
        &self,
        meeting_id: &str,
        template_id: i64,
        language: &str,
        regenerate: bool,
    ) -> SummaryState {
        match self.submit_job(meeting_id, template_id, language, regenerate) {
            Ok(job) => self.finish_job(meeting_id, job, false),
            Err(state) => state,
        }
    }

    fn submit_job(
        &self,
        meeting_id: &str,
        template_id: i64,
        language: &str,
        regenerate: bool,
    ) -> Result<SummaryJob, SummaryState> {
        let language = if language.trim().is_empty() {
            SUMMARY_LANGUAGE
        } else {
            language.trim()
        };
        let meeting: i64 = check_id(meeting_id)
            .map_err(|err| SummaryState::Failed(err.message))?
            .parse()
            .map_err(|_| SummaryState::Failed("invalid GetNotic meeting id".into()))?;
        let response = self
            .agent
            .post(&self.url("/api2/summary/submit"))
            .header("Authorization", format!("Bearer {}", self.token))
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(serde_json::json!({
                "meetingId": meeting,
                "templateId": template_id,
                "language": language,
                "summaryType": SUMMARY_TYPE,
                "regenerate": regenerate,
            }))
            .map_err(|err| SummaryState::Failed(http_error(err).message))?;
        let status = response.status();
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|err| SummaryState::Failed(http_error(err).message))?;
        submitted_job(status.as_u16(), &text)
    }

    fn get_json<T: serde::de::DeserializeOwned + Default>(
        &self,
        path: &str,
    ) -> Result<T, ApiError> {
        self.get_json_with_language(path, "")
    }

    fn get_json_with_language<T: serde::de::DeserializeOwned + Default>(
        &self,
        path: &str,
        accept_language: &str,
    ) -> Result<T, ApiError> {
        let mut request = self
            .agent
            .get(&self.url(path))
            .header("Authorization", format!("Bearer {}", self.token));
        if !accept_language.trim().is_empty() {
            request = request.header("Accept-Language", accept_language.trim());
        }
        let response = request.call().map_err(http_error)?;
        let text = response.into_body().read_to_string().map_err(http_error)?;
        envelope_data(&text)
    }

    /// The latest automatic summary job of server meeting `meeting_id`.
    pub fn latest_job(&self, meeting_id: &str) -> Result<SummaryJob, ApiError> {
        self.get_json(&format!(
            "/api2/summaries/summary/jobs/latest?meeting_id={}&summary_type=auto",
            check_id(meeting_id)?
        ))
    }

    /// Whether the account creates a summary automatically after recording.
    pub fn auto_summary_enabled(&self) -> Result<bool, ApiError> {
        self.get_json::<UserSettings>("/api2/user/settings")
            .map(|settings| settings.auto_summary_enabled.unwrap_or(true))
    }

    pub fn set_auto_summary_enabled(&self, enabled: bool) -> Result<bool, ApiError> {
        let response = self
            .agent
            .patch(&self.url("/api2/user/settings"))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "auto_summary_enabled": enabled }))
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|e| ApiError {
                status: None,
                message: e.to_string(),
            })?;
        envelope_data::<UserSettings>(&text)
            .map(|settings| settings.auto_summary_enabled.unwrap_or(enabled))
    }

    pub fn job(&self, job_id: &str) -> Result<SummaryJob, ApiError> {
        self.get_json(&format!(
            "/api2/summaries/summary/jobs/{}",
            check_id(job_id)?
        ))
    }

    /// The newest summary Markdown; `None` when the server has none (404).
    pub fn download(&self, meeting_id: &str) -> Result<Option<String>, ApiError> {
        let result = self
            .agent
            .get(&self.url(&format!(
                "/api2/summaries/summary/download/{}",
                check_id(meeting_id)?
            )))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        match result {
            Ok(response) => {
                let text = response
                    .into_body()
                    .with_config()
                    .limit(16 * 1024 * 1024)
                    .read_to_string()
                    .map_err(http_error)?;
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
        if job.state() == JobStatus::Pending {
            on_pending();
        }
        self.finish_job(meeting_id, job, true)
    }

    fn finish_job(&self, meeting_id: &str, mut job: SummaryJob, automatic: bool) -> SummaryState {
        if job.state() == JobStatus::Pending || (!automatic && job.state() == JobStatus::Idle) {
            let Some(id) = job.job_id.as_deref().filter(|id| !id.trim().is_empty()) else {
                return SummaryState::Failed(getnotic_i18n::tr("Summary job ID is missing").into());
            };
            job = match self.poll(id) {
                Ok(job) => job,
                Err(err) => return SummaryState::Failed(err.message),
            };
        }
        match job.state() {
            JobStatus::Failed => summary_failure(
                job.error_code.as_deref().or(job.code.as_deref()),
                job.error
                    .filter(|message| !message.trim().is_empty())
                    .unwrap_or_else(|| getnotic_i18n::tr("Summary generation failed").into()),
            ),
            JobStatus::Pending => SummaryState::Failed("总结生成超时，请稍后再打开".into()),
            JobStatus::Success => self.downloaded(meeting_id),
            JobStatus::Idle if automatic => self.downloaded(meeting_id),
            _ => SummaryState::Failed(
                job.error
                    .unwrap_or_else(|| getnotic_i18n::tr("Summary generation failed").into()),
            ),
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

    /// Loads an existing summary without waiting for an automatic job.
    pub fn load_summary(&self, meeting_id: &str) -> SummaryState {
        self.downloaded(meeting_id)
    }

    /// The saved mind map; `None` when it was not generated yet (404).
    pub fn mindmap(&self, meeting_id: &str) -> Result<Option<String>, ApiError> {
        match self.get_json::<MindmapData>(&format!(
            "/api2/summaries/summary/mindmap/{}",
            check_id(meeting_id)?
        )) {
            Ok(data) => Ok(data
                .mindmap_markdown
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())),
            Err(err) if err.status == Some(404) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Generates the mind map from the summary (`POST …/mindmap`).
    pub fn generate_mindmap(&self, meeting_id: &str) -> Result<String, ApiError> {
        let id: u64 = check_id(meeting_id)?.parse().map_err(|_| ApiError {
            status: None,
            message: "invalid GetNotic meeting id".into(),
        })?;
        let response = self
            .agent
            .post(&self.url("/api2/summaries/summary/mindmap"))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "meeting_id": id, "source_file_name": "" }))
            .map_err(http_error)?;
        let text = response
            .into_body()
            .read_to_string()
            .map_err(|e| ApiError {
                status: None,
                message: e.to_string(),
            })?;
        let data: MindmapData = envelope_data(&text)?;
        data.mindmap_markdown
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .ok_or_else(|| ApiError {
                status: None,
                message: "思维导图生成结果为空".into(),
            })
    }
}

fn bypass_server_proxy(base_url: &str) -> bool {
    getnotic_core::access::is_loopback_url(base_url)
        || getnotic_core::access::is_private_network_url(base_url)
}

#[derive(Clone, Debug)]
struct UploadedPart {
    number: u32,
    etag: String,
}

async fn upload_oss_parts(
    mut file: File,
    size: u64,
    grant: &mut MeetingImportUploadGrant,
    upload_id: &str,
    api: &SummaryClient,
    on_progress: &mut dyn FnMut(f32),
) -> Result<Vec<UploadedPart>> {
    anyhow::ensure!(grant.part_size > 0, "OSS returned an invalid part size");
    let part_size = grant.part_size;
    let total = size.div_ceil(part_size).max(1);
    anyhow::ensure!(total <= 10_000, "file exceeds OSS multipart limit");
    let concurrency = grant.concurrency.clamp(1, 8);
    let mut uploaded = Vec::with_capacity(total as usize);
    let mut completed = 0u64;
    let mut number = 1u32;
    while number as u64 <= total {
        if let Ok(expiration) = chrono::DateTime::parse_from_rfc3339(&grant.credentials.expiration)
            && expiration.timestamp() <= chrono::Utc::now().timestamp() + 120
        {
            let refreshed = api.refresh_import_upload_session(&grant.session_id)?;
            anyhow::ensure!(
                refreshed.object_key == grant.object_key && refreshed.bucket == grant.bucket,
                "OSS upload session changed while refreshing credentials"
            );
            *grant = refreshed;
        }
        let client = oss_client(grant)?;
        let mut tasks = tokio::task::JoinSet::new();
        let batch_end = (number as u64 + concurrency as u64 - 1).min(total);
        while number as u64 <= batch_end {
            let len = part_size.min(size.saturating_sub((number as u64 - 1) * part_size)) as usize;
            let mut bytes = vec![0; len];
            file.read_exact(&mut bytes)?;
            let task_client = client.clone();
            let bucket_name = grant.bucket.clone();
            let key = grant.object_key.clone();
            let upload_id = upload_id.to_string();
            let part_number = number;
            tasks.spawn(async move {
                let bucket = task_client.bucket(bucket_name)?;
                let mut last = None;
                for attempt in 0..3 {
                    match bucket
                        .upload_part(key.clone(), upload_id.clone(), part_number)?
                        .body(bytes.clone())
                        .send()
                        .await
                    {
                        Ok(part) => {
                            return Ok::<_, anyhow::Error>((part_number, part.etag, len as u64));
                        }
                        Err(error) => {
                            last = Some(anyhow::Error::from(error));
                            if attempt < 2 {
                                tokio::time::sleep(Duration::from_millis(250 * (attempt + 1)))
                                    .await;
                            }
                        }
                    }
                }
                Err(last.unwrap_or_else(|| anyhow::anyhow!("OSS part upload failed")))
            });
            number += 1;
        }
        while let Some(result) = tasks.join_next().await {
            let (number, etag, bytes) = result.context("OSS upload worker failed")??;
            uploaded.push(UploadedPart { number, etag });
            completed += bytes;
            on_progress(
                (completed as f32 / size.max(1) as f32 * 100.)
                    .round()
                    .min(99.),
            );
        }
    }
    uploaded.sort_by_key(|part| part.number);
    Ok(uploaded)
}

fn oss_client(grant: &MeetingImportUploadGrant) -> Result<OSSClient> {
    let endpoint = if grant.endpoint.contains("://") {
        grant.endpoint.clone()
    } else {
        format!("https://{}", grant.endpoint)
    };
    let endpoint_url = Url::parse(&endpoint).context("invalid OSS endpoint")?;
    anyhow::ensure!(
        endpoint_url.scheme() == "https",
        "OSS endpoint must use HTTPS"
    );
    anyhow::ensure!(
        endpoint_url.path() == "/" && endpoint_url.query().is_none(),
        "OSS endpoint must be a host URL"
    );
    let host = endpoint_url
        .host_str()
        .context("OSS endpoint has no host")?;
    let region = host
        .strip_prefix("oss-")
        .and_then(|name| name.split('.').next())
        .unwrap_or("custom");
    let mut credentials = Credentials::builder()
        .access_key_id(grant.credentials.access_key_id.clone())
        .access_key_secret(grant.credentials.access_key_secret.clone());
    if !grant.credentials.security_token.is_empty() {
        credentials = credentials.security_token(grant.credentials.security_token.clone());
    }
    Ok(OSSClient::builder()
        .region(Region::custom(host, region))
        .credentials_provider(StaticCredentialsProvider::new(credentials.build()?))
        .http_client(TunOssHttpClient::new()?)
        .signer(StsSigner)
        .endpoint(host)
        .build()?)
}

struct StsSigner;

struct TunOssHttpClient(reqwest::Client);

impl TunOssHttpClient {
    fn new() -> aliyun_oss::error::Result<Self> {
        reqwest::Client::builder()
            .no_proxy()
            .http1_only()
            .timeout(Duration::from_secs(60))
            .build()
            .map(Self)
            .map_err(|error| OssError {
                kind: OssErrorKind::ConfigError,
                context: Box::new(ErrorContext {
                    operation: Some("create OSS HTTP client".into()),
                    ..Default::default()
                }),
                source: Some(Box::new(error)),
            })
    }
}

#[async_trait]
impl HttpClient for TunOssHttpClient {
    async fn send(&self, request: HttpRequest) -> aliyun_oss::error::Result<HttpResponse> {
        let mut outgoing = self.0.request(request.method, &request.uri);
        for (name, value) in request.headers.iter() {
            outgoing = outgoing.header(name, value);
        }
        if let Some(body) = request.body {
            outgoing = outgoing.body(body);
        }
        let response = outgoing.send().await.map_err(OssError::transport)?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.bytes().await.map_err(OssError::transport)?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

impl Signer for StsSigner {
    fn sign(
        &self,
        request: &mut SigningRequest,
        credentials: &Credentials,
    ) -> aliyun_oss::error::Result<()> {
        if let Some(token) = credentials.security_token() {
            request
                .headers
                .push(("x-oss-security-token".into(), token.to_string()));
        }
        <V1Signer as Signer>::sign(&V1Signer, request, credentials)
    }
}

fn check_id(id: &str) -> Result<&str, ApiError> {
    let id = id.trim();
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError {
            status: None,
            message: "invalid GetNotic id".into(),
        });
    }
    Ok(id)
}

fn http_error(err: ureq::Error) -> ApiError {
    match err {
        ureq::Error::StatusCode(401) => ApiError {
            status: Some(401),
            message: "登录已过期，请重新登录".into(),
        },
        ureq::Error::StatusCode(code) => ApiError {
            status: Some(code),
            message: format!("请求失败（HTTP {code}）"),
        },
        ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::ConnectionFailed
        | ureq::Error::HostNotFound
        | ureq::Error::Tls(_) => ApiError {
            status: None,
            message: getnotic_i18n::tr("Network unavailable").into(),
        },
        other => ApiError {
            status: None,
            message: other.to_string(),
        },
    }
}

fn submitted_job(status: u16, text: &str) -> Result<SummaryJob, SummaryState> {
    if (200..300).contains(&status) {
        if let Ok(job) = envelope_data::<SummaryJob>(text) {
            return Ok(job);
        }
    }
    let json: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let fallback = || {
        if (200..300).contains(&status) {
            getnotic_i18n::tr("Summary generation failed").into()
        } else {
            http_error(ureq::Error::StatusCode(status)).message
        }
    };
    Err(summary_failure(
        json.get("error_key").and_then(serde_json::Value::as_str),
        json.get("message")
            .and_then(serde_json::Value::as_str)
            .filter(|message| !message.trim().is_empty())
            .map_or_else(fallback, str::to_owned),
    ))
}

/// `asSuccessData`: `data` of a successful envelope, else its message.
fn envelope_data<T: serde::de::DeserializeOwned + Default>(text: &str) -> Result<T, ApiError> {
    let envelope: Envelope<T> = serde_json::from_str(text)
        .context("decoding GetNotic response")
        .map_err(|e| ApiError {
            status: None,
            message: format!("{e:#}"),
        })?;
    if !envelope.success {
        let message = envelope
            .message
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());
        return Err(ApiError {
            status: None,
            message: message.unwrap_or_else(|| "请求失败".into()),
        });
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
            stack
                .last_mut()
                .expect("root remains")
                .1
                .children
                .push(node);
        }
        stack.push((
            depth,
            MindmapNode {
                text,
                children: Vec::new(),
            },
        ));
    }
    while stack.len() > 1 {
        let (_, node) = stack.pop().expect("stack has a node");
        stack
            .last_mut()
            .expect("root remains")
            .1
            .children
            .push(node);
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
    fn account_auto_summary_setting_defaults_to_web_default() {
        assert_eq!(
            serde_json::from_str::<UserSettings>("{}")
                .unwrap()
                .auto_summary_enabled,
            None
        );
        assert_eq!(
            serde_json::from_str::<UserSettings>(r#"{"auto_summary_enabled":false}"#)
                .unwrap()
                .auto_summary_enabled,
            Some(false)
        );
    }

    #[test]
    fn local_server_addresses_bypass_environment_proxy() {
        assert!(bypass_server_proxy("http://127.0.0.1:3000"));
        assert!(bypass_server_proxy("http://192.168.1.106:3000"));
        assert!(bypass_server_proxy("http://getnotic.local:3000"));
        assert!(!bypass_server_proxy("https://api.getnotic.com"));
    }

    #[test]
    fn sts_signer_sends_and_signs_the_security_token() {
        let credentials = Credentials::builder()
            .access_key_id("test-ak")
            .access_key_secret("test-sk")
            .security_token("test-sts")
            .build()
            .unwrap();
        let mut request = SigningRequest {
            method: "PUT".into(),
            uri: "/bucket/object".into(),
            region: "cn-hangzhou".into(),
            query_params: vec![("partNumber".into(), "1".into())],
            headers: vec![("content-md5".into(), "hash".into())],
            timestamp: "20261104T000000Z".into(),
        };

        StsSigner.sign(&mut request, &credentials).unwrap();

        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| { name == "x-oss-security-token" && value == "test-sts" })
        );
        let signed_with_sts = request
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .unwrap()
            .1
            .clone();
        let without_sts = Credentials::builder()
            .access_key_id("test-ak")
            .access_key_secret("test-sk")
            .build()
            .unwrap();
        let mut request_without_sts = SigningRequest {
            method: "PUT".into(),
            uri: "/bucket/object".into(),
            region: "cn-hangzhou".into(),
            query_params: vec![("partNumber".into(), "1".into())],
            headers: vec![("content-md5".into(), "hash".into())],
            timestamp: "20261104T000000Z".into(),
        };
        <V1Signer as Signer>::sign(&V1Signer, &mut request_without_sts, &without_sts).unwrap();
        let signed_without_sts = request_without_sts
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .unwrap()
            .1
            .clone();
        assert_ne!(signed_with_sts, signed_without_sts);
    }

    #[test]
    fn job_status_and_errors_read_like_the_web_page() {
        let job = |status: &str| SummaryJob {
            status: Some(status.into()),
            ..Default::default()
        };
        assert_eq!(job("processing").state(), JobStatus::Pending);
        assert_eq!(job("RETRY_PENDING").state(), JobStatus::Pending);
        assert_eq!(job("SUCCESS").state(), JobStatus::Success);
        assert_eq!(job("failed").state(), JobStatus::Failed);
        assert_eq!(job("").state(), JobStatus::Idle);
        let network = http_error(ureq::Error::ConnectionFailed);
        assert_eq!(network.status, None);
        assert_eq!(network.message, getnotic_i18n::tr("Network unavailable"));
    }

    #[test]
    fn summary_submit_and_poll_follow_the_job_contract() {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::net::TcpListener;

        let run = |responses: Vec<(&'static str, u16, &'static str)>| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let client = SummaryClient::new(
                &format!("http://{}", listener.local_addr().unwrap()),
                "test",
            );
            let server = std::thread::spawn(move || {
                for (expected, status, body) in responses {
                    let (socket, _) = listener.accept().unwrap();
                    let mut input = BufReader::new(socket);
                    let mut line = String::new();
                    input.read_line(&mut line).unwrap();
                    assert!(line.starts_with(expected), "{line}");
                    let mut content_length = 0;
                    loop {
                        line.clear();
                        assert_ne!(input.read_line(&mut line).unwrap(), 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(length) =
                            line.to_ascii_lowercase().strip_prefix("content-length:")
                        {
                            content_length = length.trim().parse().unwrap();
                        }
                    }
                    input.read_exact(&mut vec![0; content_length]).unwrap();
                    write!(input.get_mut(), "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                }
            });
            let state = client.submit("1", 2, "en", false);
            server.join().unwrap();
            state
        };
        let submit = "POST /api2/summary/submit ";
        let poll = "GET /api2/summaries/summary/jobs/j1 ";
        let pending = r#"{"success":true,"data":{"job_id":"j1","status":"PENDING"}}"#;
        assert_eq!(
            run(vec![(
                submit,
                429,
                r#"{"success":false,"error_key":"summary_quota_exhausted","message":"limit"}"#
            )]),
            SummaryState::QuotaExhausted
        );
        assert_eq!(
            run(vec![(
                submit,
                200,
                r#"{"success":true,"data":{"job_id":"j1","status":"FAILED","error_code":"transcription_too_short"}}"#
            )]),
            SummaryState::TranscriptTooShort
        );
        assert_eq!(
            run(vec![
                (submit, 200, pending),
                (
                    poll,
                    200,
                    r#"{"success":true,"data":{"status":"FAILED","error_code":"summary_quota_exhausted"}}"#
                )
            ]),
            SummaryState::QuotaExhausted
        );
        assert!(
            matches!(run(vec![(submit, 200, pending), (poll, 404, "")]), SummaryState::Failed(message) if message.contains("404"))
        );
        assert_eq!(
            run(vec![
                (submit, 200, pending),
                (
                    poll,
                    200,
                    r#"{"success":true,"data":{"status":"RETRY_PENDING"}}"#
                ),
                (poll, 200, r#"{"success":true,"data":{"status":"SUCCESS"}}"#),
                ("GET /api2/summaries/summary/download/1 ", 200, "# Summary"),
            ]),
            SummaryState::Ready("# Summary".into())
        );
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
    fn import_task_accepts_omitted_empty_fields() {
        let task: MeetingImportTask =
            envelope_data(r#"{"success":true,"data":{"task_id":42,"status":"pending"}}"#).unwrap();
        assert_eq!(task.task_id, 42);
        assert_eq!(task.error_code, "");
        assert_eq!(task.post_processing_reason, "");
    }

    #[test]
    fn mindmap_markdown_becomes_a_tree() {
        let root =
            parse_mindmap("# 会议\n## 议题一\n- 要点 A\n  - 细节\n- 要点 B\n## 议题二\n").unwrap();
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
        let group = |id: i64, name: &str| SummaryGroup {
            id: Some(id),
            name: name.into(),
            ..Default::default()
        };
        let hidden = SummaryGroup {
            visible: Some(false),
            ..group(5, "隐藏")
        };
        let order: Vec<i64> = ordered_groups(&[
            group(0, "最近使用"),
            group(7, "会议"),
            hidden,
            group(102, "课堂"),
            group(3, "访谈"),
        ])
        .iter()
        .filter_map(|g| g.id)
        .collect();
        assert_eq!(order, vec![0, 102, 3, 7]);
        let template = |id: i64, visible: Option<bool>| SummaryTemplate {
            id: Some(id),
            visible,
            ..Default::default()
        };
        assert_eq!(
            first_template(&[template(1, Some(false)), template(2, None)]),
            Some(2)
        );
        assert_eq!(first_template(&[]), None);
    }
}
