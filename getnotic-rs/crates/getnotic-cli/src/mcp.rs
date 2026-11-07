//! The stdio MCP server (`MCPProtocol.swift`, `MCPDispatcher.swift`,
//! `FileLibraryToolProvider.swift`): newline-delimited JSON-RPC 2.0. The
//! handshake and `tools/list` always work; meeting tools need the meeting
//! grant, screen tools the separate screen grant.

use std::io::{BufRead as _, Write as _};

use chrono::{DateTime, Utc};
use getnotic_core::access;
use serde_json::{Value, json};

use crate::session::{GetOptions, Session, day_bounds, local_day, seconds_from_stamp};
use crate::{briefing, json as swift_json, personal, search, session};

pub const PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];
pub const MAXIMUM_RECORD_BYTES: usize = 1_048_576;
pub const INSTRUCTIONS: &str = "GetNotic is the user's local memory of their meetings, screen, and what they shared about themselves. At the start of a session, call get_briefing. Before asking the user about past work, decisions, commitments, or where something stands, search GetNotic first.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolErrorCode {
    AccessDisabled,
    PersonalContextDisabled,
    PersonalContextUnavailable,
    AppNotRunning,
    EngineUnavailable,
    ModelLoadingTimeout,
    MeetingNotFound,
    AmbiguousId,
    UnknownTool,
    InvalidArguments,
}

impl ToolErrorCode {
    pub fn raw(self) -> &'static str {
        match self {
            Self::AccessDisabled => "access_disabled",
            Self::PersonalContextDisabled => "personal_context_disabled",
            Self::PersonalContextUnavailable => "personal_context_unavailable",
            Self::AppNotRunning => "app_not_running",
            Self::EngineUnavailable => "engine_unavailable",
            Self::ModelLoadingTimeout => "model_loading_timeout",
            Self::MeetingNotFound => "meeting_not_found",
            Self::AmbiguousId => "ambiguous_id",
            Self::UnknownTool => "unknown_tool",
            Self::InvalidArguments => "invalid_arguments",
        }
    }
}

/// A `tools/call` result in MCP content form.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(text: &str) -> Self {
        Self {
            text: text.to_string(),
            is_error: false,
        }
    }

    /// `[<code>] <message>`.
    pub fn error(code: ToolErrorCode, message: &str) -> Self {
        Self {
            text: format!("[{}] {message}", code.raw()),
            is_error: true,
        }
    }

    pub fn json(&self) -> Value {
        json!({"content": [{"type": "text", "text": self.text}], "isError": self.is_error})
    }
}

/// Tools in `tools/list` order with their descriptions and schemas.
pub fn tools() -> Vec<Value> {
    let tool = |name: &str, description: &str, schema: Value| json!({"name": name, "description": description, "inputSchema": schema});
    vec![
        tool(
            briefing::TOOL_NAME,
            briefing::DESCRIPTION,
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "list_meetings",
            "List recorded meetings, newest first. Returns id, title, date, and duration for each; include \"summary\" adds each meeting's summary, so one call covers several meetings.",
            json!({"type": "object", "properties": {
                "limit": {"type": "integer", "description": format!("Maximum meetings to return (default 20; with summaries default {}, at most {}).", session::DEFAULT_SUMMARY_LIST_COUNT, session::MAXIMUM_SUMMARY_LIST_COUNT)},
                "include": {"type": "string", "description": format!("\"summary\" adds each meeting's summary. The summaries share {} characters; a cut one has summary_truncated, and get_meeting reads it whole.", session::LIST_SUMMARY_BUDGET)},
                "since": {"type": "string", "description": "Only meetings on or after this local calendar day (YYYY-MM-DD)."},
                "query": {"type": "string", "description": "Case-insensitive title substring filter."},
            }}),
        ),
        tool(
            "get_meeting",
            "Fetch one meeting as markdown. Sections: metadata, summary, transcript. A long transcript comes in windows of max_characters; a cut window ends with the transcript_from value that continues it.",
            json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "Short id from list_meetings, full UUID, or \"latest\"."},
                "include": {"type": "string", "description": "Comma-separated subset of metadata,summary,transcript. Default: all three."},
                "transcript_from": {"type": "string", "description": "Optional HH:MM:SS; the transcript starts at the first line at or after it."},
                "max_characters": {"type": "integer", "description": "Transcript characters per call (default 40,000, maximum 200,000)."},
            }, "required": ["id"]}),
        ),
        tool(
            "search_meetings",
            "Word search across meeting titles, summaries, and transcripts. Meetings with every query word (any order, case- and accent-insensitive) come first, then partial matches; rare words weigh more, exact-phrase hits lead, and ties keep recency. Words of up to three letters or digits match only whole words. Wrap the query in double quotes for an exact phrase. Hits carry kind, snippet, and timestamp; one meeting gives at most five transcript hits.",
            json!({"type": "object", "properties": {
                "query": {"type": "string", "description": "Text to search for."},
                "limit": {"type": "integer", "description": "Maximum hits (default 50)."},
            }, "required": ["query"]}),
        ),
        tool(
            personal::NAME,
            "Get what the user shared about themselves (facts, preferences, goals, principles) that is relevant to a task, most relevant first. Only items the user marked as shared are returned. The user writes and shares them, under a separate permission, in the Mac app; the Windows and Linux app has neither, so there they come only from a library that came from a Mac.",
            json!({"type": "object", "properties": {
                "task": {"type": "string", "description": "What you are helping with, in a sentence (for example \"Evaluate a job offer\")."},
                "kinds": {"type": "array", "items": {"type": "string", "enum": ["fact", "preference", "goal", "principle"]}, "description": "Optional: only these kinds."},
                "max_items": {"type": "integer", "description": format!("Maximum items (default {}, maximum {}).", personal::DEFAULT_ITEMS, personal::MAXIMUM_ITEMS)},
            }, "required": ["task"]}),
        ),
    ]
}

const MEETING_TOOLS: &[&str] = &["list_meetings", "get_meeting", "search_meetings"];

/// JSON numbers that are exact integers.
fn int_value(value: &Value) -> Option<i64> {
    if let Some(i) = value.as_i64() {
        return Some(i);
    }
    let f = value.as_f64()?;
    (f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0).then_some(f as i64)
}

fn bounded(arguments: &Value, name: &str, default: i64, maximum: i64) -> Result<i64, ToolResult> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(raw) => int_value(raw)
            .filter(|v| (1..=maximum).contains(v))
            .ok_or_else(|| {
                ToolResult::error(
                    ToolErrorCode::InvalidArguments,
                    &format!("\"{name}\" must be an integer between 1 and {maximum}."),
                )
            }),
    }
}

fn read_failure(err: anyhow::Error) -> ToolResult {
    ToolResult::error(
        ToolErrorCode::MeetingNotFound,
        &format!("Could not read the meeting library: {err}"),
    )
}

pub struct Provider {
    pub session: Session,
    /// Fixed clock for tests.
    pub now: Option<DateTime<Utc>>,
}

impl Provider {
    fn now(&self) -> DateTime<Utc> {
        self.now.unwrap_or_else(Utc::now)
    }

    fn meetings_authorized(&self) -> bool {
        access::meetings_access_authorized(&self.session.paths)
    }

    pub fn briefing(&self) -> String {
        briefing::render(
            &self.session,
            self.meetings_authorized(),
            self.now(),
            briefing::Vocabulary::Mcp,
        )
    }

    pub fn call(&self, name: &str, arguments: &Value) -> ToolResult {
        if MEETING_TOOLS.contains(&name) && !self.meetings_authorized() {
            return ToolResult::error(
                ToolErrorCode::AccessDisabled,
                access::MEETINGS_DISABLED_MESSAGE,
            );
        }
        let result = match name {
            "list_meetings" => self.list_meetings(arguments),
            "get_meeting" => self.get_meeting(arguments),
            "search_meetings" => self.search_meetings(arguments),
            personal::NAME => self.personal_context(arguments),
            briefing::TOOL_NAME => Ok(ToolResult::text(&self.briefing())),
            _ => {
                let names: Vec<String> = tools()
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .collect();
                Err(ToolResult::error(
                    ToolErrorCode::UnknownTool,
                    &format!("No tool named \"{name}\". Available: {}.", names.join(", ")),
                ))
            }
        };
        result.unwrap_or_else(|failure| failure)
    }

    fn list_meetings(&self, arguments: &Value) -> Result<ToolResult, ToolResult> {
        let include = arguments
            .get("include")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let include_summary = session::list_includes_summary(include).map_err(|err| {
            ToolResult::error(
                ToolErrorCode::InvalidArguments,
                &match err {
                    session::ListIncludeError::Transcript => "list_meetings doesn't include transcripts. Read one meeting's with get_meeting.".to_string(),
                    session::ListIncludeError::Unknown(values) => format!(
                        "Unknown include value(s): {}. list_meetings takes \"summary\".",
                        values.join(", ")
                    ),
                },
            )
        })?;
        let mut meetings = self.session.meetings().map_err(read_failure)?;
        if let Some(query) = arguments
            .get("query")
            .and_then(Value::as_str)
            .filter(|q| !q.is_empty())
        {
            let needle = query.to_lowercase();
            meetings.retain(|m| m.title.to_lowercase().contains(&needle));
        }
        if let Some(raw) = arguments.get("since").filter(|v| !v.is_null()) {
            let text = raw.as_str().unwrap_or_default();
            let Some(day) = local_day(text) else {
                return Err(ToolResult::error(
                    ToolErrorCode::InvalidArguments,
                    &format!(
                        "\"since\" must be a real local calendar day formatted YYYY-MM-DD, got \"{text}\"."
                    ),
                ));
            };
            let start = day_bounds(day).0;
            meetings.retain(|m| m.started_at >= start);
        }
        let limit = if include_summary {
            bounded(
                arguments,
                "limit",
                session::DEFAULT_SUMMARY_LIST_COUNT as i64,
                session::MAXIMUM_SUMMARY_LIST_COUNT as i64,
            )?
        } else {
            bounded(arguments, "limit", 20, 1000)?
        } as usize;
        meetings.truncate(limit);
        Ok(ToolResult::text(&session::list_json(
            &self.session,
            &meetings,
            include_summary,
        )))
    }

    fn get_meeting(&self, arguments: &Value) -> Result<ToolResult, ToolResult> {
        let Some(id) = arguments
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.chars().count() <= 64)
        else {
            return Err(ToolResult::error(
                ToolErrorCode::InvalidArguments,
                "get_meeting requires an \"id\" string (short id, full UUID, or \"latest\").",
            ));
        };
        let mut options = match arguments
            .get("include")
            .and_then(Value::as_str)
            .filter(|i| !i.is_empty())
        {
            None => GetOptions::all(),
            Some(include) => {
                let parts: Vec<String> = include
                    .to_lowercase()
                    .split(',')
                    .map(|p| p.trim().to_string())
                    .collect();
                GetOptions {
                    include_summary: parts.iter().any(|p| p == "summary"),
                    include_transcript: parts.iter().any(|p| p == "transcript"),
                    include_metadata: parts.iter().any(|p| p == "metadata"),
                    transcript_characters: None,
                    transcript_from: None,
                }
            }
        };
        options.transcript_characters =
            Some(bounded(arguments, "max_characters", 40_000, 200_000)? as usize);
        if let Some(raw) = arguments.get("transcript_from").filter(|v| !v.is_null()) {
            let seconds = raw.as_str().and_then(seconds_from_stamp).ok_or_else(|| {
                ToolResult::error(
                    ToolErrorCode::InvalidArguments,
                    "\"transcript_from\" must be a time such as 00:42:10.",
                )
            })?;
            options.transcript_from = Some(seconds);
        }
        let meetings = self.session.meetings().map_err(read_failure)?;
        let needle = id.to_lowercase();
        if needle != "latest" && uuid::Uuid::parse_str(&needle).is_err() {
            let matches = self.session.prefix_matches(&needle, &meetings);
            if matches.len() > 1 {
                return Err(ToolResult::error(
                    ToolErrorCode::AmbiguousId,
                    &format!(
                        "\"{id}\" matches several meetings ({}). Use a longer id.",
                        matches.join(", ")
                    ),
                ));
            }
        }
        let Some(meeting) = self.session.find(id, &meetings) else {
            return Err(ToolResult::error(
                ToolErrorCode::MeetingNotFound,
                &format!(
                    "No meeting matches \"{id}\". Use list_meetings or search_meetings to find ids."
                ),
            ));
        };
        Ok(ToolResult::text(&session::get_markdown(
            &self.session,
            &meeting,
            &options,
        )))
    }

    fn search_meetings(&self, arguments: &Value) -> Result<ToolResult, ToolResult> {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if query.is_empty() || query.chars().count() > search::MAXIMUM_QUERY_CHARACTERS {
            return Err(ToolResult::error(
                ToolErrorCode::InvalidArguments,
                &format!(
                    "search_meetings requires a non-empty \"query\" string of at most {} characters.",
                    search::MAXIMUM_QUERY_CHARACTERS
                ),
            ));
        }
        let limit = bounded(
            arguments,
            "limit",
            search::DEFAULT_LIMIT as i64,
            search::MAXIMUM_SEARCH_HITS as i64,
        )?;
        let meetings = self.session.meetings().map_err(read_failure)?;
        let hits = search::hits(
            &self.session,
            query,
            limit as usize,
            &meetings,
            Some(search::MAXIMUM_TRANSCRIPT_HITS_PER_MEETING),
            true,
        );
        Ok(ToolResult::text(&session::search_json(&hits)))
    }

    fn personal_context(&self, arguments: &Value) -> Result<ToolResult, ToolResult> {
        let paths = &self.session.paths;
        if !access::personal_context_enabled(paths) {
            return Err(ToolResult::error(
                ToolErrorCode::PersonalContextDisabled,
                personal::DISABLED_MESSAGE,
            ));
        }
        let Some(task) = arguments.get("task").and_then(Value::as_str) else {
            return Err(ToolResult::error(
                ToolErrorCode::InvalidArguments,
                &format!("{} requires a \"task\" string.", personal::NAME),
            ));
        };
        let mut kinds: Option<Vec<String>> = None;
        if let Some(raw) = arguments.get("kinds").filter(|v| !v.is_null()) {
            let invalid = || {
                ToolResult::error(
                    ToolErrorCode::InvalidArguments,
                    "\"kinds\" must be an array of strings.",
                )
            };
            let values = raw.as_array().ok_or_else(invalid)?;
            kinds = Some(
                values
                    .iter()
                    .map(|v| v.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(invalid)?,
            );
        }
        let mut max_items = None;
        if let Some(raw) = arguments.get("max_items").filter(|v| !v.is_null()) {
            max_items = Some(int_value(raw).ok_or_else(|| {
                ToolResult::error(
                    ToolErrorCode::InvalidArguments,
                    &format!(
                        "\"max_items\" must be an integer between 1 and {}.",
                        personal::MAXIMUM_ITEMS
                    ),
                )
            })?);
        }
        match personal::report(paths, task, kinds.as_deref(), max_items) {
            Ok(report) => Ok(ToolResult::text(&swift_json::pretty(&report, false))),
            Err(personal::Failure::Disabled) => Err(ToolResult::error(
                ToolErrorCode::PersonalContextDisabled,
                personal::DISABLED_MESSAGE,
            )),
            Err(personal::Failure::Unavailable) => Err(ToolResult::error(
                ToolErrorCode::PersonalContextUnavailable,
                personal::UNAVAILABLE_MESSAGE,
            )),
            Err(failure) => Err(ToolResult::error(
                ToolErrorCode::InvalidArguments,
                &failure.message(),
            )),
        }
    }
}

// ---------------------------------------------------------------- JSON-RPC

/// A JSON-RPC request ID; `None` marks a notification.
#[derive(Clone, Debug, PartialEq)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

impl RequestId {
    fn json(&self) -> Value {
        match self {
            RequestId::Number(n) => json!(n),
            RequestId::Text(s) => json!(s),
        }
    }
}

fn response(id: Option<&RequestId>, result: Value) -> String {
    swift_json::compact(
        &json!({"jsonrpc": "2.0", "id": id.map_or(Value::Null, RequestId::json), "result": result}),
    )
}

pub fn failure(id: Option<&RequestId>, code: i64, message: &str) -> String {
    swift_json::compact(&json!({
        "jsonrpc": "2.0",
        "id": id.map_or(Value::Null, RequestId::json),
        "error": {"code": code, "message": message},
    }))
}

/// One line in, at most one line out (`MCPDispatcher.handle(line:)`).
pub fn handle_line(provider: &Provider, line: &str, server_version: &str) -> Option<String> {
    if line.len() > MAXIMUM_RECORD_BYTES {
        return Some(failure(None, -32600, "Request exceeds the 1 MiB limit"));
    }
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(line) else {
        return Some(failure(None, -32700, "Parse error"));
    };
    let id = match object.get("id") {
        Some(Value::Number(n)) => match int_value(&Value::Number(n.clone())) {
            Some(i) => Some(RequestId::Number(i)),
            None => return Some(failure(None, -32600, "Invalid numeric request id")),
        },
        Some(Value::String(s)) => Some(RequestId::Text(s.clone())),
        _ => None,
    };
    let method = match (object.get("jsonrpc"), object.get("method")) {
        (Some(Value::String(version)), Some(Value::String(method))) if version == "2.0" => {
            method.clone()
        }
        _ => return Some(failure(id.as_ref(), -32600, "Invalid Request")),
    };
    let id = id?;
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    Some(match method.as_str() {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                PROTOCOL_VERSIONS[2]
            };
            response(
                Some(&id),
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "getnotic", "version": server_version},
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "tools/list" => response(Some(&id), json!({"tools": tools()})),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(failure(
                    Some(&id),
                    -32602,
                    "tools/call requires params.name",
                ));
            };
            let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
            response(Some(&id), provider.call(name, &arguments).json())
        }
        "ping" => response(Some(&id), json!({})),
        other => failure(Some(&id), -32601, &format!("Method not found: {other}")),
    })
}

/// Serves stdin/stdout until EOF. Lines over 1 MiB are rejected without
/// buffering them whole.
pub fn serve(provider: &Provider, server_version: &str) -> anyhow::Result<()> {
    eprintln!(
        "getnotic-cli mcp: serving on stdio (library: {})",
        provider.session.paths.root().display()
    );
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, stdin.lock());
    let mut stdout = std::io::stdout();
    let mut record: Vec<u8> = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !oversized && !record.is_empty() {
                answer(provider, &record, server_version, &mut stdout)?;
            }
            return Ok(());
        }
        let (chunk, complete) = match available.iter().position(|b| *b == b'\n') {
            Some(index) => (&available[..index], true),
            None => (available, false),
        };
        if !oversized {
            record.extend_from_slice(chunk);
            if record.len() > MAXIMUM_RECORD_BYTES {
                record.clear();
                oversized = true;
                writeln!(
                    stdout,
                    "{}",
                    failure(None, -32600, "Request exceeds the 1 MiB limit")
                )?;
                stdout.flush()?;
            }
        }
        let consumed = chunk.len() + usize::from(complete);
        reader.consume(consumed);
        if complete {
            if !oversized {
                answer(provider, &record, server_version, &mut stdout)?;
            }
            record.clear();
            oversized = false;
        }
    }
}

fn answer(
    provider: &Provider,
    record: &[u8],
    server_version: &str,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    let mut line = String::from_utf8_lossy(record).into_owned();
    if line.ends_with('\r') {
        line.pop();
    }
    if line.trim().is_empty() {
        return Ok(());
    }
    if let Some(reply) = handle_line(provider, &line, server_version) {
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertised_tools_never_expose_audio_or_mutation() {
        let names: Vec<String> = tools()
            .iter()
            .filter_map(|tool| tool.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        assert!(names.iter().all(|name| !name.contains("audio")));
        assert!(
            names
                .iter()
                .all(|name| !matches!(name.as_str(), "delete_note" | "update_note" | "write_note"))
        );
    }
}
