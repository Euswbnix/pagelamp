//! Store methods for course folders that are missing or have a new name (calendar design §5.1;
//! used by `pagelamp_local::sync_folder`).
//!
//! The folder's name is the course's identity, so a folder that isn't there says nothing about
//! what the student wants: a course with `has_student_settings` keeps its row, with
//! `enrollment_active = 0`, until its folder is back, the student removes it, or nothing that
//! counts there is left. Its materials go; `REMEMBERED_FILES_KEY` keeps what they contained, to
//! know them again when they turn up in another folder.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use rusqlite::params;
use serde_json::Value;

use super::Store;
use crate::Result;

/// Settings key (`FileRecord`): the files of each folder course that the AI app may not read,
/// also those that are no longer in it, and of each course whose folder is missing. Written by a
/// folder sync before it reads any course, so that neither a stopped sync nor a file that is
/// somewhere else for a while makes it forget them.
pub const REMEMBERED_FILES_KEY: &str = "folder.remembered_files";

/// By course id, the SHA-256 of files (never of an empty file, which says nothing). An entry
/// goes with its course.
pub type FileRecord = BTreeMap<String, BTreeSet<String>>;

/// The fingerprint of the calendars that mirror the dates of 0.1 (`migrate_v4`).
const LEGACY_FINGERPRINT: &str = "legacy";

/// SHA-256 of no bytes at all.
const EMPTY_FILE: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The tables whose `course_id` follows a course to its new id. (Modules and materials are read
/// again under their new ids; a removed course is never renamed, so tombstones aren't here: only
/// their settings can name another course. A folder makes no events of its own, so the ids of
/// the deadlines that the student marked done stay as they are.)
const FOLLOWING_TABLES: [&str; 4] = [
    "events",
    "generations",
    "course_calendars",
    "deadline_marks",
];

/// The JSON columns that name courses, modules or materials by id.
const JSON_WITH_IDS: [(&str, &str); 9] = [
    ("courses", "calendar_sources"),
    ("course_calendars", "checks_json"),
    ("course_calendars", "evidence_json"),
    ("course_calendars", "manifest_json"),
    ("course_tombstones", "settings_json"),
    ("generations", "output_json"),
    ("generations", "summary_json"),
    ("study_plans", "plan_json"),
    ("settings", "value"),
];

impl Store {
    /// Whether the student set anything for the course that isn't its default: what a removal
    /// remembers (`CourseSettings::customised`, so not that a sync turned AI access off), hidden,
    /// the answer to a removal suggestion, a calendar accepted or turned down, the files chosen
    /// for the calendar. An AI's calendar proposal that waits counts too: the student paid for the
    /// reading, while the scan finds its own again. What has no effect any more doesn't count:
    /// "I'm still taking this" and "not now" until a day before `today`, and the calendar the
    /// upgrade made of dates from 0.1 (the dates count themselves, and clearing them leaves that
    /// calendar behind). `NotFound` for an unknown course.
    pub fn has_student_settings(&self, course_id: &str, today: NaiveDate) -> Result<bool> {
        let mut settings = self.course_settings(course_id)?;
        settings.keep_current_until = settings.keep_current_until.filter(|until| *until >= today);
        if settings.calendar_fingerprint.as_deref() == Some(LEGACY_FINGERPRINT) {
            settings.calendar = None;
        }
        if settings.hidden || settings.customised() {
            return Ok(true);
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM courses WHERE id = ?1
                            AND (removal_snoozed_until >= ?2 OR calendar_sources IS NOT NULL))
                 OR EXISTS (SELECT 1 FROM course_calendars WHERE course_id = ?1
                            AND (state IN ('accepted', 'dismissed') AND fingerprint <> ?3
                                 OR state = 'proposed' AND origin IN ('ai', 'ai_app')))",
            params![
                course_id,
                super::opt_date_text(Some(today)),
                LEGACY_FINGERPRINT
            ],
            |row| row.get(0),
        )?)
    }

    /// The SHA-256 of each file of the course that was read, without empty ones.
    pub fn course_file_hashes(&self, course_id: &str) -> Result<BTreeSet<String>> {
        Ok(self
            .query_list(
                "SELECT DISTINCT content_hash FROM materials
                 WHERE course_id = ?1 AND content_hash IS NOT NULL AND content_hash <> ?2",
                [course_id, EMPTY_FILE],
                |row| row.get::<_, String>(0),
            )?
            .into_iter()
            .collect())
    }

    /// The ids of the course's files that had this content when they were last read; none for
    /// the content of an empty file.
    pub fn course_files_with(&self, course_id: &str, content_hash: &str) -> Result<Vec<String>> {
        self.query_list(
            "SELECT id FROM materials
             WHERE course_id = ?1 AND content_hash = ?2 AND content_hash <> ?3",
            [course_id, content_hash, EMPTY_FILE],
            |row| row.get(0),
        )
    }

    /// `REMEMBERED_FILES_KEY`, of every folder source.
    pub fn file_record(&self, key: &str) -> Result<FileRecord> {
        Ok(self.setting_or_absent(key)?.unwrap_or_default())
    }

    /// Store a `file_record` again (nothing is written when it didn't change).
    pub fn set_file_record(&self, key: &str, record: &FileRecord) -> Result<()> {
        if *record == self.file_record(key)? {
            Ok(())
        } else if record.is_empty() {
            self.remove_setting(key)
        } else {
            self.set_setting(key, record)
        }
    }

    /// Drop the courses `gone` picks from a `file_record`.
    pub fn forget_files(&self, key: &str, gone: impl Fn(&str) -> bool) -> Result<()> {
        let mut record = self.file_record(key)?;
        record.retain(|course_id, _| !gone(course_id));
        self.set_file_record(key, &record)
    }

    /// Drop the courses `gone` picks from what folder syncs recorded (purged, or their source
    /// removed).
    pub fn forget_file_records(&self, gone: impl Fn(&str) -> bool) -> Result<()> {
        self.forget_files(REMEMBERED_FILES_KEY, &gone)?;
        let mut closed_text = self.closed_text_record()?;
        closed_text.retain(|course_id, _| !gone(course_id));
        self.set_closed_text_record(&closed_text)
    }

    /// Give a course a new id, for a folder with a new name: everything the student set stays
    /// with it, and what refers to it (events, calendars, generated items, the study plan,
    /// records in settings) follows. `prefixes` are the old and new start of the ids of its
    /// modules and materials, and of the addresses of its files; their rows go, and the sync reads
    /// them again under the new ids.
    /// `NotFound` for an unknown course; the new id must be free.
    pub fn change_course_id(
        &self,
        old: &str,
        new: &str,
        external_id: &str,
        prefixes: &[(String, String)],
    ) -> Result<()> {
        self.atomic(|| {
            // The rows that point to the course change after it: checked at the commit.
            self.conn.execute_batch("PRAGMA defer_foreign_keys = ON;")?;
            // (A file can have moved inside the folder too.)
            self.keep_removals_by_content(old, "[]")?;
            self.conn
                .execute("DELETE FROM materials WHERE course_id = ?1", [old])?;
            self.conn
                .execute("DELETE FROM modules WHERE course_id = ?1", [old])?;
            let changed = self.conn.execute(
                "UPDATE courses SET id = ?2, external_id = ?3 WHERE id = ?1",
                params![old, new, external_id],
            )?;
            super::expect_changed(changed, "course", old)?;
            for table in FOLLOWING_TABLES {
                self.conn.execute(
                    &format!("UPDATE {table} SET course_id = ?2 WHERE course_id = ?1"),
                    [old, new],
                )?;
            }
            let renamed = |id: &str| -> Option<String> {
                if id == old {
                    return Some(new.to_string());
                }
                prefixes
                    .iter()
                    .find_map(|(from, to)| Some(format!("{to}{}", id.strip_prefix(from)?)))
            };
            for (table, column) in JSON_WITH_IDS {
                self.rewrite_json_ids(table, column, &renamed)?;
            }
            Ok(())
        })
    }

    /// Replace the ids `renamed` knows in every value of a JSON column (whole strings and
    /// object keys, never a part of a text). JSON that can't be read stays as it is.
    fn rewrite_json_ids(
        &self,
        table: &str,
        column: &str,
        renamed: &impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        let rows: Vec<(i64, String)> = self.query_list(
            &format!("SELECT rowid, {column} FROM {table} WHERE {column} IS NOT NULL"),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        for (rowid, text) in rows {
            let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if rename_ids(&mut value, renamed) {
                self.conn.execute(
                    &format!("UPDATE {table} SET {column} = ?2 WHERE rowid = ?1"),
                    params![rowid, value.to_string()],
                )?;
            }
        }
        Ok(())
    }
}

/// Whether anything in `value` changed.
fn rename_ids(value: &mut Value, renamed: &impl Fn(&str) -> Option<String>) -> bool {
    match value {
        Value::String(text) => match renamed(text) {
            Some(new) => {
                *text = new;
                true
            }
            None => false,
        },
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| rename_ids(item, renamed) | changed),
        Value::Object(fields) => {
            let mut changed = false;
            *fields = std::mem::take(fields)
                .into_iter()
                .map(|(key, mut field)| {
                    changed |= rename_ids(&mut field, renamed);
                    let new_key = renamed(&key);
                    changed |= new_key.is_some();
                    (new_key.unwrap_or(key), field)
                })
                .collect();
            changed
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_of_an_empty_file() {
        assert_eq!(crate::ingest::sha256_hex(b""), EMPTY_FILE);
    }

    /// A new table with a `course_id`, or a new reference to `courses(id)`, must be thought of
    /// here.
    #[test]
    fn every_table_with_a_course_id_is_known() {
        let store = Store::open_in_memory().unwrap();
        let tables: Vec<String> = store
            .query_list(
                "SELECT DISTINCT t.name FROM sqlite_master t, pragma_table_info(t.name) c
                 WHERE t.type = 'table' AND c.name LIKE '%course_id%'
                 UNION
                 SELECT DISTINCT t.name FROM sqlite_master t, pragma_foreign_key_list(t.name) f
                 WHERE t.type = 'table' AND f.\"table\" = 'courses'
                 ORDER BY 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let mut known: Vec<&str> = FOLLOWING_TABLES.to_vec();
        known.extend(["modules", "materials", "course_tombstones"]);
        known.sort_unstable();
        assert_eq!(tables, known);
        let json: Vec<(String, String)> = store
            .query_list(
                "SELECT t.name, c.name FROM sqlite_master t, pragma_table_info(t.name) c
                 WHERE t.type = 'table' AND c.name LIKE '%\\_json' ESCAPE '\\'
                 ORDER BY 1, 2",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        // These hold no ids: dates and labels, a source's config, a probe, AI labels.
        let without_ids = [
            ("course_calendars", "calendar_json"),
            ("model_providers", "last_probe_json"),
            ("sources", "config_json"),
            ("study_plans", "ai_label_json"),
        ];
        for (table, column) in &json {
            let cell = (table.as_str(), column.as_str());
            assert!(
                JSON_WITH_IDS.contains(&cell) != without_ids.contains(&cell),
                "{cell:?}: does it hold course, module or material ids?"
            );
        }
    }

    #[test]
    fn only_whole_ids_are_renamed() {
        let renamed = |id: &str| match id {
            "a/course/Old" => Some("a/course/New".to_string()),
            _ => id
                .strip_prefix("a/file/Old/")
                .map(|rest| format!("a/file/New/{rest}")),
        };
        let mut value = serde_json::json!({
            "a/course/Old": "a/course/Old",
            "list": ["a/file/Old/x.pdf", "a/file/Older/x.pdf", 3, null],
            "text": "see a/course/Old",
        });
        assert!(rename_ids(&mut value, &renamed));
        assert_eq!(
            value,
            serde_json::json!({
                "a/course/New": "a/course/New",
                "list": ["a/file/New/x.pdf", "a/file/Older/x.pdf", 3, null],
                "text": "see a/course/Old",
            })
        );
        assert!(!rename_ids(&mut value, &renamed));
    }
}
