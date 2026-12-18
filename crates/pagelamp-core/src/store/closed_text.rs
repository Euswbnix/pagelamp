//! What a folder sync keeps of text the AI app may not read ("closed" text) in the courses it
//! turned up in (calendar design §5.1; used by `pagelamp_local::sync_folder`).
//!
//! A sync that finds files of a closed course in another one turns AI access off there. That is
//! not a choice of the student's, so it is recorded as what it is: for which course it was done.
//! Such a course counts as closed for that text alone, not for all its files; the app can say why
//! it is closed; and once the student turns AI access on again, that stands.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::{REMEMBERED_FILES_KEY, Store, expect_changed};
use crate::Result;
use crate::model::{AiMaterialsState, Course};

/// Settings key (`ClosedTextRecord`).
pub const CLOSED_TEXT_KEY: &str = "folder.closed_text";

/// By course id. An entry goes with its course.
pub type ClosedTextRecord = BTreeMap<String, ClosedText>;

/// Closed text in one course of a folder source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClosedText {
    /// Files (SHA-256) a closed course has too. They close nothing while it has them: a handout
    /// can belong to both.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub copies: BTreeSet<String>,
    /// The closed courses (id, its folder's name then) for whose files a sync turned AI access
    /// off here. It stays off for that reason until the student sets it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub closed_for: BTreeMap<String, String>,
    /// Which files (SHA-256) those are, once the course they are from is gone. Until then that
    /// one knows them. They stay closed text when the student closes this course too.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub files: BTreeSet<String>,
    /// Closed courses (by id) whose files the student lets the AI app read here: AI access was
    /// turned on again after a sync had turned it off for them. They never close this course
    /// again.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub allowed: BTreeSet<String>,
}

impl ClosedText {
    /// AI access is off because a sync turned it off, not the student.
    pub fn closed_by_sync(&self) -> bool {
        !self.closed_for.is_empty()
    }

    /// Whether the student lets the AI app read the text of `course` (whose entry this is), as far
    /// as policy and AI access say: it can, or only a sync keeps it out.
    pub fn student_shares(&self, course: &Course) -> bool {
        match course.ai_materials() {
            AiMaterialsState::Readable => true,
            AiMaterialsState::WithheldByPolicy => false,
            AiMaterialsState::TurnedOff => self.closed_by_sync(),
        }
    }

    fn is_empty(&self) -> bool {
        self.copies.is_empty()
            && self.closed_for.is_empty()
            && self.files.is_empty()
            && self.allowed.is_empty()
    }
}

impl Store {
    /// The record of every folder source.
    pub fn closed_text_record(&self) -> Result<ClosedTextRecord> {
        Ok(self.setting_or_absent(CLOSED_TEXT_KEY)?.unwrap_or_default())
    }

    /// Store the record again (nothing is written when it didn't change).
    pub fn set_closed_text_record(&self, record: &ClosedTextRecord) -> Result<()> {
        let mut record = record.clone();
        record.retain(|_, text| !text.is_empty());
        if record == self.closed_text_record()? {
            Ok(())
        } else if record.is_empty() {
            self.remove_setting(CLOSED_TEXT_KEY)
        } else {
            self.set_setting(CLOSED_TEXT_KEY, &record)
        }
    }

    /// What is recorded for one course.
    pub fn closed_text(&self, course_id: &str) -> Result<ClosedText> {
        Ok(self
            .closed_text_record()?
            .remove(course_id)
            .unwrap_or_default())
    }

    pub(super) fn change_closed_text(
        &self,
        course_id: &str,
        change: impl FnOnce(&mut ClosedText),
    ) -> Result<()> {
        let mut record = self.closed_text_record()?;
        change(record.entry(course_id.to_string()).or_default());
        self.set_closed_text_record(&record)
    }

    /// `ClosedText::student_shares`, as the database says now.
    pub fn student_shares(&self, course: &Course) -> Result<bool> {
        Ok(course.ai_materials().is_readable()
            || self.closed_text(&course.id)?.student_shares(course))
    }

    /// Turn AI access off for a course that holds files of `closers` (closed courses, id → name),
    /// and record for which. Not for those the student has already allowed here, and not where
    /// the student keeps the AI app out anyway. If this call turned it off, the names of those
    /// it did so for.
    pub fn close_for_text_of(
        &self,
        course_id: &str,
        closers: &BTreeMap<&str, &str>,
    ) -> Result<Vec<String>> {
        let course = self
            .get_course(course_id)?
            .ok_or_else(|| crate::Error::NotFound(format!("course '{course_id}'")))?;
        let mut text = self.closed_text(course_id)?;
        if !text.student_shares(&course) {
            return Ok(Vec::new());
        }
        for (id, name) in closers {
            if !text.allowed.contains(*id) {
                text.closed_for.insert(id.to_string(), name.to_string());
            }
        }
        if !text.closed_by_sync() {
            return Ok(Vec::new());
        }
        let names = text.closed_for.values().filter(|_| course.ai_access);
        let names = names.cloned().collect();
        self.write_ai_access(course_id, false)?;
        self.change_closed_text(course_id, |now| *now = text)?;
        Ok(names)
    }

    /// Files of this course that a closed course has too.
    pub fn add_closed_copies(&self, course_id: &str, copies: BTreeSet<String>) -> Result<()> {
        if copies.is_empty() {
            return Ok(());
        }
        self.change_closed_text(course_id, |text| text.copies.extend(copies))
    }

    /// The names of the courses for whose files a sync turned AI access off in `course`: as they
    /// are called now, or as they were when they are gone. Empty when it isn't off for that.
    pub(crate) fn closed_for_names(
        &self,
        course: &Course,
        record: &ClosedTextRecord,
    ) -> Result<Vec<String>> {
        let Some(text) = record.get(&course.id).filter(|_| !course.ai_access) else {
            return Ok(Vec::new());
        };
        text.closed_for
            .iter()
            .map(|(id, name)| {
                let now = self.get_course(id)?.map(|closer| closer.name);
                Ok(now.unwrap_or_else(|| name.clone()))
            })
            .collect()
    }

    /// What the AI app may read of the course, without any effect on the records.
    pub(super) fn write_ai_access(&self, course_id: &str, allowed: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE courses SET ai_access = ?2 WHERE id = ?1",
            params![course_id, allowed],
        )?;
        expect_changed(changed, "course", course_id)
    }

    /// Before a closed course goes: which of its files (`closed`) are in the courses a sync
    /// closed for it. From then on those courses know that this text is closed.
    pub fn hand_over_closed_text(&self, course_id: &str, closed: &BTreeSet<String>) -> Result<()> {
        let mut record = self.closed_text_record()?;
        for (id, text) in &mut record {
            if text.closed_for.contains_key(course_id) {
                let here = self.course_contents(id)?;
                text.files.extend(here.intersection(closed).cloned());
            }
        }
        self.set_closed_text_record(&record)
    }

    /// What the course's files contain (SHA-256), with what is remembered of it and the closed
    /// text of a course that is gone (`ClosedText::files`).
    pub(super) fn course_contents(&self, course_id: &str) -> Result<BTreeSet<String>> {
        let mut files = self.course_file_hashes(course_id)?;
        let remembered = self.file_record(REMEMBERED_FILES_KEY)?.remove(course_id);
        files.extend(remembered.into_iter().flatten());
        files.extend(self.closed_text(course_id)?.files);
        Ok(files)
    }
}
