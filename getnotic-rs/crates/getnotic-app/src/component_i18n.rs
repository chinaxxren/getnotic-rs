//! Extend the pinned GPUI component backend with the app's catalogs. This
//! covers the controls we use without vendoring or changing the UI dependency.

use std::borrow::Cow;
use std::sync::Once;

use rust_i18n::Backend;

const TEXT: &[(&str, &str)] = &[
    ("DatePicker.placeholder", "Select date"),
    ("DatePicker.time", "Time"),
    ("Select.placeholder", "Please select"),
    ("ComboBox.placeholder", "Please select"),
    ("ComboBox.search_placeholder", "Search..."),
    ("ComboBox.empty", "No results"),
    ("DropdownButton.more_options", "More options"),
    ("Dialog.ok", "OK"),
    ("Dialog.cancel", "Cancel"),
    ("List.search_placeholder", "Search..."),
    ("Input.Decrement", "Decrement"),
    ("Input.Increment", "Increment"),
    ("Input.Fold", "Fold"),
    ("Input.Unfold", "Unfold"),
    ("Input.Whole Word", "Whole Word"),
    ("Input.Learn Spelling", "Learn Spelling"),
    ("Input.Ignore Spelling", "Ignore Spelling"),
    ("Input.No Guesses Found", "No Guesses Found"),
    ("Input.Replace", "Replace"),
    ("Input.Replace All", "Replace All"),
    ("Input.Cut", "Cut"),
    ("Input.Copy", "Copy"),
    ("Input.Paste", "Paste"),
    ("Input.Select All", "Select All"),
    ("Input.Go to Definition", "Go to Definition"),
    ("Input.Show Code Actions", "Show Code Actions"),
    ("Input.Show Password", "Show password"),
    ("Input.Hide Password", "Hide password"),
    ("Input.Clear", "Clear"),
];

struct ComponentTranslations;
static BACKEND: ComponentTranslations = ComponentTranslations;

pub fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| gpui_kit::component::_rust_i18n_extend(&BACKEND, "GetNotic"));
}

impl Backend for ComponentTranslations {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        getnotic_i18n::LANGUAGES
            .iter()
            .map(|l| Cow::Borrowed(l.code))
            .collect()
    }

    fn translate(&self, locale: &str, key: &str) -> Option<Cow<'_, str>> {
        let key = key.strip_prefix("GetNotic.")?;
        if let Some((_, text)) = TEXT.iter().find(|(candidate, _)| *candidate == key) {
            return Some(Cow::Owned(
                getnotic_i18n::translate(locale, text).to_string(),
            ));
        }
        let date_locale = getnotic_i18n::date_locale_for(locale);
        if let Some(day) = key
            .strip_prefix("Calendar.week.")
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|day| *day < 7)
        {
            let date = chrono::NaiveDate::from_ymd_opt(2026, 10, 18 + day)?;
            return Some(Cow::Owned(
                date.format_localized("%a", date_locale).to_string(),
            ));
        }
        if let Some(month) = key.strip_prefix("Calendar.month.") {
            for number in 1..=12 {
                let date = chrono::NaiveDate::from_ymd_opt(2026, number, 1)?;
                if date.format("%B").to_string() == month {
                    return Some(Cow::Owned(
                        date.format_localized("%B", date_locale).to_string(),
                    ));
                }
            }
        }
        None
    }

    fn messages_for_locale(&self, locale: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        Some(
            TEXT.iter()
                .map(|(key, text)| {
                    (
                        Cow::Owned(format!("GetNotic.{key}")),
                        Cow::Owned(getnotic_i18n::translate(locale, text).to_string()),
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framework_controls_use_app_translations() {
        init();
        assert_eq!(
            gpui_kit::component::_rust_i18n_translate("en", "Dialog.cancel"),
            "Cancel"
        );
        assert_eq!(
            gpui_kit::component::_rust_i18n_translate("zh-Hans", "Dialog.cancel"),
            "取消"
        );
        let locale = getnotic_i18n::date_locale_for("zh-Hans");
        assert_eq!(
            gpui_kit::component::_rust_i18n_translate("zh-Hans", "Calendar.month.October"),
            chrono::NaiveDate::from_ymd_opt(2026, 10, 1)
                .unwrap()
                .format_localized("%B", locale)
                .to_string()
        );
        assert_eq!(
            gpui_kit::component::_rust_i18n_translate("zh-Hans", "Calendar.week.1"),
            chrono::NaiveDate::from_ymd_opt(2026, 10, 19)
                .unwrap()
                .format_localized("%a", locale)
                .to_string()
        );
        // A dependency update must not silently add an untranslated control.
        for (key, value) in gpui_kit::component::_rust_i18n_backend()
            .messages_for_locale("en")
            .unwrap()
        {
            if TEXT
                .iter()
                .any(|(known, _)| known.split('.').next() == key.split('.').next())
            {
                assert!(
                    TEXT.iter()
                        .any(|(known, text)| *known == key && *text == value),
                    "New component text: {key} = {value}"
                );
            }
        }
    }
}
