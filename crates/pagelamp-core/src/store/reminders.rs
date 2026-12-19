//! Which reminders were shown (`reminders_shown`, schema 4; model-access design §5.3, §5.4):
//! their ids are kept 60 days. (Earlier builds also noted there which courses' sharing reminder,
//! `material_sharing:<course>`, was shown: nothing reads those rows, and they go with the rest.)

use std::collections::HashSet;

use chrono::Duration;
use rusqlite::params;

use super::{Store, ts_text};
use crate::Result;
use crate::model::Timestamp;

/// How long a shown reminder's id is kept.
pub const REMINDERS_SHOWN_DAYS: i64 = 60;

impl Store {
    /// The ids of shown reminders.
    pub fn shown_reminders(&self) -> Result<HashSet<String>> {
        Ok(self
            .query_list("SELECT id FROM reminders_shown", [], |row| {
                row.get::<_, String>(0)
            })?
            .into_iter()
            .collect())
    }

    /// Record `ids` as shown at `now` (again: no change), and forget what was shown more than
    /// 60 days ago. The caller checks the ids are reminder ids.
    pub fn mark_reminders_shown(&self, ids: &[String], now: Timestamp) -> Result<()> {
        self.atomic(|| {
            for id in ids {
                self.conn.execute(
                    "INSERT OR IGNORE INTO reminders_shown (id, shown_at) VALUES (?1, ?2)",
                    params![id, ts_text(now)],
                )?;
            }
            self.conn.execute(
                "DELETE FROM reminders_shown WHERE shown_at < ?1",
                [ts_text(now - Duration::days(REMINDERS_SHOWN_DAYS))],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;

    /// Also the rows of earlier builds' sharing reminders, which nothing else deletes.
    #[test]
    fn whatever_was_shown_is_forgotten_after_60_days() {
        let store = Store::open_in_memory().unwrap();
        let old = Utc.with_ymd_and_hms(2026, 7, 1, 9, 0, 0).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 11, 2, 9, 0, 0).unwrap();
        let shown = |id: &str, at| store.mark_reminders_shown(&[id.to_string()], at).unwrap();
        shown("weekly_digest:2026-06-29", old);
        shown("material_sharing:folder:x/course/A", old);
        assert_eq!(store.shown_reminders().unwrap().len(), 2);
        shown("weekly_digest:2026-11-02", now);
        assert_eq!(
            store.shown_reminders().unwrap(),
            HashSet::from(["weekly_digest:2026-11-02".to_string()])
        );
    }
}
