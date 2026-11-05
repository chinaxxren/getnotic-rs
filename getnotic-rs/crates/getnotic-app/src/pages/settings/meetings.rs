//! Meetings: detection, processing, summaries and speakers. Per-meeting note
//! export is not implemented on Linux and Windows, so its rows are not shown.

use getnotic_core::settings::{AutoRecordMode, NoteTemplate};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::{Context, SharedString};

use super::{Section, SettingsPage};
use crate::state::SettingsCategory;
use crate::ui::settings_row;

/// Soniox-supported summary language codes and display names.
pub const SUMMARY_LANGUAGES: [(&str, &str); 60] = [
    ("en", "English"),
    ("es", "Spanish"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("fr", "French"),
    ("de", "German"),
    ("ar", "Arabic"),
    ("ms", "Malay"),
    ("id", "Indonesian"),
    ("vi", "Vietnamese"),
    ("ru", "Russian"),
    ("hi", "Hindi"),
    ("af", "Afrikaans"),
    ("sq", "Albanian"),
    ("az", "Azerbaijani"),
    ("eu", "Basque"),
    ("be", "Belarusian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("gl", "Galician"),
    ("el", "Greek"),
    ("gu", "Gujarati"),
    ("he", "Hebrew"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("kn", "Kannada"),
    ("kk", "Kazakh"),
    ("lv", "Latvian"),
    ("lt", "Lithuanian"),
    ("mk", "Macedonian"),
    ("ml", "Malayalam"),
    ("mr", "Marathi"),
    ("no", "Norwegian"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("pa", "Punjabi"),
    ("ro", "Romanian"),
    ("sr", "Serbian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sw", "Swahili"),
    ("sv", "Swedish"),
    ("tl", "Tagalog"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("cy", "Welsh"),
];

pub fn summary_language_label(value: &str) -> String {
    if value == "match" || value.is_empty() {
        return getnotic_i18n::tr("Match transcript (auto)").into();
    }
    if let Some(name) = value.strip_prefix("custom:") {
        return if name.is_empty() {
            getnotic_i18n::tr("Custom").into()
        } else {
            name.to_string()
        };
    }
    SUMMARY_LANGUAGES
        .iter()
        .find(|(code, _)| *code == value)
        .map(|(_, name)| getnotic_i18n::tr(name).to_string())
        .unwrap_or_else(|| value.to_string())
}

fn template_description(template: NoteTemplate) -> &'static str {
    match template {
        NoteTemplate::Meeting => {
            getnotic_i18n::tr("TL;DR · Key points · Decisions · Action items · Open questions")
        }
        NoteTemplate::Lecture => getnotic_i18n::tr(
            "TL;DR · Concepts · Definitions · Examples · Questions to review · Action items",
        ),
        NoteTemplate::StudyGuide => getnotic_i18n::tr(
            "TL;DR · Key concepts · Flashcards · Practice questions · Action items",
        ),
        NoteTemplate::Podcast => {
            getnotic_i18n::tr("TL;DR · Topics · Quotes · Insights · Action items")
        }
        NoteTemplate::Freeform => getnotic_i18n::tr("Topical bullets · Action items"),
    }
}

/// Apps whose calls GetNotic notices on Linux and Windows.
const DETECTED_APPS: &str = "Zoom, Microsoft Teams, Slack, Webex, and Google Meet in a browser";

impl SettingsPage {
    pub(super) fn meetings_sections(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let data_entity = self.data.clone();
        let (settings, microphones) = {
            let data = self.data.read(cx);
            (data.settings.clone(), data.audio_inputs.clone())
        };

        let debounce = settings.stop_debounce_seconds.round().clamp(5., 120.);
        let debounce_data = data_entity.clone();
        let mut microphone_options: Vec<(SharedString, SharedString)> =
            vec![("".into(), getnotic_i18n::tr("System default").into())];
        microphone_options.extend(microphones.iter().map(|name| (name.clone(), name.clone())));
        if !settings.microphone_device.is_empty()
            && !microphones
                .iter()
                .any(|m| m.as_ref() == settings.microphone_device)
        {
            let name: SharedString = settings.microphone_device.clone().into();
            microphone_options.push((name.clone(), name));
        }
        let microphone_current = microphone_options
            .iter()
            .find(|(value, _)| value.as_ref() == settings.microphone_device)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| getnotic_i18n::tr("System default").into());
        let microphone_items: Vec<(SharedString, bool)> = microphone_options
            .iter()
            .map(|(value, label)| (label.clone(), value.as_ref() == settings.microphone_device))
            .collect();
        let microphone_values: Vec<String> = microphone_options
            .iter()
            .map(|(value, _)| value.to_string())
            .collect();
        let microphone_data = data_entity.clone();

        let meetings = Section::new(getnotic_i18n::tr("Meetings"))
            .row(
                "settings.autoRecordMode",
                self.choice(
                    "settings.autoRecordMode",
                    getnotic_i18n::tr("When a meeting is detected"),
                    Some(getnotic_i18n::tr("Only record when everyone has been informed and any consent the meeting or location requires is in place.").into()),
                    AutoRecordMode::ALL.iter().map(|m| (*m, SharedString::from(getnotic_i18n::tr(m.label())))).collect(),
                    settings.auto_record_mode,
                    |s, v| s.auto_record_mode = v,
                    cx,
                ),
            )
            .row(
                "settings.detectedApps",
                settings_row::row(
                    "settings.detectedApps",
                    getnotic_i18n::tr("Detected apps"),
                    Some(getnotic_i18n::tr(DETECTED_APPS).into()),
                    gpui_kit::div(),
                    false,
                    cx,
                ),
            )
            .row(
                "settings.stopDebounceSeconds",
                settings_row::row(
                    "settings.stopDebounceSeconds",
                    getnotic_i18n::tr("Wait before stopping"),
                    None,
                    settings_row::stepper(
                        "settings-stop-debounce",
                        getnotic_i18n::format("{debounce} s after audio stops", &[("debounce", format!("{}", debounce))]),
                        debounce > 5.,
                        debounce < 120.,
                        move |step, _, cx| {
                            let next = (debounce + f64::from(step) * 5.).clamp(5., 120.);
                            debounce_data.update(cx, |data, cx| data.update_settings(|s| s.stop_debounce_seconds = next, cx));
                        },
                        cx,
                    ),
                    self.is_focused("settings.stopDebounceSeconds"),
                    cx,
                ),
            )
            .row(
                "settings.recordSystemAudio",
                self.toggle(
                    "settings.recordSystemAudio",
                    getnotic_i18n::tr("Record system audio"),
                    Some(getnotic_i18n::tr("Records the other side of calls from your speakers or headset. Without it, only your microphone is recorded.")),
                    settings.record_system_audio,
                    |s, v| s.record_system_audio = v,
                    cx,
                ),
            )
            .row(
                "settings.microphoneDevice",
                settings_row::row(
                    "settings.microphoneDevice",
                    getnotic_i18n::tr("Microphone"),
                    None,
                    settings_row::picker("settings-microphone", microphone_current, microphone_items, move |index, _, cx| {
                        if let Some(value) = microphone_values.get(index).cloned() {
                            microphone_data.update(cx, |data, cx| data.update_settings(|s| s.microphone_device = value, cx));
                        }
                    }),
                    self.is_focused("settings.microphoneDevice"),
                    cx,
                ),
            )
            .row(
                "settings.keepRecordedAudio",
                self.toggle(
                    "settings.keepRecordedAudio",
                    getnotic_i18n::tr("Keep recorded audio"),
                    Some(getnotic_i18n::tr("When off, temporary recording files are removed after transcription.")),
                    settings.keep_recorded_audio,
                    |s, v| s.keep_recorded_audio = v,
                    cx,
                ),
            );

        let models_data = data_entity.clone();
        let processing = Section::new(getnotic_i18n::tr("Processing"))
            .row(
                "settings.autoTranscribe",
                self.toggle(
                    "settings.autoTranscribe",
                    getnotic_i18n::tr("Transcribe automatically after each meeting"),
                    None,
                    settings.auto_transcribe,
                    |s, v| s.auto_transcribe = v,
                    cx,
                ),
            )
            .row(
                "settings.autoSummarize",
                self.toggle(
                    "settings.autoSummarize",
                    getnotic_i18n::tr("Summarize automatically after transcription"),
                    None,
                    settings.auto_summarize,
                    |s, v| s.auto_summarize = v,
                    cx,
                ),
            )
            .row(
                "settings.processingModels",
                settings_row::row(
                    "settings.processingModels",
                    getnotic_i18n::tr("Transcribe and Think models"),
                    None,
                    Button::new("settings-manage-models")
                        .outline()
                        .small()
                        .label(getnotic_i18n::tr("Manage in Models…"))
                        .on_click(move |_, _, cx| {
                            models_data.update(cx, |data, cx| {
                                data.open_settings(SettingsCategory::Models, cx)
                            });
                        }),
                    false,
                    cx,
                ),
            );

        let mut languages: Vec<(&'static str, SharedString)> =
            vec![("match", getnotic_i18n::tr("Match transcript (auto)").into())];
        languages.extend(
            SUMMARY_LANGUAGES
                .iter()
                .map(|(code, name)| (*code, SharedString::from(getnotic_i18n::tr(name)))),
        );
        let current_language = languages
            .iter()
            .find(|(code, _)| *code == settings.summary_language)
            .map(|(code, _)| *code)
            .unwrap_or("match");
        let summarization = Section::new(getnotic_i18n::tr("Summarization"))
            .row(
                "settings.noteTemplate",
                self.choice(
                    "settings.noteTemplate",
                    getnotic_i18n::tr("Notes template"),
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
                self.choice(
                    "settings.summaryLanguage",
                    getnotic_i18n::tr("Notes language"),
                    None,
                    languages,
                    current_language,
                    |s, v| s.summary_language = v.to_string(),
                    cx,
                ),
            )
            .row(
                "settings.meetingNotesUseCalendarContext",
                self.toggle(
                    "settings.meetingNotesUseCalendarContext",
                    getnotic_i18n::tr("Give notes the calendar title and invited names"),
                    Some(getnotic_i18n::tr("Helps spell names and relate the discussion to the meeting. Names only; email addresses are never included. The transcript stays the only evidence for decisions and actions.")),
                    settings.meeting_notes_use_calendar_context,
                    |s, v| s.meeting_notes_use_calendar_context = v,
                    cx,
                ),
            );

        let speakers = Section::new(getnotic_i18n::tr("Speaker names"))
            .row(
                "settings.multiSpeakerDiarization",
                self.toggle(
                    "settings.multiSpeakerDiarization",
                    getnotic_i18n::tr("Separate voices by speaker"),
                    None,
                    settings.multi_speaker_diarization,
                    |s, v| s.multi_speaker_diarization = v,
                    cx,
                ),
            )
            .row(
                "settings.microphoneIsUser",
                self.toggle(
                    "settings.microphoneIsUser",
                    getnotic_i18n::tr("My microphone is me"),
                    Some(getnotic_i18n::tr("Treats speech from this PC's microphone as yours, so your commitments lead each meeting's action items. Turn off when several people share this microphone, such as in a meeting room. Summarize a meeting again to update its action items.")),
                    settings.microphone_is_user,
                    |s, v| s.microphone_is_user = v,
                    cx,
                ),
            );

        let calendar = self.calendar_section(cx);
        vec![meetings, calendar, processing, summarization, speakers]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_labels() {
        assert_eq!(summary_language_label("match"), "Match transcript (auto)");
        assert_eq!(summary_language_label("pt-PT"), "Portuguese (Portugal)");
        assert_eq!(summary_language_label("custom:Klingon"), "Klingon");
    }
}
