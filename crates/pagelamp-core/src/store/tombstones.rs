//! Store methods of course removal (schema 4, `course_tombstones`; calendar design §8.3–§8.5).
//!
//! - Stage 1 (`remove_course`) writes the tombstone and sets `hidden = 1` in one transaction,
//!   so v3 readers already leave the course out; new readers leave tombstoned courses out of
//!   every course list (`Store::list_courses`).
//! - Stage 2 (`purge_course`) deletes the course's rows (its LMS events explicitly, the rest by
//!   cascade) and its coverage record (`coverage`: what a sync noted as read and not read,
//!   with titles and addresses of the course) with `secure_delete` on (freed pages are
//!   zeroed), compacts the full-text index and marks the tombstone `purged`, with
//!   `files_pending` set in the same transaction when downloaded files are left to move. The
//!   caller then moves the files to the Trash, only then clears `files_pending`, and after the
//!   last course rewrites the database file without what was deleted and truncates the WAL
//!   (`checkpoint_after_purge`, outside a transaction).
//! - A purge that keeps the downloaded files records how it renames their folders
//!   (`record_set_aside`), so an undo after a quit can put them back; and where the student
//!   asked for the pre-update backup to go, the purge's transaction records that too
//!   (`backup_deletion`), so it is tried until it is done.
//! - The tombstone matches `(source_id, external_id)`; a sync skips `pending` and `purged` ones.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use chrono::Duration;
use rusqlite::{Row, params};

use super::migrate_v4::MIGRATED_FINGERPRINT;
use super::{
    CalendarChecks, Store, TextValue, expect_changed, get_opt_value, get_value, opt_date_text,
    ts_text,
};
use crate::Result;
use crate::calendar::CourseCalendar;
use crate::model::Timestamp;
use crate::removal::{
    BACKUP_DELETION_KEY, BackupDeletion, CourseSettings, PURGE_AFTER_DAYS, REWRITE_DUE_KEY,
    RemovalReason, SET_ASIDE_PREFIX, SetAside, Tombstone, TombstoneState, dates_only,
};
use crate::term::{CONFIRMED_DATES_KEY, CalendarOrigin};

impl TextValue for RemovalReason {
    fn parse_text(text: &str) -> Option<Self> {
        RemovalReason::ALL.into_iter().find(|r| r.as_str() == text)
    }
}

impl TextValue for TombstoneState {
    fn parse_text(text: &str) -> Option<Self> {
        TombstoneState::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

const TOMBSTONE_COLUMNS: &str = "source_id, external_id, course_id, code, name, reason, state, \
     removed_at, purge_after, purged_at, keep_files, files_pending, delete_backup, settings_json";

fn tombstone_from_row(row: &Row<'_>) -> rusqlite::Result<Tombstone> {
    let settings: String = row.get("settings_json")?;
    Ok(Tombstone {
        source_id: row.get("source_id")?,
        external_id: row.get("external_id")?,
        course_id: row.get("course_id")?,
        code: row.get("code")?,
        name: row.get("name")?,
        reason: get_value(row, "reason")?,
        state: get_value(row, "state")?,
        removed_at: get_value(row, "removed_at")?,
        purge_after: get_opt_value(row, "purge_after")?,
        purged_at: get_opt_value(row, "purged_at")?,
        keep_files: row.get("keep_files")?,
        files_pending: row.get("files_pending")?,
        delete_backup: row.get("delete_backup")?,
        settings: CourseSettings::read(&settings),
    })
}

impl Store {
    /// Stage 1: remove `course_id` (hide it, write a `pending` tombstone purged after 7 days).
    /// `keep_files` and `delete_backup` are the student's choices for the purge. `NotFound` for
    /// an unknown course; `Invalid` if it is already removed.
    pub fn remove_course(
        &self,
        course_id: &str,
        reason: RemovalReason,
        keep_files: bool,
        delete_backup: bool,
        now: Timestamp,
    ) -> Result<Tombstone> {
        self.atomic(|| {
            let course = self
                .get_course(course_id)?
                .ok_or_else(|| crate::Error::NotFound(format!("course '{course_id}'")))?;
            if self.tombstone(course_id)?.is_some() {
                return Err(crate::Error::Invalid(format!(
                    "{} is already removed",
                    course.display_name()
                )));
            }
            let settings = self.course_settings(course_id)?;
            let tombstone = Tombstone {
                source_id: course.source_id.clone(),
                external_id: course.external_id.clone(),
                course_id: course.id.clone(),
                code: course.code.clone(),
                name: course.name.clone(),
                reason,
                state: TombstoneState::Pending,
                removed_at: now,
                purge_after: Some(now + Duration::days(PURGE_AFTER_DAYS)),
                purged_at: None,
                keep_files,
                files_pending: false,
                delete_backup,
                settings,
            };
            self.conn.execute(
                &format!(
                    "INSERT INTO course_tombstones ({TOMBSTONE_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, 0, ?11, ?12)"
                ),
                params![
                    tombstone.source_id,
                    tombstone.external_id,
                    tombstone.course_id,
                    tombstone.code,
                    tombstone.name,
                    reason.as_str(),
                    TombstoneState::Pending.as_str(),
                    ts_text(now),
                    tombstone.purge_after.map(ts_text),
                    keep_files,
                    delete_backup,
                    serde_json::to_string(&tombstone.settings).expect("settings serialise"),
                ],
            )?;
            self.record_set_aside(course_id, &[])?;
            self.set_course_hidden(course_id, true)?;
            Ok(tombstone)
        })
    }

    /// The student's own settings of a course, as a tombstone keeps them (no material text).
    /// `NotFound` for an unknown course.
    pub fn course_settings(&self, course_id: &str) -> Result<CourseSettings> {
        let course = self
            .get_course(course_id)?
            .ok_or_else(|| crate::Error::NotFound(format!("course '{course_id}'")))?;
        let data = self.course_term_data(course_id)?.unwrap_or_default();
        let accepted = self.accepted_calendar_snapshot(course_id)?;
        let closed_text = self.closed_text(course_id)?;
        Ok(CourseSettings {
            ai_policy: Some(course.ai_policy),
            ai_policy_note: course.ai_policy_note,
            ai_access: Some(course.ai_access),
            ai_access_off_for: closed_text.closed_for,
            ai_access_allowed_for: closed_text.allowed,
            material_sharing: Some(course.material_sharing),
            hidden: course.hidden,
            user_term_start: data.user_term_start,
            user_term_end: data.user_term_end,
            dates_confirmed: self
                .setting_or_absent::<BTreeSet<String>>(CONFIRMED_DATES_KEY)?
                .is_some_and(|ids| ids.contains(course_id)),
            keep_current_until: data.keep_current_until,
            calendar: accepted
                .as_ref()
                .map(|(calendar, ..)| dates_only(calendar.clone())),
            calendar_in_doubt: accepted.is_some() && self.calendar_in_doubt(course_id)?,
            calendar_saved: self.calendar_saved(course_id),
            calendar_origin: accepted.as_ref().and_then(|(_, origin, _)| *origin),
            calendar_fingerprint: accepted.map(|(.., fingerprint)| fingerprint),
            calendar_sources: self
                .query_opt(
                    "SELECT calendar_sources FROM courses WHERE id = ?1",
                    [course_id],
                    |row| row.get(0),
                )?
                .flatten(),
            access_restricted: data.lms.access_restricted == Some(true),
        })
    }

    /// How many generated items (explanations, notes, readings) a course has.
    pub fn course_generation_count(&self, course_id: &str) -> Result<u32> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM generations WHERE course_id = ?1",
            [course_id],
            |row| row.get(0),
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// The accepted calendar, with its origin and its fingerprint (a restore puts them back).
    fn accepted_calendar_snapshot(
        &self,
        course_id: &str,
    ) -> Result<Option<(CourseCalendar, Option<CalendarOrigin>, String)>> {
        let row: Option<(String, String, String)> = self.query_opt(
            "SELECT calendar_json, origin, fingerprint FROM course_calendars
             WHERE course_id = ?1 AND state = 'accepted'",
            [course_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(row.and_then(|(json, origin, fingerprint)| {
            let calendar = serde_json::from_str(&json).ok()?;
            let origin = serde_json::from_value(serde_json::Value::String(origin)).ok();
            Some((calendar, origin, fingerprint))
        }))
    }

    /// Every tombstone, newest removal first.
    pub fn tombstones(&self) -> Result<Vec<Tombstone>> {
        self.query_list(
            &format!(
                "SELECT {TOMBSTONE_COLUMNS} FROM course_tombstones
                 ORDER BY removed_at DESC, course_id"
            ),
            [],
            tombstone_from_row,
        )
    }

    /// The tombstone of `course_id`, if it was removed.
    pub fn tombstone(&self, course_id: &str) -> Result<Option<Tombstone>> {
        self.query_opt(
            &format!("SELECT {TOMBSTONE_COLUMNS} FROM course_tombstones WHERE course_id = ?1"),
            [course_id],
            tombstone_from_row,
        )
    }

    /// A source's tombstones by external id (what its sync compares against).
    pub fn tombstone_states(&self, source_id: &str) -> Result<HashMap<String, TombstoneState>> {
        let pairs: Vec<(String, TombstoneState)> = self.query_list(
            "SELECT external_id, state FROM course_tombstones WHERE source_id = ?1",
            [source_id],
            |row| Ok((row.get("external_id")?, get_value(row, "state")?)),
        )?;
        Ok(pairs.into_iter().collect())
    }

    /// `pending` tombstones whose purge is due at `now`.
    pub fn due_purges(&self, now: Timestamp) -> Result<Vec<Tombstone>> {
        self.query_list(
            &format!(
                "SELECT {TOMBSTONE_COLUMNS} FROM course_tombstones
                 WHERE state = 'pending' AND purge_after <= ?1
                 ORDER BY purge_after, course_id"
            ),
            [ts_text(now)],
            tombstone_from_row,
        )
    }

    /// "Delete now": a `pending` removal is due from `now` on, so where its purge fails, each
    /// sync tries again instead of waiting for the 7 days.
    pub fn make_purge_due(&self, course_id: &str, now: Timestamp) -> Result<()> {
        self.conn.execute(
            "UPDATE course_tombstones SET purge_after = ?2
             WHERE course_id = ?1 AND state = 'pending' AND purge_after > ?2",
            params![course_id, ts_text(now)],
        )?;
        Ok(())
    }

    /// How a purge of `course_id`, or the removal of a source with that id, that didn't finish was
    /// renaming the folders of downloads to keep (empty: none is under way).
    pub fn set_aside_record(&self, course_id: &str) -> Result<Vec<SetAside>> {
        Ok(self
            .setting_or_absent(&format!("{SET_ASIDE_PREFIX}{course_id}"))?
            .unwrap_or_default())
    }

    /// Record those renames, before the first one; without any, forget the record.
    pub fn record_set_aside(&self, course_id: &str, renames: &[SetAside]) -> Result<()> {
        let key = format!("{SET_ASIDE_PREFIX}{course_id}");
        if renames.is_empty() {
            self.remove_setting(&key)
        } else {
            self.set_setting(&key, &renames)
        }
    }

    /// Forget those records of `source_id` and every course of it (the source goes).
    pub fn forget_set_aside(&self, source_id: &str) -> Result<()> {
        self.record_set_aside(source_id, &[])?;
        self.remove_settings_with_prefix(&format!("{SET_ASIDE_PREFIX}{source_id}/"))?;
        Ok(())
    }

    /// The pre-update backup a purge asked to delete, while it isn't gone.
    pub fn backup_deletion(&self) -> Result<Option<BackupDeletion>> {
        self.setting_or_absent(BACKUP_DELETION_KEY)
    }

    /// Ask for the pre-update backup that is there now to be deleted. (One made while the clock was
    /// ahead has a later time than `now`, and it is the one the student means.)
    pub fn ask_backup_deletion(&self, now: Timestamp) -> Result<()> {
        let db = self.conn.path().filter(|path| !path.is_empty());
        let made_at = db.and_then(|db| super::newest_database_backup(Path::new(db)));
        self.set_backup_deletion(Some(&BackupDeletion {
            requested_at: made_at.map_or(now, |made_at| now.max(made_at.into())),
            failed: false,
        }))
    }

    /// Record that request, note that a try failed, or (`None`) that it is done.
    pub fn set_backup_deletion(&self, deletion: Option<&BackupDeletion>) -> Result<()> {
        match deletion {
            Some(deletion) => self.set_setting(BACKUP_DELETION_KEY, deletion),
            None => self.remove_setting(BACKUP_DELETION_KEY),
        }
    }

    /// Undo stage 1: the course's previous `hidden` comes back and the tombstone goes.
    /// `Invalid` unless the removal is still `pending`.
    pub fn undo_removal(&self, course_id: &str) -> Result<()> {
        self.atomic(|| {
            let tombstone = self.require_tombstone(course_id)?;
            if tombstone.state != TombstoneState::Pending {
                return Err(crate::Error::Invalid(
                    "only a removal that isn't purged yet can be undone".to_string(),
                ));
            }
            self.set_course_hidden(course_id, tombstone.settings.hidden)?;
            // The course still has its settings. Off here and not there: the record can't say
            // whether the course was hidden (`CourseSettings::read`). Only the access: for which
            // courses a sync turned it off stays as it is.
            if tombstone.settings.ai_access == Some(false) {
                self.write_ai_access(course_id, false)?;
            }
            self.record_set_aside(course_id, &[])?;
            self.delete_tombstone(course_id)
        })
    }

    /// Stage 2, the database part: delete the course's LMS events (by its own source; feed
    /// events only lose their link), the course row with everything that cascades (modules,
    /// materials, chunks and their index entries, calendars, generations), the course's
    /// coverage record and the record of its downloads (settings, so nothing cascades to
    /// them), compact the full-text index, and mark the tombstone `purged`, with
    /// `files_pending` (downloaded files are left to move) in the same transaction. The kept
    /// folders have their new names for good then (`record_set_aside`), and the pre-update backup
    /// is asked to go if the student chose so (`backup_deletion`). Courses that a sync closed for
    /// its files keep in mind which those are (`ClosedText::files`). `NotFound` without a
    /// tombstone.
    pub fn purge_course(&self, course_id: &str, now: Timestamp, files_pending: bool) -> Result<()> {
        self.overwrite_what_is_deleted()?;
        self.atomic(|| {
            let changed = self.conn.execute(
                "UPDATE course_tombstones
                 SET state = 'purged', purged_at = ?2, purge_after = NULL, files_pending = ?3
                 WHERE course_id = ?1",
                params![course_id, ts_text(now), files_pending],
            )?;
            expect_changed(changed, "removed course", course_id)?;
            let tombstone = self.require_tombstone(course_id)?;
            self.record_set_aside(course_id, &[])?;
            if tombstone.delete_backup {
                self.ask_backup_deletion(now)?;
            }
            // (One the AI app could read until it was removed has no closed text to hand over.)
            let closed = if tombstone.settings.closed_by_student() {
                self.course_contents(course_id)?
            } else {
                self.closed_text(course_id)?.files
            };
            self.hand_over_closed_text(course_id, &closed)?;
            // (Marks have their events' courses before those events go.)
            self.refresh_mark_courses(Some(&tombstone.source_id))?;
            self.conn.execute(
                "DELETE FROM events WHERE course_id = ?1 AND source_id = ?2",
                params![course_id, tombstone.source_id],
            )?;
            self.conn
                .execute("DELETE FROM courses WHERE id = ?1", [course_id])?;
            // What the last sync noted about the course (titles and addresses of what it
            // read and didn't) is kept in the settings table: it goes with the course.
            crate::coverage::remove(self, course_id)?;
            // And what was downloaded for it: files kept on disk are the student's from now on.
            crate::downloads::remove(self, course_id)?;
            // So do its entries in the dates records (confirmed, copied from or to it), in "Not
            // now" and in the count of proposals.
            crate::term::forget_dates_records(self, |id| id == course_id)?;
            crate::snooze::forget_course_ids(self, |id| id == course_id)?;
            self.forget_file_records(|id| id == course_id)?;
            // And the ticks of its deadlines: its own are gone; a calendar feed's deadline that is
            // still there keeps its tick, with no course like the deadline.
            self.forget_marks_of_removed_courses(|id| id == course_id)?;
            self.clean_up_after_delete()
        })
    }

    /// After a purge, a source's removal or that of all AI data, outside any transaction, so that
    /// nothing of what was deleted stays in the files. First the database file is rewritten with what it still holds
    /// (`VACUUM`, if `REWRITE_DUE_KEY` says so): zeroed or not, SQLite leaves copies of rows
    /// where it moved them within or between pages, and of text that a sync replaced. Then the
    /// WAL is emptied. Best effort: a rewrite that fails (another program is writing, or there
    /// isn't the free space it needs, up to twice the file's size) is tried again at the next
    /// sync; a reader holding the WAL open only delays it to a later checkpoint.
    pub fn checkpoint_after_purge(&self) {
        if let Ok(Some(true)) = self.setting_or_absent(REWRITE_DUE_KEY) {
            let rewritten = self.conn.execute_batch("VACUUM");
            if let Err(err) = rewritten
                .map_err(crate::Error::from)
                .and_then(|()| self.remove_setting(REWRITE_DUE_KEY))
            {
                tracing::warn!("could not rewrite the database after a removal: {err}");
            }
        }
        let _ = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }

    /// Set a tombstone's state (a restore: `restoring`, then back to `purged` if the course
    /// didn't come back).
    pub fn set_tombstone_state(&self, course_id: &str, state: TombstoneState) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE course_tombstones SET state = ?2 WHERE course_id = ?1",
            params![course_id, state.as_str()],
        )?;
        expect_changed(changed, "removed course", course_id)
    }

    /// Whether the LMS restricts the removed course by date, which a restore that can't bring it
    /// back says. Nothing to note for a course that wasn't removed.
    pub fn set_removed_course_restricted(&self, course_id: &str, restricted: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE course_tombstones
             SET settings_json = json_set(settings_json, '$.access_restricted', json(?2))
             WHERE course_id = ?1 AND json_valid(settings_json)",
            params![course_id, if restricted { "true" } else { "false" }],
        )?;
        Ok(())
    }

    /// Whether the downloaded files still wait for the Trash (cleared only once every folder
    /// is handled).
    pub fn set_tombstone_files_pending(&self, course_id: &str, pending: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE course_tombstones SET files_pending = ?2 WHERE course_id = ?1",
            params![course_id, pending],
        )?;
        expect_changed(changed, "removed course", course_id)
    }

    /// Forget a tombstone, with the student's settings in it (the next sync brings the course back
    /// if its source still lists it).
    pub fn delete_tombstone(&self, course_id: &str) -> Result<()> {
        let changed = self.conn.execute(
            "DELETE FROM course_tombstones WHERE course_id = ?1",
            [course_id],
        )?;
        expect_changed(changed, "removed course", course_id)
    }

    /// While a purged course is synced back (`restoring`), what kept its text from an AI app
    /// (policy, AI access off, hidden) holds from the moment its row is there. The rest follows
    /// when the sync is done (`apply_restored_settings`); until then the row has the defaults.
    /// For whose files a sync had closed it, and whose the student allowed in it, is known again
    /// before this sync looks at its files.
    pub(super) fn close_restoring_course(&self, course_id: &str) -> Result<()> {
        let Some(tombstone) = self
            .tombstone(course_id)?
            .filter(|t| t.state == TombstoneState::Restoring)
        else {
            return Ok(());
        };
        let s = &tombstone.settings;
        if let Some(policy) = s.ai_policy {
            self.set_course_policy(course_id, policy, s.ai_policy_note.as_deref())?;
        }
        if s.ai_access == Some(false) {
            self.write_ai_access(course_id, false)?;
        }
        if s.hidden {
            self.set_course_hidden(course_id, true)?;
        }
        self.change_closed_text(course_id, |text| {
            text.closed_for.extend(s.ai_access_off_for.clone());
            text.allowed.extend(s.ai_access_allowed_for.iter().cloned());
        })
    }

    /// A restored course gets the student's settings back: AI policy and note, access, the
    /// materials question, hidden, term dates (confirmed again if they were), "I'm still taking
    /// this", the materials they added to or removed from its syllabus readings, and its calendar
    /// in force as it was, with its origin and fingerprint (a record that kept neither brings it
    /// back as `restored`). Then the tombstone goes.
    pub fn apply_restored_settings(&self, course_id: &str, now: Timestamp) -> Result<()> {
        self.atomic(|| {
            let tombstone = self.require_tombstone(course_id)?;
            let s = &tombstone.settings;
            if let Some(policy) = s.ai_policy {
                self.set_course_policy(course_id, policy, s.ai_policy_note.as_deref())?;
            }
            // (Off stays off: the sync that brought the course back may have turned it off, for
            // text of another course the AI app may not read.)
            if s.student_turned_ai_off() {
                self.set_course_ai_access(course_id, false)?;
            }
            if let Some(sharing) = s.material_sharing {
                self.set_course_material_sharing(course_id, sharing)?;
            }
            self.set_course_hidden(course_id, s.hidden)?;
            self.conn.execute(
                "UPDATE courses SET user_term_start = ?2, user_term_end = ?3,
                     keep_current_until = ?4, calendar_sources = ?5
                 WHERE id = ?1",
                params![
                    course_id,
                    opt_date_text(s.user_term_start),
                    opt_date_text(s.user_term_end),
                    opt_date_text(s.keep_current_until),
                    s.calendar_sources
                ],
            )?;
            if s.dates_confirmed && (s.user_term_start.is_some() || s.user_term_end.is_some()) {
                let mut confirmed = self
                    .setting_or_absent::<BTreeSet<String>>(CONFIRMED_DATES_KEY)?
                    .unwrap_or_default();
                if confirmed.insert(course_id.to_string()) {
                    self.set_setting(CONFIRMED_DATES_KEY, &confirmed)?;
                }
            }
            if let Some(calendar) = &s.calendar {
                // As it was: a 0.1 calendar the student never checked stays `legacy`. Only a
                // calendar the record holds in full keeps its fingerprint (the v4 data step's
                // `legacy`, and the student's own). One a reader proposed comes back without
                // its labels and evidence, so it is `restored`: the same materials may then be
                // proposed again in full.
                let origin = s.calendar_origin.unwrap_or(CalendarOrigin::Restored);
                let checks = CalendarChecks {
                    // Whatever the doubt was about: the quotes of `not_shown` aren't kept.
                    disagrees_with_notes: s.calendar_in_doubt,
                    saved: s.calendar_saved,
                    ..CalendarChecks::default()
                };
                let fingerprint = match s.calendar_fingerprint.as_deref() {
                    Some(kept)
                        if kept == MIGRATED_FINGERPRINT || origin == CalendarOrigin::User =>
                    {
                        kept
                    }
                    _ => "restored",
                };
                self.conn.execute(
                    "INSERT INTO course_calendars
                         (course_id, origin, state, calendar_json, evidence_json, checks_json,
                          manifest_json, fingerprint, created_at, decided_at)
                     VALUES (?1, ?2, 'accepted', ?3, '[]', ?6, '[]', ?4, ?5, ?5)",
                    params![
                        course_id,
                        origin.as_str(),
                        serde_json::to_string(calendar).expect("calendars serialise"),
                        fingerprint,
                        ts_text(now),
                        serde_json::to_string(&checks).expect("checks serialise"),
                    ],
                )?;
            }
            self.delete_tombstone(course_id)
        })
    }

    fn require_tombstone(&self, course_id: &str) -> Result<Tombstone> {
        self.tombstone(course_id)?
            .ok_or_else(|| crate::Error::NotFound(format!("removed course '{course_id}'")))
    }
}
