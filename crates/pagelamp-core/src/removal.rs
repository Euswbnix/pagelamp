//! Removing a course from PageLamp, in two stages (docs/design/v0.3-course-calendar.md §8.3–
//! §8.5): the plain data a tombstone keeps. The store methods are in `store::tombstones`, the
//! facade in `pagelamp_app::course::removal`.
//!
//! - Stage 1 hides the course and writes a `pending` tombstone: nothing is deleted, and undo
//!   puts everything back.
//! - Stage 2 (after 7 days, or "Delete now") deletes the course's local data; the tombstone
//!   stays `purged`, with the name and the student's settings, so a sync doesn't add the
//!   course back and a restore can put the settings back.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ai::MaterialSharing;
use crate::calendar::CourseCalendar;
use crate::model::{AiPolicy, Timestamp};
use crate::term::CalendarOrigin;

/// Days between stage 1 and the purge.
pub const PURGE_AFTER_DAYS: i64 = 7;

/// Why a course was removed (display only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemovalReason {
    Ended,
    Inactive,
    NotMine,
    Other,
}

impl RemovalReason {
    pub const ALL: [RemovalReason; 4] = [
        RemovalReason::Ended,
        RemovalReason::Inactive,
        RemovalReason::NotMine,
        RemovalReason::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RemovalReason::Ended => "ended",
            RemovalReason::Inactive => "inactive",
            RemovalReason::NotMine => "not_mine",
            RemovalReason::Other => "other",
        }
    }
}

/// Where a removed course is in the two stages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TombstoneState {
    /// Removed; local data kept until `purge_after` (undo possible).
    Pending,
    /// Local data deleted; the name stays so sync doesn't add it back.
    Purged,
    /// Being synced back after a purge.
    Restoring,
}

impl TombstoneState {
    pub const ALL: [TombstoneState; 3] = [
        TombstoneState::Pending,
        TombstoneState::Purged,
        TombstoneState::Restoring,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TombstoneState::Pending => "pending",
            TombstoneState::Purged => "purged",
            TombstoneState::Restoring => "restoring",
        }
    }

    /// Whether a sync leaves the course out (a restore syncs it back).
    pub fn skipped_by_sync(self) -> bool {
        self != TombstoneState::Restoring
    }
}

/// The student's own settings of a course, kept with its tombstone (`settings_json`) so a
/// restore can put them back. No material text: the calendar keeps its dates only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CourseSettings {
    pub ai_policy: Option<AiPolicy>,
    pub ai_policy_note: Option<String>,
    pub ai_access: Option<bool>,
    /// For a folder course whose AI access a sync turned off, not the student: for the files of
    /// which courses (id, name). And the courses whose files the student lets the AI app read in
    /// it. (`store::ClosedText`)
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub ai_access_off_for: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub ai_access_allowed_for: BTreeSet<String>,
    pub material_sharing: Option<MaterialSharing>,
    /// Hidden before the removal (undo puts it back).
    pub hidden: bool,
    pub user_term_start: Option<NaiveDate>,
    pub user_term_end: Option<NaiveDate>,
    /// Those dates were confirmed (`CONFIRMED_DATES_KEY`, which a purge clears for the
    /// course): a restore confirms them again, so they don't come back as unchecked 0.1 dates.
    pub dates_confirmed: bool,
    pub keep_current_until: Option<NaiveDate>,
    /// The calendar in force, without labels or topics (material text).
    pub calendar: Option<CourseCalendar>,
    /// PageLamp doubted that calendar (`CalendarInForce::in_doubt`): the restored one counts
    /// weeks at Medium too.
    pub calendar_in_doubt: bool,
    /// The student had saved it (`CalendarInForce::saved`).
    pub calendar_saved: bool,
    /// Where that calendar came from and its fingerprint, so a restore brings back the same
    /// kind of calendar: a 0.1 calendar the student never checked stays one (`legacy`). A
    /// record written before these were kept has `None`: it comes back as `restored`.
    pub calendar_origin: Option<CalendarOrigin>,
    pub calendar_fingerprint: Option<String>,
    /// The materials the student added to or removed from its syllabus readings, as stored
    /// (`courses.calendar_sources`: their ids with true or false, and the content hashes of
    /// removed ones that are gone). Kept as text, so choices that can't be read stay that way
    /// instead of turning into "nothing removed".
    pub calendar_sources: Option<String>,
    /// Canvas listed the course as restricted by date, when it was removed or at a sync since
    /// then: a sync can't bring it back (a restore says so).
    pub access_restricted: bool,
}

impl CourseSettings {
    /// The settings a tombstone's `settings_json` holds, field by field: one that can't be read
    /// (damaged, or written by another version) doesn't cost the others. Where what is lost may
    /// have kept AI out, the course comes back with AI out until the student says otherwise: AI
    /// access off, or no calendar source read.
    pub fn read(text: &str) -> CourseSettings {
        type Fields = serde_json::Map<String, serde_json::Value>;
        let stored: Option<Fields> = serde_json::from_str(text).ok();
        let nothing_readable = stored.is_none();
        let (readable, lost_fields): (Fields, Fields) =
            stored.unwrap_or_default().into_iter().partition(|field| {
                let alone = Fields::from_iter([(field.0.clone(), field.1.clone())]);
                serde_json::from_value::<CourseSettings>(alone.into()).is_ok()
            });
        let mut settings: CourseSettings =
            serde_json::from_value(readable.into()).unwrap_or_default();
        let lost = |name: &str| nothing_readable || lost_fields.contains_key(name);
        // Every record has these three.
        let told = settings.ai_policy.is_some()
            && settings.ai_access.is_some()
            && settings.material_sharing.is_some();
        if !told || lost("hidden") {
            settings.ai_access = Some(false);
        }
        if lost("calendar_sources") {
            // No JSON: `CandidateSignals::choices_unreadable`.
            settings.calendar_sources = Some(String::new());
        }
        if nothing_readable || !lost_fields.is_empty() {
            tracing::warn!(
                fields = ?lost_fields.keys().collect::<Vec<_>>(),
                "a removed course's record can't be read in full"
            );
        }
        settings
    }

    /// The student turned AI access off (not a sync).
    pub fn student_turned_ai_off(&self) -> bool {
        self.ai_access == Some(false) && self.ai_access_off_for.is_empty()
    }

    /// The student kept the AI app from reading the course.
    pub fn closed_by_student(&self) -> bool {
        self.hidden || self.ai_policy == Some(AiPolicy::Prohibited) || self.student_turned_ai_off()
    }

    /// Whether the student changed anything from the defaults ("has custom settings").
    pub fn customised(&self) -> bool {
        self.ai_policy.is_some_and(|p| p != AiPolicy::Unknown)
            || self.ai_policy_note.is_some()
            || self.student_turned_ai_off()
            || !self.ai_access_allowed_for.is_empty()
            || self
                .material_sharing
                .is_some_and(|s| s != MaterialSharing::Unanswered)
            || self.user_term_start.is_some()
            || self.user_term_end.is_some()
            || self.keep_current_until.is_some()
            || self.calendar.is_some()
            || self.calendar_sources.is_some()
    }
}

/// Settings key prefix, with a course's id after it: the folders of downloads a purge is setting
/// aside for the student to keep (`Vec<SetAside>`). Written before the first rename and gone
/// with the purge (or an undo), so a quit in between loses nothing: an undo puts the folders
/// back, the next purge goes on from there. With a source's id after it: the folders that its
/// removal keeps, which get their names back when a quit stopped it.
pub const SET_ASIDE_PREFIX: &str = "removal.set_aside:";

/// A folder of downloads and the name it gets when its files are kept. Both are names of direct
/// children of the data folder's `files/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAside {
    pub from: String,
    pub to: String,
}

/// Settings key: a purge asked for the pre-update backup to go, and it isn't gone yet.
pub const BACKUP_DELETION_KEY: &str = "removal.delete_backup";

/// Set (`true`) by the transaction that deletes a source, a course's data or all AI data, until
/// the database file is rewritten without what was deleted (`Store::checkpoint_after_purge`). After a quit in
/// between or a failure the next sync does it, or without any source, the next launch.
pub const REWRITE_DUE_KEY: &str = "removal.rewrite_due";

/// The pre-update backup is to be deleted, tried again until it is (`BACKUP_DELETION_KEY`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupDeletion {
    /// When the data of the course was purged, or the time of the backup there was then if that is
    /// later (the clock was ahead). One made after it (by another update) isn't the one the
    /// student meant: it stays.
    pub requested_at: Timestamp,
    /// The last try failed.
    #[serde(default)]
    pub failed: bool,
}

/// `calendar` without its material text (break labels, week topics).
pub fn dates_only(mut calendar: CourseCalendar) -> CourseCalendar {
    for item in &mut calendar.breaks {
        item.label.clear();
    }
    for week in &mut calendar.weeks {
        week.topic = None;
    }
    calendar
}

/// A removed course (`course_tombstones`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tombstone {
    pub source_id: String,
    pub external_id: String,
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub reason: RemovalReason,
    pub state: TombstoneState,
    pub removed_at: Timestamp,
    pub purge_after: Option<Timestamp>,
    pub purged_at: Option<Timestamp>,
    /// "Keep downloaded files": the purge gives them a folder of their own, whose name ends in
    /// "(kept)".
    pub keep_files: bool,
    /// The downloaded files still wait for the Trash: set with the purge itself and cleared
    /// only once every folder is handled, so a quit or a failed move is retried later.
    pub files_pending: bool,
    /// "Also delete the pre-update backup": done with the purge (stage 2), never at stage 1.
    pub delete_backup: bool,
    pub settings: CourseSettings,
}
