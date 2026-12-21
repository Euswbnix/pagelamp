//! Done marks for deadlines (schema 5): what the student ticked done or not done
//! (`deadline_marks`), and what the course's site says (`events.done_in_source`).
//!
//! - A deadline is done when the student says so, else when its site does, else it is open.
//! - The site's answer is written by the Canvas sync for the events its planner returned
//!   (`record_source_done`); events it didn't return keep theirs.
//! - A mark keeps the site's answer it was set against (`against`) and lasts until the site
//!   changes that answer: ticked done while Canvas said nothing, then handed in (the mark goes,
//!   Canvas's answer shows), then a teacher asks for it again (open again, not hidden by an old
//!   tick). A mark that only says what the site says isn't kept.
//! - Marks go with their source, when their event is no deadline any more, and when the event has
//!   been gone and the mark is older than `MARKS_KEPT_DAYS`. A deleted course takes the marks of
//!   its own deadlines with it, and those whose deadline is gone (by `course_id`, which follows
//!   the event's course); the tick of a calendar feed's deadline that is still there stays with
//!   the feed's entry, with no course like the entry (`forget_marks_of_removed_courses`).

use std::collections::HashMap;

use chrono::{Duration, Utc};
use rusqlite::{OptionalExtension, params};

use super::{EVENT_COLUMNS, Store, event_from_row, get_opt_value, ts_text};
use crate::model::{DoneBy, DoneMark, Event, SourceDone, Timestamp};
use crate::{Error, Result};

/// A mark whose event is gone is kept this long after it was set (a course's events can be away
/// for a while: an access restriction, a term the site hides), then goes at the next sync.
pub const MARKS_KEPT_DAYS: i64 = 730;

impl Store {
    /// What the course's site says of the events of `source_id` its planner returned: for each id,
    /// its answer (`None`: open, or nothing said). An event that isn't a deadline
    /// (`EventKind::is_deadline`) takes none, and an id that isn't one of the source's events is
    /// skipped. A mark goes when the answer differs from the one it was set against. All or
    /// nothing.
    pub fn record_source_done(
        &self,
        source_id: &str,
        answers: &[(String, Option<SourceDone>)],
    ) -> Result<()> {
        self.atomic(|| {
            for (event_id, answer) in answers {
                let Some(event) = self.source_event(source_id, event_id)? else {
                    continue;
                };
                let answer = answer.filter(|_| event.kind.is_deadline());
                let answer = answer.map(SourceDone::as_str);
                self.conn.execute(
                    "UPDATE events SET done_in_source = ?2 WHERE id = ?1",
                    params![event_id, answer],
                )?;
                self.conn.execute(
                    "DELETE FROM deadline_marks WHERE event_id = ?1 AND against IS NOT ?2",
                    params![event_id, answer],
                )?;
            }
            Ok(())
        })
    }

    /// The student says a deadline is done (`done`) or not. `NotFound` for an unknown event and
    /// for one of a course that waits for removal (it is in no list); `Invalid` for one that isn't
    /// a deadline (`EventKind::is_deadline`: a class, another calendar entry). Saying what the
    /// site says deletes the mark: the deadline then follows the site again. (Read and written in
    /// one transaction: a sync can't change the site's answer in between.)
    pub fn set_deadline_done(&self, event_id: &str, done: bool, now: Timestamp) -> Result<()> {
        let not_found = || Error::NotFound(format!("deadline '{event_id}'"));
        self.atomic(|| {
            let event = self.get_event(event_id)?.ok_or_else(not_found)?;
            if let Some(course) = &event.course_id
                && self.tombstone(course)?.is_some()
            {
                return Err(not_found());
            }
            if !event.kind.is_deadline() {
                return Err(Error::Invalid(format!(
                    "'{}' is no deadline: only work that is due, an exam or a to-do can be marked \
                     done",
                    event.title
                )));
            }
            let answer = self.source_done(event_id)?;
            if done == answer.is_some() {
                self.conn
                    .execute("DELETE FROM deadline_marks WHERE event_id = ?1", [event_id])?;
            } else {
                self.conn.execute(
                    "INSERT INTO deadline_marks
                         (event_id, source_id, course_id, done, against, marked_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(event_id) DO UPDATE SET
                         source_id = excluded.source_id,
                         course_id = excluded.course_id,
                         done = excluded.done,
                         against = excluded.against,
                         marked_at = excluded.marked_at",
                    params![
                        event_id,
                        event.source_id,
                        event.course_id,
                        done,
                        answer.map(SourceDone::as_str),
                        ts_text(now),
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// The deadlines that are done, by event id, with who says so. A student's "not done" hides
    /// what the site says.
    pub fn done_marks(&self) -> Result<HashMap<String, DoneMark>> {
        let rows = self.query_list(
            "SELECT e.id, e.done_in_source, m.done, m.marked_at
             FROM events e LEFT JOIN deadline_marks m ON m.event_id = e.id
             WHERE e.done_in_source IS NOT NULL OR m.done IS NOT NULL",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    get_opt_value::<SourceDone>(row, "done_in_source")?,
                    row.get::<_, Option<bool>>(2)?,
                    get_opt_value::<Timestamp>(row, "marked_at")?,
                ))
            },
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, answer, marked, at)| {
                let mark = match marked {
                    Some(true) => DoneMark {
                        by: DoneBy::Student,
                        at,
                    },
                    Some(false) => return None,
                    None => DoneMark {
                        by: answer?.into(),
                        at: None,
                    },
                };
                Some((id, mark))
            })
            .collect())
    }

    /// After a source's events were replaced, in the same transaction: an event that is no
    /// deadline any more loses its site's answer and its mark (a calendar read anew can make a
    /// "deadline" a class), the source's marks take their event's course, and a mark whose event
    /// is gone goes once it is older than `MARKS_KEPT_DAYS`.
    pub(super) fn tidy_deadline_marks(&self, source_id: &str) -> Result<()> {
        let marked: Vec<Event> = self.query_list(
            &format!(
                "SELECT {EVENT_COLUMNS} FROM events
                 WHERE source_id = ?1
                   AND (done_in_source IS NOT NULL
                        OR id IN (SELECT event_id FROM deadline_marks))"
            ),
            [source_id],
            event_from_row,
        )?;
        for event in marked.iter().filter(|event| !event.kind.is_deadline()) {
            self.conn.execute(
                "UPDATE events SET done_in_source = NULL WHERE id = ?1",
                [&event.id],
            )?;
            self.conn.execute(
                "DELETE FROM deadline_marks WHERE event_id = ?1",
                [&event.id],
            )?;
        }
        self.refresh_mark_courses(Some(source_id))?;
        let cutoff = ts_text(Utc::now() - Duration::days(MARKS_KEPT_DAYS));
        self.conn.execute(
            "DELETE FROM deadline_marks
             WHERE source_id = ?1 AND marked_at < ?2
               AND event_id NOT IN (SELECT id FROM events)",
            params![source_id, cutoff],
        )?;
        Ok(())
    }

    /// Marks take the course of their event (a feed's event linked later), those of `source_id`
    /// or all.
    pub(super) fn refresh_mark_courses(&self, source_id: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE deadline_marks
             SET course_id = (SELECT course_id FROM events WHERE events.id = deadline_marks.event_id)
             WHERE (?1 IS NULL OR source_id = ?1)
               AND EXISTS (SELECT 1 FROM events WHERE events.id = deadline_marks.event_id)",
            [source_id],
        )?;
        Ok(())
    }

    /// After the courses `gone` says were deleted (`remove_source`, `purge_course`,
    /// `prune_courses`), with their own deadlines (or their marks: `prune_courses`): a mark of a
    /// deadline that is still there, a calendar feed's that was linked to one of them, stays with
    /// it, now with no course, like the deadline, so that it doesn't look open again; one whose
    /// deadline is gone too goes with the course, so that the course, added again, can't take it
    /// back.
    pub(super) fn forget_marks_of_removed_courses(
        &self,
        gone: impl Fn(&str) -> bool,
    ) -> Result<()> {
        self.refresh_mark_courses(None)?;
        let courses: Vec<String> = self.query_list(
            "SELECT DISTINCT course_id FROM deadline_marks WHERE course_id IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        for course in courses.iter().filter(|course| gone(course)) {
            self.conn
                .execute("DELETE FROM deadline_marks WHERE course_id = ?1", [course])?;
        }
        Ok(())
    }

    /// What the course's site says of an event (`events.done_in_source`).
    fn source_done(&self, event_id: &str) -> Result<Option<SourceDone>> {
        Ok(self
            .conn
            .query_row(
                "SELECT done_in_source FROM events WHERE id = ?1",
                [event_id],
                |row| get_opt_value::<SourceDone>(row, "done_in_source"),
            )
            .optional()?
            .flatten())
    }

    /// One event of `source_id`, if it is one.
    fn source_event(&self, source_id: &str, event_id: &str) -> Result<Option<Event>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {EVENT_COLUMNS} FROM events WHERE id = ?1 AND source_id = ?2"),
                params![event_id, source_id],
                event_from_row,
            )
            .optional()?)
    }
}
