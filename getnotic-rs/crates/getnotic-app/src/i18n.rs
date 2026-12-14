//! GPUI integration. A locale change redraws existing views and updates input
//! hints in place, retaining focus, drafts, selection and undo history.

use getnotic_i18n::tr;
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::{App, Context, Div, Global, SharedString, Styled as _, TextAlign, Window};

/// The single language list used by live translation and summary generation.
/// The second field is the English localization key; `tr` resolves it to
/// English or Simplified Chinese with the active interface locale.
pub const CONTENT_LANGUAGES: [(&str, &str); 60] = [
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

pub fn content_language_label(code: &str) -> &'static str {
    CONTENT_LANGUAGES
        .iter()
        .find(|(value, _)| *value == code)
        .map(|(_, label)| tr(label))
        .unwrap_or_else(|| tr("Chinese"))
}

pub fn speech_language_label(code: &str) -> String {
    let label = CONTENT_LANGUAGES
        .iter()
        .find(|(value, _)| *value == code)
        .map(|(_, label)| *label)
        .or_else(|| match code {
            "yue" => Some("Cantonese"),
            "fil" => Some("Filipino"),
            "nb" => Some("Norwegian (Bokmål)"),
            "mt" => Some("Maltese"),
            _ => None,
        });
    label.map_or_else(|| code.to_string(), |label| tr(label).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_language_labels_follow_interface_locale() {
        getnotic_i18n::set_language("zh-Hans");
        assert_eq!(getnotic_i18n::translate("zh-Hans", "German"), "德语");
        assert_eq!(
            content_language_label("de"),
            "德语",
            "locale={}",
            getnotic_i18n::current().code
        );
        getnotic_i18n::set_language("en");
        assert_eq!(content_language_label("de"), "German");
        getnotic_i18n::set_language("zh-Hans");
    }

    #[test]
    fn speech_language_labels_cover_every_local_transcription_model() {
        for model in getnotic_speech::models::transcription_models() {
            for code in model.languages {
                assert_ne!(speech_language_label(code), *code, "{}: {code}", model.id);
            }
        }
        assert_eq!(speech_language_label("unknown"), "unknown");
    }
}

pub struct InterfaceLocale;
impl Global for InterfaceLocale {}

pub fn apply(preference: &str, cx: &mut App) {
    let language = getnotic_i18n::set_language(preference);
    crate::component_i18n::init();
    gpui_kit::component::set_locale(language.code);
    cx.set_global(InterfaceLocale);
    cx.refresh_windows();
}
pub trait LocalizedPlaceholder: Sized + 'static {
    fn update_placeholder(
        &mut self,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    );
}

impl LocalizedPlaceholder for InputState {
    fn update_placeholder(
        &mut self,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_placeholder(text, window, cx);
    }
}

impl LocalizedPlaceholder for TextareaState {
    fn update_placeholder(
        &mut self,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_placeholder(text, window, cx);
    }
}

pub fn placeholder<T: LocalizedPlaceholder>(
    key: &'static str,
    window: &mut Window,
    cx: &mut Context<T>,
) -> SharedString {
    cx.observe_global_in::<InterfaceLocale>(window, move |input, window, cx| {
        input.update_placeholder(tr(key).into(), window, cx);
    })
    .detach();
    tr(key).into()
}

pub fn language_picker(id: &'static str, cx: &App) -> impl gpui_kit::IntoElement {
    let data = crate::state::AppData::global(cx);
    let stored_preference = data.read(cx).settings.app_language.clone();
    // New installs and legacy empty values use Simplified Chinese by default.
    let preference = if stored_preference.trim().is_empty() || stored_preference == "system" {
        getnotic_i18n::CHINESE.to_string()
    } else {
        stored_preference
    };
    let mut codes = Vec::new();
    codes.extend(getnotic_i18n::LANGUAGES.iter().map(|l| l.code));
    let options = codes
        .iter()
        .map(|code| {
            (
                getnotic_i18n::picker_label(code).to_string().into(),
                *code == preference,
            )
        })
        .collect();
    crate::ui::settings_row::picker(
        id,
        getnotic_i18n::picker_label(&preference).to_string(),
        options,
        move |index, _, cx| {
            if let Some(code) = codes.get(index) {
                data.update(cx, |data, cx| {
                    data.update_settings(|s| s.app_language = (*code).into(), cx)
                });
            }
        },
    )
}

/// Mirror interface rows, while playback, charts and content retain their own
/// ordering. These controls opt out by using GPUI's original h_flex.
pub fn h_flex() -> Div {
    let row = gpui_kit::component::h_flex();
    if getnotic_i18n::current().rtl {
        row.flex_row_reverse().text_align(TextAlign::Right)
    } else {
        row
    }
}

pub fn interface_alignment() -> TextAlign {
    if getnotic_i18n::current().rtl {
        TextAlign::Right
    } else {
        TextAlign::Left
    }
}

pub fn content_alignment(text: &str) -> TextAlign {
    if getnotic_i18n::content_is_rtl(text) {
        TextAlign::Right
    } else {
        TextAlign::Left
    }
}
