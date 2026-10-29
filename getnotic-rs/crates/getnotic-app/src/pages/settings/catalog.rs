//! Searchable settings (`SettingDescriptor.swift`): title, category, extra
//! words to match, and the current value shown in results.

use getnotic_core::Settings;
use getnotic_core::settings::{AppTheme, TextSize};

use crate::state::SettingsCategory;

pub struct Entry {
    pub id: &'static str,
    pub title: &'static str,
    pub category: SettingsCategory,
    pub aliases: &'static str,
    pub value: fn(&Settings) -> String,
}

fn on_off(value: bool) -> String {
    if value {
        getnotic_i18n::tr("On").into()
    } else {
        getnotic_i18n::tr("Off").into()
    }
}

fn text(value: &str) -> String {
    if value.trim().is_empty() {
        getnotic_i18n::tr("Not set").into()
    } else {
        value.chars().take(70).collect()
    }
}

fn details(_: &Settings) -> String {
    getnotic_i18n::tr("Open details").into()
}

pub fn theme_label(theme: AppTheme) -> &'static str {
    match theme {
        AppTheme::System => getnotic_i18n::tr("Match System"),
        AppTheme::Light => getnotic_i18n::tr("Light"),
        AppTheme::Dark => getnotic_i18n::tr("Dark"),
    }
}

pub fn text_size_label(size: TextSize) -> &'static str {
    match size {
        TextSize::Small => getnotic_i18n::tr("Small"),
        TextSize::Standard => getnotic_i18n::tr("Default"),
        TextSize::Large => getnotic_i18n::tr("Large"),
        TextSize::Larger => getnotic_i18n::tr("Larger"),
        TextSize::Largest => getnotic_i18n::tr("Largest"),
    }
}

use SettingsCategory::*;

pub const ENTRIES: &[Entry] = &[
    Entry {
        id: "settings.appLanguage",
        title: "App language",
        category: General,
        aliases: "language locale translation interface follow system",
        value: |s| getnotic_i18n::picker_label(&s.app_language).into(),
    },
    Entry {
        id: "settings.launchAtLogin",
        title: "Launch GetNotic at login",
        category: General,
        aliases: "startup start automatically boot autostart",
        value: |s| on_off(s.launch_at_login),
    },
    Entry {
        id: "settings.runInTray",
        title: "Keep GetNotic running in the system tray",
        category: General,
        aliases: "tray background close window menu bar",
        value: |s| on_off(s.run_in_tray),
    },
    Entry {
        id: "settings.appTheme",
        title: "Theme",
        category: General,
        aliases: "appearance dark light mode",
        value: |s| theme_label(s.app_theme).into(),
    },
    Entry {
        id: "settings.textSize",
        title: "Text size",
        category: General,
        aliases: "font scale bigger smaller zoom",
        value: |s| text_size_label(s.text_size).into(),
    },
    Entry {
        id: "settings.quickRecallEnabled",
        title: "Enable the system-wide Ask shortcut",
        category: General,
        aliases: "quick recall hotkey global search",
        value: |s| on_off(s.quick_recall_enabled),
    },
    Entry {
        id: "settings.quickRecallShortcut",
        title: "Ask shortcut",
        category: General,
        aliases: "quick recall hotkey keyboard",
        value: |s| s.quick_recall_shortcut.clone(),
    },
    Entry {
        id: "settings.checkForUpdates",
        title: "Check for updates automatically",
        category: General,
        aliases: "update updates upgrade automatic daily release github",
        value: |s| on_off(s.check_for_updates),
    },
    Entry {
        id: "settings.currentVersion",
        title: "Current version",
        category: General,
        aliases: "version about release update updates upgrade check install relaunch",
        value: |_| env!("CARGO_PKG_VERSION").into(),
    },
    Entry {
        id: "settings.screenContextCaptureMode",
        title: "Screen context capture",
        category: Privacy,
        aliases: "ocr screen context activity capture privacy",
        value: details,
    },
    Entry {
        id: "settings.screenTextRecognition",
        title: "Screen text recognition",
        category: Privacy,
        aliases: "ocr text recognition screen privacy",
        value: details,
    },
    Entry {
        id: "settings.keepOCRTextForever",
        title: "Keep screen text forever",
        category: Privacy,
        aliases: "ocr text retention screen privacy",
        value: |s| on_off(s.keep_ocr_text_forever),
    },
    Entry {
        id: "settings.autoRecordMode",
        title: "When a meeting is detected",
        category: Meetings,
        aliases: "auto record detect notification consent",
        value: |s| getnotic_i18n::tr(s.auto_record_mode.label()).into(),
    },
    Entry {
        id: "settings.stopDebounceSeconds",
        title: "Wait before stopping",
        category: Meetings,
        aliases: "debounce stop delay",
        value: |s| {
            getnotic_i18n::format(
                "{0} s after audio stops",
                &[("0", format!("{}", s.stop_debounce_seconds.round()))],
            )
        },
    },
    Entry {
        id: "settings.recordSystemAudio",
        title: "Record system audio",
        category: Meetings,
        aliases: "speakers other side loopback",
        value: |s| on_off(s.record_system_audio),
    },
    Entry {
        id: "settings.microphoneDevice",
        title: "Microphone",
        category: Meetings,
        aliases: "input device mic",
        value: |s| {
            if s.microphone_device.is_empty() {
                getnotic_i18n::tr("System default").into()
            } else {
                s.microphone_device.clone()
            }
        },
    },
    Entry {
        id: "settings.calendarDetectionEnabled",
        title: "Use calendar to improve detection",
        category: Meetings,
        aliases: "calendar ical caldav google outlook evolution gnome schedule",
        value: |s| on_off(s.calendar_detection_enabled),
    },
    Entry {
        id: "settings.calendarLinks",
        title: "Calendar links",
        category: Meetings,
        aliases: "calendar ical caldav webcal feed google outlook link",
        value: details,
    },
    Entry {
        id: "settings.calendarMyEmailAddresses",
        title: "My email addresses",
        category: Meetings,
        aliases: "calendar email address attendee declined",
        value: |s| text(&s.calendar_my_email_addresses),
    },
    Entry {
        id: "settings.useCalendarTitles",
        title: "Use calendar titles for recordings",
        category: Meetings,
        aliases: "calendar title name recording",
        value: |s| on_off(s.use_calendar_titles),
    },
    Entry {
        id: "settings.requireCalendarForBrowser",
        title: "Require a calendar match for browser auto-recording",
        category: Meetings,
        aliases: "calendar browser google meet strict",
        value: |s| on_off(s.require_calendar_for_browser),
    },
    Entry {
        id: "settings.useCalendarAgenda",
        title: "Use invitation agendas",
        category: Meetings,
        aliases: "calendar agenda invitation notes",
        value: |s| on_off(s.use_calendar_agenda),
    },
    Entry {
        id: "settings.autoTranscribe",
        title: "Transcribe automatically after each meeting",
        category: Meetings,
        aliases: "transcription processing",
        value: |s| on_off(s.auto_transcribe),
    },
    Entry {
        id: "settings.autoSummarize",
        title: "Summarize automatically after transcription",
        category: Meetings,
        aliases: "summary notes processing",
        value: |s| on_off(s.auto_summarize),
    },
    Entry {
        id: "settings.noteTemplate",
        title: "Notes template",
        category: Meetings,
        aliases: "summary lecture study podcast",
        value: |s| getnotic_i18n::tr(s.note_template.label()).into(),
    },
    Entry {
        id: "settings.summaryLanguage",
        title: "Notes language",
        category: Meetings,
        aliases: "summary translate language",
        value: |s| super::meetings::summary_language_label(&s.summary_language),
    },
    Entry {
        id: "settings.meetingNotesUseCalendarContext",
        title: "Give notes the calendar title and invited names",
        category: Meetings,
        aliases: "calendar notes context attendees",
        value: |s| on_off(s.meeting_notes_use_calendar_context),
    },
    Entry {
        id: "settings.multiSpeakerDiarization",
        title: "Separate voices by speaker",
        category: Meetings,
        aliases: "diarization speakers",
        value: |s| on_off(s.multi_speaker_diarization),
    },
    Entry {
        id: "settings.microphoneIsUser",
        title: "My microphone is me",
        category: Meetings,
        aliases: "speaker you owner",
        value: |s| on_off(s.microphone_is_user),
    },
    Entry {
        id: "settings.models",
        title: "Models",
        category: Models,
        aliases: "transcribe think model llm whisper qwen download",
        value: details,
    },
    Entry {
        id: "settings.llamaBackend",
        title: "llama.cpp",
        category: Models,
        aliases: "nvidia gpu acceleration vulkan cpu llama runtime",
        value: |s| s.llama_backend.clone(),
    },
    Entry {
        id: "settings.summarizerBackend",
        title: "Connections",
        category: Models,
        aliases: "ollama openai server remote api key url chatgpt claude plan subscription anthropic openrouter",
        value: |s| getnotic_i18n::tr(s.summarizer_backend.label()).into(),
    },
    Entry {
        id: "settings.semanticSearchEnabled",
        title: "Search by meaning",
        category: Models,
        aliases: "semantic embeddings",
        value: |s| on_off(s.semantic_search_enabled),
    },
    Entry {
        id: "settings.modelStorage",
        title: "Model Storage",
        category: Models,
        aliases: "disk space remove delete unused downloaded models folder",
        value: details,
    },
    Entry {
        id: "settings.libraryLocation",
        title: "Library location",
        category: Privacy,
        aliases: "storage folder data path",
        value: details,
    },
    Entry {
        id: "settings.retentionDays",
        title: "Keep screen context",
        category: Privacy,
        aliases: "retention delete days cleanup window titles history activity screenshots",
        value: |s| getnotic_i18n::format("{0} days", &[("0", format!("{}", s.retention_days))]),
    },
    Entry {
        id: "settings.agentAccess",
        title: "Allow external agents to read your meeting library",
        category: Privacy,
        aliases: "mcp claude cursor cli agents",
        value: details,
    },
    Entry {
        id: "settings.excludedApps",
        title: "Never capture these apps",
        category: Privacy,
        aliases: "exclusions private password activity",
        value: |s| {
            getnotic_i18n::format(
                "{0} selected",
                &[("0", format!("{}", s.excluded_app_list().len()))],
            )
        },
    },
    Entry {
        id: "settings.excludedScreenDomains",
        title: "Never capture these sites",
        category: Privacy,
        aliases: "exclusions domains websites private",
        value: |s| {
            getnotic_i18n::format(
                "{0} selected",
                &[("0", format!("{}", s.excluded_domain_list().len()))],
            )
        },
    },
];

/// Entries whose title, aliases or category contain every query word.
pub fn search(query: &str) -> Vec<&'static Entry> {
    search_in(query, getnotic_i18n::current().code)
}

fn search_in(query: &str, locale: &str) -> Vec<&'static Entry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    ENTRIES
        .iter()
        .filter(|entry| {
            let haystack = format!(
                "{} {} {} {} {}",
                entry.title,
                entry.aliases,
                getnotic_i18n::translate(locale, category_key(entry.category)),
                getnotic_i18n::translate(locale, entry.title),
                if entry.id == "settings.appLanguage" {
                    getnotic_i18n::LANGUAGES
                        .iter()
                        .map(|l| format!("{} {}", l.name, l.english_name))
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    String::new()
                }
            )
            .to_lowercase();
            words.iter().all(|word| haystack.contains(word.as_str()))
        })
        .collect()
}

pub fn category_title(category: SettingsCategory) -> &'static str {
    getnotic_i18n::tr(category_key(category))
}

fn category_key(category: SettingsCategory) -> &'static str {
    match category {
        General => "General",
        Meetings => "Meetings",
        Models => "Models",
        Privacy => "Privacy & Data",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_names_and_localized_titles_are_searchable() {
        for language in getnotic_i18n::LANGUAGES {
            assert!(
                search_in(language.name, "en")
                    .iter()
                    .any(|e| e.id == "settings.appLanguage"),
                "{}",
                language.name
            );
        }
        for (query, locale) in [("Sprache", "de"), ("界面语言", "zh-Hans")] {
            assert!(
                search_in(query, locale)
                    .iter()
                    .any(|e| e.id == "settings.appLanguage")
            );
        }
    }

    #[test]
    fn search_matches_every_word() {
        let hits: Vec<&str> = search("dark").iter().map(|e| e.id).collect();
        assert_eq!(hits, ["settings.appTheme"]);
        assert!(
            search("shortcut ask")
                .iter()
                .any(|e| e.id == "settings.quickRecallShortcut")
        );
        assert!(search("   ").is_empty());
        let ids: std::collections::HashSet<_> = ENTRIES.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), ENTRIES.len(), "ids are unique");
    }

    #[test]
    fn features_missing_on_this_platform_are_not_offered() {
        for word in ["obsidian", "chime", "sessions"] {
            assert!(search(word).is_empty(), "{word}");
        }
        // Updates check, download and install here too.
        let updates: Vec<&str> = search("updates").iter().map(|e| e.id).collect();
        assert_eq!(
            updates,
            ["settings.checkForUpdates", "settings.currentVersion"]
        );
    }

    #[test]
    fn screen_context_settings_are_searchable() {
        let ocr: Vec<&str> = search("ocr").iter().map(|e| e.id).collect();
        assert!(ocr.contains(&"settings.screenContextCaptureMode"));
        assert!(ocr.contains(&"settings.screenTextRecognition"));
        assert!(ocr.contains(&"settings.keepOCRTextForever"));
        assert!(!search("screenshot").is_empty());
    }
}
