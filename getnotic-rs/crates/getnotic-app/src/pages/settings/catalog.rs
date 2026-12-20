//! Searchable settings (`SettingDescriptor.swift`): title, category, extra
//! words to match, and the current value shown in results.

use getnotic_core::Settings;
use getnotic_core::settings::AppTheme;

use crate::state::SettingsCategory::{self, General, Models, Privacy, Resources, Storage};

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

pub const ENTRIES: &[Entry] = &[
    Entry {
        id: "settings.serverEnvironment",
        title: "Server environment",
        category: General,
        aliases: "server environment test local production base_url",
        value: |s| getnotic_i18n::tr(s.server_environment.label()).into(),
    },
    Entry {
        id: "settings.appLanguage",
        title: "Interface language",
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
        title: "Keep GetNotic running in the background",
        category: General,
        aliases: "tray background close window menu bar",
        value: |s| on_off(s.run_in_tray),
    },
    Entry {
        id: "settings.officialAutoSummary",
        title: "Automatically summarize official audio notes",
        category: General,
        aliases: "automatic summary cloud GetNotic account meeting",
        value: |_| getnotic_i18n::tr("GetNotic account setting").into(),
    },
    Entry {
        id: "settings.appTheme",
        title: "Theme",
        category: General,
        aliases: "appearance dark light mode",
        value: |s| theme_label(s.app_theme).into(),
    },
    Entry {
        id: "settings.windowSize",
        title: "Main window size",
        category: General,
        aliases: "appearance window width height dimensions",
        value: |s| super::general::window_size_label(s.window_size),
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
        id: "settings.transcriptionSource",
        title: "Live transcription model",
        category: Models,
        aliases: "transcribe transcription local remote Deepgram provider speech",
        value: |s| match &s.transcription_config.default {
            getnotic_core::settings::TranscriptionProviderConfig::Local { .. } => "Local".into(),
            getnotic_core::settings::TranscriptionProviderConfig::Remote { base_url, .. } => {
                base_url.clone()
            }
        },
    },
    Entry {
        id: "settings.transcriptionModel",
        title: "Transcription model",
        category: Models,
        aliases: "transcribe transcription model whisper Deepgram speech",
        value: |s| match &s.transcription_config.default {
            getnotic_core::settings::TranscriptionProviderConfig::Local { model, .. }
            | getnotic_core::settings::TranscriptionProviderConfig::Remote { model, .. } => {
                model.clone()
            }
        },
    },
    Entry {
        id: "settings.autoSummarize",
        title: "Automatically summarize local audio notes",
        category: General,
        aliases: "summary notes processing",
        value: |s| on_off(s.auto_summarize),
    },
    Entry {
        id: "settings.noteTemplate",
        title: "Default template for local summaries",
        category: General,
        aliases: "summary lecture study podcast",
        value: |s| getnotic_i18n::tr(s.note_template.label()).into(),
    },
    Entry {
        id: "settings.summaryLanguage",
        title: "Summary language",
        category: General,
        aliases: "summary translate language",
        value: |s| super::audio_notes::summary_language_label(&s.summary_language),
    },
    Entry {
        id: "settings.models",
        title: "Model configuration",
        category: Models,
        aliases: "transcribe think model llm whisper qwen download",
        value: details,
    },
    Entry {
        id: "settings.globalAskMode",
        title: "Global Ask source",
        category: General,
        aliases: "SQLite Wiki graph knowledge notes search question answer",
        value: |s| match s.global_ask_mode {
            getnotic_core::settings::GlobalAskMode::Sqlite => "SQLite".into(),
            getnotic_core::settings::GlobalAskMode::Wiki => "Wiki".into(),
        },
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
        id: "settings.modelStorage",
        title: "Local resources",
        category: Resources,
        aliases: "download update remove delete models runtime speech transcription summary translation ocr ffmpeg yt-dlp deno tools",
        value: details,
    },
    Entry {
        id: "settings.libraryStorageUsage",
        title: "Library storage usage",
        category: Storage,
        aliases: "disk space clear update cache",
        value: details,
    },
    Entry {
        id: "settings.libraryLocation",
        title: "Library location",
        category: Privacy,
        aliases: "storage folder data path",
        value: details,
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
        Models => "Model configuration",
        Resources => "Local resources",
        Storage => "Storage",
        Privacy => "Privacy & Data",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_environment_is_searchable_in_both_languages() {
        for (query, locale) in [("server environment", "en"), ("环境", "zh-Hans")] {
            assert!(
                search_in(query, locale)
                    .iter()
                    .any(|entry| entry.id == "settings.serverEnvironment")
            );
        }
    }

    #[test]
    fn local_resource_search_opens_resource_management() {
        for (query, locale) in [("local resources", "en"), ("本地资源", "zh-Hans")] {
            assert!(search_in(query, locale).iter().any(|entry| {
                entry.id == "settings.modelStorage" && entry.category == Resources
            }));
        }
        assert_eq!(
            getnotic_i18n::translate("zh-Hans", category_key(Storage)),
            "存储"
        );
    }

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
        for (query, locale) in [("language", "en"), ("界面语言", "zh-Hans")] {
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
    fn global_ask_source_is_searchable_and_defaults_to_wiki() {
        let entry = ENTRIES
            .iter()
            .find(|entry| entry.id == "settings.globalAskMode")
            .unwrap();
        assert_eq!(entry.category, General);
        assert_eq!((entry.value)(&Settings::default()), "Wiki");
        assert!(
            search_in("sqlite graph", "en")
                .iter()
                .any(|entry| entry.id == "settings.globalAskMode")
        );
        assert!(
            search_in("全局问答", "zh-Hans")
                .iter()
                .any(|entry| entry.id == "settings.globalAskMode")
        );
    }
}
