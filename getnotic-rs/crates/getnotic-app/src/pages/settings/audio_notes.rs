use getnotic_core::{Settings, settings::NoteTemplate};
use gpui_kit::{Context, SharedString};

use super::{Section, SettingsPage};
use crate::i18n;
use crate::ui::settings_row;

pub(super) fn summary_language_label(value: &str) -> String {
    match value {
        "" | "match" => getnotic_i18n::tr("Match transcript (auto)").into(),
        "custom:" => getnotic_i18n::tr("Custom").into(),
        _ if value.starts_with("custom:") => value["custom:".len()..].into(),
        _ if i18n::CONTENT_LANGUAGES
            .iter()
            .any(|(code, _)| *code == value) =>
        {
            i18n::content_language_label(value).into()
        }
        _ => value.into(),
    }
}

fn template_description(template: NoteTemplate) -> &'static str {
    getnotic_i18n::tr(match template {
        NoteTemplate::Meeting => "TL;DR · Key points · Decisions · Action items · Open questions",
        NoteTemplate::Lecture => {
            "TL;DR · Concepts · Definitions · Examples · Questions to review · Action items"
        }
        NoteTemplate::StudyGuide => {
            "TL;DR · Key concepts · Flashcards · Practice questions · Action items"
        }
        NoteTemplate::Podcast => "TL;DR · Topics · Quotes · Insights · Action items",
        NoteTemplate::Freeform => "Topical bullets · Action items",
    })
}

impl SettingsPage {
    pub(super) fn local_summary_rows(
        &self,
        section: Section,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> Section {
        let mut languages = vec![("match", getnotic_i18n::tr("Match transcript (auto)").into())];
        languages.extend(
            i18n::CONTENT_LANGUAGES
                .iter()
                .map(|(code, name)| (*code, SharedString::from(getnotic_i18n::tr(name)))),
        );
        // Preserve a custom or legacy language while letting users change it here.
        let current = settings.summary_language.as_str();
        let current = if current.is_empty() { "match" } else { current };
        let mut languages: Vec<(String, SharedString)> = languages
            .into_iter()
            .map(|(code, label)| (code.into(), label))
            .collect();
        if !languages.iter().any(|(code, _)| code == current) {
            languages.push((current.into(), summary_language_label(current).into()));
        }
        let choices = languages
            .iter()
            .map(|(code, label)| (label.clone(), code == current))
            .collect();
        let data = self.data.clone();
        section
            .row(
                "settings.autoSummarize",
                self.toggle(
                    "settings.autoSummarize",
                    getnotic_i18n::tr("Automatically summarize local audio notes"),
                    None,
                    settings.auto_summarize,
                    |s, v| s.auto_summarize = v,
                    cx,
                ),
            )
            .row(
                "settings.noteTemplate",
                self.choice(
                    "settings.noteTemplate",
                    getnotic_i18n::tr("Default template for local summaries"),
                    Some(template_description(settings.note_template).into()),
                    NoteTemplate::ALL
                        .iter()
                        .map(|t| (*t, SharedString::from(getnotic_i18n::tr(t.label()))))
                        .collect(),
                    settings.note_template,
                    |s, v| s.note_template = v,
                    cx,
                ),
            )
            .row(
                "settings.summaryLanguage",
                settings_row::row(
                    "settings.summaryLanguage",
                    getnotic_i18n::tr("Summary language"),
                    None,
                    settings_row::picker(
                        "settings-summary-language",
                        summary_language_label(current),
                        choices,
                        move |index, _, cx| {
                            if let Some((code, _)) = languages.get(index) {
                                data.update(cx, |data, cx| {
                                    data.update_settings(|s| s.summary_language = code.clone(), cx)
                                });
                            }
                        },
                    ),
                    self.is_focused("settings.summaryLanguage"),
                    cx,
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_labels() {
        assert_eq!(
            summary_language_label("match"),
            getnotic_i18n::tr("Match transcript (auto)")
        );
        assert_eq!(
            summary_language_label("pt"),
            getnotic_i18n::tr("Portuguese")
        );
        assert_eq!(summary_language_label("custom:Klingon"), "Klingon");
    }
}
