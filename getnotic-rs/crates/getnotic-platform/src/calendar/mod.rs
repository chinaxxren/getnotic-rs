//! Calendar providers (`CalendarEventProviding`): private iCalendar/CalDAV
//! links on both systems, and Evolution Data Server on Linux. Each returns
//! recordable meetings ([`getnotic_core::calendar::CalendarEvent`]) in a time
//! window; the policy that uses them lives in `getnotic_core::calendar`.

#[cfg(target_os = "linux")]
mod eds;
pub mod feed;
pub mod ics;

use getnotic_core::calendar::CalendarEvent;

pub use feed::{normalize as normalize_link, redacted as redacted_link};
pub use ics::ParseOptions;

/// Where events come from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CalendarSources {
    /// Private links (secrets from the credential store).
    pub links: Vec<String>,
    /// Linux: read Evolution Data Server too.
    pub evolution: bool,
    /// macOS: read EventKit in addition to private links.
    pub eventkit: bool,
}

impl CalendarSources {
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && !self.evolution_available() && !self.eventkit
    }

    fn evolution_available(&self) -> bool {
        self.evolution && cfg!(target_os = "linux")
    }
}

/// The outcome of one refresh.
#[derive(Clone, Debug, Default)]
pub struct FetchReport {
    /// Recordable meetings from every source that answered, by start.
    pub events: Vec<CalendarEvent>,
    /// Sources that were read.
    pub sources_read: usize,
    /// One line per source that failed; links appear only redacted.
    pub problems: Vec<String>,
}

/// Reads every source. Blocking: network requests for links, D-Bus for EDS.
pub fn fetch(sources: &CalendarSources, options: &ParseOptions) -> FetchReport {
    let mut report = FetchReport::default();
    for link in &sources.links {
        match feed::fetch(link, options) {
            Ok(events) => {
                report.sources_read += 1;
                report.events.extend(events);
            }
            Err(err) => {
                let problem = format!("{}: {err:#}", feed::redacted(link));
                log::warn!("calendar: {problem}");
                report.problems.push(problem);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if sources.eventkit {
        if crate::macos_bridge::calendar_access() == 0 {
            crate::macos_bridge::request_calendar_access();
        }
        if let Some(json) = crate::macos_bridge::calendar_events_json() {
            if let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(&json) {
                for value in values {
                    let start = value["start"].as_f64().unwrap_or_default() as i64;
                    let end = value["end"].as_f64().unwrap_or_default() as i64;
                    if let (Some(start), Some(end)) = (
                        chrono::DateTime::from_timestamp(start, 0),
                        chrono::DateTime::from_timestamp(end, 0),
                    ) {
                        let participant_names = value["attendees"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|attendee| attendee["name"].as_str())
                            .filter(|name| !name.is_empty())
                            .map(str::to_string)
                            .collect::<Vec<_>>();
                        let participant_identities = value["attendees"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|attendee| attendee["url"].as_str())
                            .filter(|url| url.contains('@'))
                            .map(|url| getnotic_core::model::CalendarParticipantIdentity {
                                id: url.to_string(),
                                name: None,
                                email_address: Some(url.trim_start_matches("mailto:").to_string()),
                            })
                            .collect::<Vec<_>>();
                        report.events.push(CalendarEvent {
                            provider: "eventkit".into(),
                            external_id: value["id"]
                                .as_str()
                                .filter(|id| !id.is_empty())
                                .unwrap_or("eventkit#unknown")
                                .into(),
                            title: value["title"].as_str().unwrap_or_default().into(),
                            start,
                            end,
                            meeting_url: value["url"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                            source_calendar_title: value["calendar"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                            participant_names,
                            participant_identities,
                            agenda: value["notes"].as_str().map(str::to_string),
                        });
                    }
                }
                report.sources_read += 1;
            }
        }
    }
    #[cfg(target_os = "linux")]
    if sources.evolution {
        match eds::fetch(options) {
            Ok(Some(events)) => {
                report.sources_read += 1;
                report.events.extend(events);
            }
            Ok(None) => log::debug!("calendar: Evolution Data Server is not installed"),
            Err(err) => {
                let problem = format!("Evolution Data Server: {err:#}");
                log::warn!("calendar: {problem}");
                report.problems.push(problem);
            }
        }
    }
    report
        .events
        .sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    // The same invitation can sit in two calendars; keep one.
    let mut seen = std::collections::HashSet::new();
    report
        .events
        .retain(|event| seen.insert(event.external_id.clone()));
    report
}
