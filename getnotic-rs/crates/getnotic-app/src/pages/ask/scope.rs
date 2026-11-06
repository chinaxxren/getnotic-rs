//! The date range used by transcript search and answers.

use chrono::{DateTime, Datelike as _, Days, Local, NaiveDate, Utc};
use uuid::Uuid;

use crate::state::AskScope;

/// The calendar range a question or search is limited to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateScope {
    #[default]
    AnyTime,
    Today,
    Yesterday,
    LastSevenDays,
    Day(NaiveDate),
}

impl DateScope {
    pub fn label(self) -> String {
        match self {
            DateScope::AnyTime => getnotic_i18n::tr("Any time").into(),
            DateScope::Today => getnotic_i18n::tr("Today").into(),
            DateScope::Yesterday => getnotic_i18n::tr("Yesterday").into(),
            DateScope::LastSevenDays => getnotic_i18n::tr("Last 7 days").into(),
            DateScope::Day(day) => {
                let today = Local::now().date_naive();
                if day == today {
                    getnotic_i18n::tr("Today").into()
                } else if Some(day) == today.pred_opt() {
                    getnotic_i18n::tr("Yesterday").into()
                } else if day.year() == today.year() {
                    day.format_localized(
                        getnotic_i18n::date_pattern("%b %-d"),
                        getnotic_i18n::date_locale(),
                    )
                    .to_string()
                } else {
                    day.format_localized(
                        getnotic_i18n::date_pattern("%b %-d, %Y"),
                        getnotic_i18n::date_locale(),
                    )
                    .to_string()
                }
            }
        }
    }

    /// `[since, until)` in UTC; `None` for any time.
    pub fn bounds(self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let today = Local::now().date_naive();
        let (first, last) = match self {
            DateScope::AnyTime => return None,
            DateScope::Today => (today, today),
            DateScope::Yesterday => {
                let day = today.pred_opt()?;
                (day, day)
            }
            DateScope::LastSevenDays => (today.checked_sub_days(Days::new(6))?, today),
            DateScope::Day(day) => (day, day),
        };
        let (since, _) = getnotic_core::time::local_day_bounds(first);
        let (_, until) = getnotic_core::time::local_day_bounds(last);
        Some((since, until))
    }
}

/// The request sent to the engine for one question. Screen memory is left
/// out when the question is bound to chosen meetings.
pub fn ask_scope(date: DateScope, meeting_ids: Option<&[Uuid]>) -> AskScope {
    let bounds = date.bounds();
    AskScope {
        meeting_ids: meeting_ids.map(<[Uuid]>::to_vec).unwrap_or_default(),
        include_meetings: true,
        include_activity: false,
        include_screen: false,
        since: bounds.map(|(since, _)| since),
        until: bounds.map(|(_, until)| until),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_from_transcripts() {
        let scope = ask_scope(DateScope::Today, None);
        assert!(scope.include_meetings && !scope.include_screen);
        assert!(!scope.include_activity);
        assert!(scope.since.is_some() && scope.until.is_some());
        let bound = ask_scope(DateScope::AnyTime, Some(&[Uuid::nil()]));
        assert!(bound.include_meetings && !bound.include_screen);
    }

    #[test]
    fn seven_days_include_today() {
        let (since, until) = DateScope::LastSevenDays.bounds().unwrap();
        assert!(until > Utc::now());
        assert!((until - since).num_hours() >= 7 * 24 - 1);
        assert_eq!(DateScope::AnyTime.bounds(), None);
    }
}
