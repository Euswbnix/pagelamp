//! "Not now" on a list of courses, kept in settings: quiet until a day, for the courses listed
//! when it was pressed. And what goes from it, and from the count of an AI app's calendar
//! proposals, when a course is deleted.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::store::Store;

/// Settings key: "Not now" on "N courses look finished" (a `Snooze`).
pub const LIFECYCLE_BANNER_KEY: &str = "lifecycle.banner_snoozed";
/// Settings key: "Not now" on the syllabus reading offers (a `Snooze`).
pub const CALENDAR_OFFERS_KEY: &str = "calendar.offers_snoozed";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snooze {
    pub until: Option<NaiveDate>,
    /// Ids of the courses listed when it was pressed.
    pub courses: Vec<String>,
}

/// Drop the courses `gone` picks (their data was deleted, or their source removed) from both
/// "Not now" and from the day's count of calendar proposals: the id of a folder course holds the
/// folder's name. What is kept for other courses stays; a row with no course left goes.
pub fn forget_course_ids(store: &Store, gone: impl Fn(&str) -> bool) -> Result<()> {
    for key in [LIFECYCLE_BANNER_KEY, CALENDAR_OFFERS_KEY] {
        let Some(mut snooze) = store.setting_or_absent::<Snooze>(key)? else {
            continue;
        };
        let before = snooze.courses.len();
        snooze.courses.retain(|id| !gone(id));
        if snooze.courses.is_empty() && before > 0 {
            store.remove_setting(key)?;
        } else if snooze.courses.len() != before {
            store.set_setting(key, &snooze)?;
        }
    }
    crate::calendar::app_proposal::forget_counts(store, gone)
}
