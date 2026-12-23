//! Removing finished courses in two stages (docs/design/v0.3-course-calendar.md §8.3–§8.7).
//!
//! - `removal_preview`: what the dialog shows per course, and the pre-update backup;
//! - `remove_courses` (stage 1, under `sync.lock`): hidden at once, a `pending` tombstone,
//!   purged after 7 days or at once with `purge_now`;
//! - `purge_removed_courses` (stage 2, under `sync.lock`; due purges also run at each sync's
//!   start): the database first (marked `files_pending` in the same transaction), then the
//!   course's downloaded Canvas files to the Trash (never files in the student's own folders;
//!   a failed move or a quit is retried, never deleted permanently unless the student asks),
//!   or, where the student keeps them, into a folder of their own first (`course::downloads`),
//!   and the pre-update backup if the student chose so (tried until it is gone);
//! - `removed_courses`, `restore_course` (undo while pending; after a purge, the course is
//!   synced back and gets its settings back; a restore a quit interrupted is settled at the
//!   next sync or launch), `forget_removed_course`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Utc};
use pagelamp_core::model::{
    CourseLifecycle, LifecycleState, Material, MaterialKind, MigrationBackupOutcome,
    SourceErrorKind, SourceKind, Timestamp,
};
use pagelamp_core::paths;
use pagelamp_core::removal::{REWRITE_DUE_KEY, Tombstone};
pub use pagelamp_core::removal::{RemovalReason, TombstoneState};
use pagelamp_core::store::Store;
use pagelamp_core::views::{self, AsOf};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::downloads::{self, step};
use crate::activity::ActivityKind;
use crate::trash::FileTrash;
use crate::{App, AppError, AppErrorKind, Result, SyncEvent, SyncRequest};

/// What a later sync can't bring back once a course is purged (§8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LostAfterPurge {
    /// Announcements older than the sync window (365 days).
    OldAnnouncements,
    /// Files the course may lock after it ends.
    LockedFiles,
    /// The LMS no longer lists the course, or restricts it by date: it can't be synced again at all.
    WholeCourse,
    /// Downloading the files again counts as viewing them in the LMS.
    RedownloadCountsAsViewing,
}

/// The pre-update backup (`pagelamp.db.v<N>.bak`) still holds the course's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupInfo {
    pub age_days: u32,
    /// "Also delete the pre-update backup" is ticked by default when it is 14+ days old.
    pub delete_by_default: bool,
    /// `backup_old` (safe to delete) or `backup_recent` (the way back from a bad update).
    pub reason_code: String,
}

/// One course in the removal dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemovalPreviewItem {
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub source_kind: SourceKind,
    pub lifecycle: CourseLifecycle,
    pub materials: u32,
    /// The files in the course's folders of downloads, which go to the Trash (or are kept): all
    /// that are on disk there, so also the student's own, and copies of files that Canvas no
    /// longer lists. Not those that stay where they are: in a folder that another source's
    /// course uses too, or behind a link the student put in place of the folder.
    pub downloaded_files: u32,
    pub downloaded_bytes: u64,
    /// Names of those folders in which something couldn't be read, so that there may be more files:
    /// the count says "at least". They go or are kept whole all the same. `files` when the folder of
    /// all downloads can't be read (it may be on a disk that isn't connected): the course can be
    /// removed, and its data is deleted once that folder can be read again.
    pub uncounted_folders: Vec<String>,
    /// Names of the course's folders that stay where they are, as long as another source's course
    /// uses them. Their files aren't in the count above. (A removed course that keeps its files
    /// counts too. Any other one counts as going: a folder it shares is in the count above, and
    /// goes when the data of both is deleted.)
    pub shared_folders: Vec<String>,
    /// The course's own deadlines. A calendar feed's events aren't deleted with it.
    pub deadlines: u32,
    pub generated_items: u32,
    /// The student changed the course's settings (AI policy, access, dates…).
    pub custom_settings: bool,
    /// A folder course: its files are never touched.
    pub own_folder_untouched: bool,
    /// The LMS no longer lists the course, or restricts it by date, so it can't be synced again.
    pub cannot_sync_again: bool,
    pub lost_after_purge: Vec<LostAfterPurge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemovalPreview {
    pub items: Vec<RemovalPreviewItem>,
    pub backup: Option<BackupInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemoveOptions {
    /// None: from each course's lifecycle (Ended → ended, Inactive → inactive, else other).
    pub reason: Option<RemovalReason>,
    pub keep_downloaded_files: bool,
    /// Delete at once instead of in 7 days (no undo).
    pub purge_now: bool,
    /// Delete the pre-update backup with the purge (at once with `purge_now`); an undo keeps it.
    pub delete_pre_update_backup: bool,
}

/// A course in "Removed courses".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemovedCourse {
    /// What `restore_course` / `forget_removed_course` take.
    pub removed_id: String,
    pub source_id: String,
    pub source_kind: SourceKind,
    pub external_id: String,
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    pub reason: RemovalReason,
    pub state: TombstoneState,
    pub removed_at: Timestamp,
    /// When the local data will be deleted (pending only).
    pub purge_after: Option<Timestamp>,
    pub purged_at: Option<Timestamp>,
    /// Whole days until the purge ("deleted in 3 days"); None once purged.
    pub purge_in_days: Option<u32>,
    pub keep_files: bool,
    /// Moving the downloaded files to the Trash failed; retried later.
    pub files_pending: bool,
}

/// What a purge would do (`purge_targets`), for a shell to show before it asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurgeTargets {
    /// Removals whose local data goes now, and purged courses whose downloaded files go to the
    /// Trash (or, with `keep_files`, are set aside).
    pub courses: Vec<RemovedCourse>,
    /// One of the removals asked for the pre-update backup to go with it (`--delete-backup`).
    pub deletes_backup: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemovalReport {
    pub removed: Vec<RemovedCourse>,
    pub purged_now: bool,
    /// As in `PurgeReport`: removed, but their data isn't deleted yet (`purge_now`).
    pub not_set_aside: Vec<String>,
    pub failed: Vec<String>,
    /// The pre-update backup was deleted now (`purge_now`; otherwise it goes with the purge).
    pub backup_deleted: bool,
    /// Deleting the pre-update backup failed (the courses are removed all the same). It is tried
    /// again at each sync.
    pub backup_failed: bool,
}

/// Why a purged course didn't come back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestoreFailure {
    /// The LMS no longer lists the course.
    NotListed,
    /// The LMS restricts the course by date.
    AccessRestricted,
    Offline,
    /// Its downloaded files couldn't be moved (one may be open), so the course wasn't restored.
    /// An undo has to give a kept folder its name back; a restore has to clear away what is
    /// still in the course's folder, which the course's next downloads go to.
    FilesNotMoved,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestoreOutcome {
    pub restored: bool,
    pub course_id: Option<String>,
    /// What the sync that was to bring the course back said, like `SourceSyncResult::warnings`:
    /// no later sync says it again. (For a folder it is about every course in it.)
    pub warnings: Vec<String>,
    pub failure: Option<RestoreFailure>,
    /// Files of the course were still in its folder (they waited for the Trash, which failed
    /// again, or the student had put them back from there). They are kept in the data folder, in
    /// a folder whose name ends in "(kept)".
    pub files_kept: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PurgeReport {
    /// `removed_id`s purged now.
    pub purged: Vec<String>,
    /// `removed_id`s whose files couldn't be moved to the Trash, or not all of them (kept; tried
    /// again at each sync).
    pub files_pending: Vec<String>,
    /// `removed_id`s not purged: the files to keep couldn't be set aside (one may be open).
    /// Tried again at each sync, like `failed`.
    pub not_set_aside: Vec<String>,
    /// `removed_id`s not purged because of another error (the database is busy or the disk is
    /// full, say).
    pub failed: Vec<String>,
    /// `removed_id`s whose files the Trash didn't take, deleted for good (`permanent_if_no_trash`).
    pub deleted_permanently: Vec<String>,
    /// `removed_id`s whose data was deleted before and whose files, which waited for the Trash, are
    /// there now (also with `permanent_if_no_trash`: the Trash comes first).
    pub moved_to_trash: Vec<String>,
    /// A purged course asked for the pre-update backup to go, and it did.
    pub backup_deleted: bool,
    /// Deleting the pre-update backup failed (the purge went ahead). Tried again at each start and
    /// each sync.
    pub backup_failed: bool,
}

/// The warning of a sync that tried again to delete the pre-update backup.
const BACKUP_NOT_DELETED: &str = "The pre-update backup you asked to delete with a removed course \
     couldn't be deleted. It is still in the data folder; the next sync tries again.";

/// A pre-update backup this old or older is deleted by default with a removal.
pub const BACKUP_DELETE_BY_DEFAULT_DAYS: i64 = 14;

impl App {
    /// What removing `courses` would take and keep (the removal dialog), plus the pre-update
    /// backup that still holds their text.
    pub fn removal_preview(&self, courses: Vec<String>) -> Result<RemovalPreview> {
        let store = self.read_store()?;
        let at = AsOf::now_local();
        let summaries = views::list_courses(&store, true, at)?;
        let files_dir = paths::files_dir_in(self.data_dir());
        let owners = downloads::Owners::read(&store, &files_dir)?;
        // A folder that only courses to be removed use goes with the last of them, so one of them
        // has to say so. A folder source's course takes no folder along: where it goes together
        // with the Canvas course, that one goes first (`purge_locked`), and the folder stays.
        let mut going = HashSet::new();
        for reference in &courses {
            let course = store.resolve_course_with(reference, true)?;
            if self.source(&course.source_id)?.kind == SourceKind::Canvas {
                going.insert(course.id);
            }
        }
        let pending = store.tombstones()?.into_iter();
        going.extend(
            pending
                .filter(|t| t.state == TombstoneState::Pending && !t.keep_files)
                .map(|t| t.course_id),
        );
        let mut counted = HashSet::new();
        let mut items = Vec::new();
        for reference in &courses {
            let course = store.resolve_course_with(reference, true)?;
            let summary = summaries
                .iter()
                .find(|s| s.course.id == course.id)
                .ok_or_else(|| AppError::new(AppErrorKind::NotFound, "course not found"))?;
            let source = self.source(&course.source_id)?;
            let materials = store.list_materials(&course.id)?;
            let found = match source.kind {
                SourceKind::Canvas => owners.downloads_of(
                    &files_dir,
                    &course.id,
                    course.code.as_deref(),
                    &course.external_id,
                    &going,
                ),
                SourceKind::Folder | SourceKind::Ical => Ok(Default::default()),
            };
            // No answer about its folders doesn't hold the courses up: removing one reads none of
            // them, and its purge waits until `files/` can be read.
            let unread = found.is_err();
            let mut found = found.unwrap_or_default();
            found
                .folders
                .retain(|folder| counted.insert(folder.clone()));
            let mut count = found.count();
            if unread {
                count
                    .uncounted
                    .extend(downloads::names(std::slice::from_ref(&files_dir)));
            }
            let deadlines = store
                .list_events(
                    DateTime::<Utc>::MIN_UTC,
                    DateTime::<Utc>::MAX_UTC,
                    Some(&course.id),
                )?
                .iter()
                .filter(|event| event.source_id == course.source_id)
                .count();
            let restricted = store
                .course_term_data(&course.id)?
                .and_then(|data| data.lms.access_restricted)
                == Some(true);
            // A restore syncs from the LMS's list of courses, as far as the last sync knows it.
            let cannot_sync_again =
                source.kind == SourceKind::Canvas && (restricted || !course.enrollment_active);
            let lost_after_purge = match source.kind {
                SourceKind::Canvas => {
                    let mut lost = vec![
                        LostAfterPurge::OldAnnouncements,
                        LostAfterPurge::LockedFiles,
                    ];
                    if cannot_sync_again {
                        lost.push(LostAfterPurge::WholeCourse);
                    }
                    // (Also files behind a link or in a folder that stays: they come back as not
                    // downloaded.)
                    let downloaded =
                        |m: &Material| m.kind == MaterialKind::File && m.local_path.is_some();
                    if materials.iter().any(downloaded) {
                        lost.push(LostAfterPurge::RedownloadCountsAsViewing);
                    }
                    lost
                }
                // Read again from the student's own files.
                SourceKind::Folder | SourceKind::Ical => Vec::new(),
            };
            items.push(RemovalPreviewItem {
                course_id: course.id.clone(),
                code: course.code.clone(),
                name: course.name.clone(),
                source_kind: source.kind,
                lifecycle: summary.lifecycle.clone(),
                materials: u32::try_from(materials.len()).unwrap_or(u32::MAX),
                downloaded_files: count.files,
                downloaded_bytes: count.bytes,
                uncounted_folders: count.uncounted,
                shared_folders: downloads::names(&found.shared),
                deadlines: u32::try_from(deadlines).unwrap_or(u32::MAX),
                generated_items: store.course_generation_count(&course.id)?,
                custom_settings: store.course_settings(&course.id)?.customised(),
                own_folder_untouched: source.kind == SourceKind::Folder,
                cannot_sync_again,
                lost_after_purge,
            });
        }
        Ok(RemovalPreview {
            items,
            backup: backup_info(&store, &self.db_path())?,
        })
    }

    /// Stage 1: remove `courses` (hidden at once; their data is deleted after 7 days, or now
    /// with `purge_now`), and this app's model runs that read them stop. `Busy` while a sync
    /// runs; `NotFound` for an unknown or already removed course (nothing is removed then).
    pub async fn remove_courses(
        &self,
        courses: Vec<String>,
        options: RemoveOptions,
    ) -> Result<RemovalReport> {
        let _lock = self.acquire_sync_lock()?;
        // Their names may be in the logs: keep them for the report's pseudonymisation.
        self.remember_course_names();
        let store = self.write_store()?;
        let at = AsOf::now_local();
        let summaries = views::list_courses(&store, true, at)?;
        let resolved = courses
            .iter()
            .map(|c| store.resolve_course_with(c, true))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let kinds = resolved
            .iter()
            .map(|course| Ok(self.source(&course.source_id)?.kind))
            .collect::<Result<Vec<_>>>()?;
        let now = Utc::now();
        let tombstones = store.in_transaction(|store| {
            resolved
                .iter()
                .map(|course| {
                    let reason = options.reason.unwrap_or_else(|| {
                        let state = summaries
                            .iter()
                            .find(|s| s.course.id == course.id)
                            .map(|s| &s.lifecycle)
                            // (A missing folder alone doesn't say that the course is over.)
                            .filter(|l| !l.only_folder_missing())
                            .map(|l| l.state);
                        match state {
                            Some(LifecycleState::Ended) => RemovalReason::Ended,
                            Some(LifecycleState::Inactive) => RemovalReason::Inactive,
                            _ => RemovalReason::Other,
                        }
                    });
                    let tombstone = store.remove_course(
                        &course.id,
                        reason,
                        options.keep_downloaded_files,
                        options.delete_pre_update_backup,
                        now,
                    )?;
                    if options.purge_now {
                        store.make_purge_due(&course.id, now)?;
                    }
                    Ok(tombstone)
                })
                .collect::<pagelamp_core::Result<Vec<_>>>()
        })?;
        step();
        // They are removed now, whatever the purge meets: no error from here on. (The backup is
        // deleted with the purge, never in the undoable stage.)
        // Before the purge: a retry of a run would send a removed course's text again.
        for course in &resolved {
            self.stop_course_runs(&course.id, false);
        }
        let purge = if options.purge_now {
            self.purge_locked(&store, tombstones.clone(), false)
        } else {
            PurgeReport::default()
        };
        let removed = tombstones
            .into_iter()
            .zip(kinds)
            .map(|(t, kind)| {
                let current = store.tombstone(&t.course_id).ok().flatten().unwrap_or(t);
                removed_course(current, kind)
            })
            .collect();
        Ok(RemovalReport {
            removed,
            purged_now: options.purge_now,
            not_set_aside: purge.not_set_aside,
            failed: purge.failed,
            backup_deleted: purge.backup_deleted,
            backup_failed: purge.backup_failed,
        })
    }

    /// "Removed courses": newest removal first.
    pub fn removed_courses(&self) -> Result<Vec<RemovedCourse>> {
        let store = self.read_store()?;
        store
            .tombstones()?
            .into_iter()
            .map(|t| {
                let kind = store
                    .get_source(&t.source_id)?
                    .map_or(SourceKind::Canvas, |source| source.kind);
                Ok(removed_course(t, kind))
            })
            .collect()
    }

    /// Undo a removal that isn't purged yet (everything comes back at once), or bring a purged
    /// course back by syncing its source: its settings and calendar come back, its Canvas
    /// files as not downloaded. What is still in its folder is cleared away first (`free_folder`).
    /// A `restoring` course (a restore a quit interrupted) is settled, or tried again. `Busy`
    /// while a sync runs.
    pub async fn restore_course(&self, removed_id: &str) -> Result<RestoreOutcome> {
        let _lock = self.acquire_sync_lock()?;
        let tombstone = self
            .read_store()?
            .tombstone(removed_id)?
            .ok_or_else(|| no_removed_course(removed_id))?;
        let files_dir = paths::files_dir_in(self.data_dir());
        let not_restored = |failure| RestoreOutcome {
            restored: false,
            course_id: None,
            warnings: Vec::new(),
            failure: Some(failure),
            files_kept: false,
        };
        if tombstone.state == TombstoneState::Pending {
            let store = self.write_store()?;
            // A purge that a quit stopped may have renamed the folders to keep.
            if downloads::put_back(&store, &files_dir, removed_id)?.is_err() {
                return Ok(not_restored(RestoreFailure::FilesNotMoved));
            }
            store.in_transaction(|store| store.undo_removal(removed_id))?;
            relink_events(&store);
            return Ok(RestoreOutcome {
                restored: true,
                course_id: Some(tombstone.course_id),
                warnings: Vec::new(),
                failure: None,
                files_kept: false,
            });
        }
        if tombstone.state == TombstoneState::Restoring
            && settle_restore(&self.write_store()?, removed_id)?
        {
            return Ok(RestoreOutcome {
                restored: true,
                course_id: Some(tombstone.course_id),
                warnings: Vec::new(),
                failure: None,
                files_kept: false,
            });
        }
        // What can fail comes before the `restoring` mark; a mark a quit leaves behind is
        // settled at the next sync or launch (`settle`).
        let source = self.source(&tombstone.source_id)?;
        let Some(files_kept) = self.free_folder(&self.write_store()?, &tombstone)? else {
            return Ok(not_restored(RestoreFailure::FilesNotMoved));
        };
        let req = SyncRequest {
            only_courses: match source.kind {
                SourceKind::Canvas => vec![tombstone.course_id.clone()],
                SourceKind::Folder | SourceKind::Ical => Vec::new(),
            },
            ..SyncRequest::default()
        };
        // A sync of its source, listed like `sync_source` (an update waits for it).
        let _activity = self.begin_activity(ActivityKind::Sync, Some(&tombstone.source_id));
        let store = self.write_store()?;
        // This sync finds out again.
        store.set_removed_course_restricted(removed_id, false)?;
        store.set_tombstone_state(removed_id, TombstoneState::Restoring)?;
        drop(store);
        step();
        let cancel = self.begin_cancellable();
        let extractor = self.extractor(cancel.flag());
        // As it says them: the result of a sync that fails or is stopped has none of them.
        let said = Mutex::new(Vec::new());
        let on_event = |event| {
            if let SyncEvent::Warning { message, .. } = event {
                let mut said = said.lock().unwrap_or_else(PoisonError::into_inner);
                said.push(message);
            }
        };
        let result = self
            .sync_one(&source, &req, None, &extractor, &on_event)
            .await;
        let warnings = said.into_inner().unwrap_or_else(PoisonError::into_inner);
        step();
        let store = self.write_store()?;
        if settle_restore(&store, removed_id)? {
            return Ok(RestoreOutcome {
                restored: true,
                course_id: Some(tombstone.course_id),
                warnings,
                failure: None,
                files_kept,
            });
        }
        let failure = if result.error_kind == Some(SourceErrorKind::Network) {
            RestoreFailure::Offline
        } else if store
            .tombstone(removed_id)?
            .is_some_and(|now| now.settings.access_restricted)
        {
            RestoreFailure::AccessRestricted
        } else if !result.ok {
            RestoreFailure::Other
        } else {
            RestoreFailure::NotListed
        };
        Ok(RestoreOutcome {
            warnings,
            files_kept,
            ..not_restored(failure)
        })
    }

    /// Before a sync may bring a purged Canvas course back: its next downloads go to the course's
    /// folder, and a later removal takes all that is in it. Files that still wait for the Trash go
    /// there now; what it doesn't take, and what the student put back from there, is kept for good
    /// under another name. `Some`: the folder is free, and whether anything was kept. `None`:
    /// something couldn't be moved, and it stays where it is.
    fn free_folder(&self, store: &Store, tombstone: &Tombstone) -> Result<Option<bool>> {
        if self.source(&tombstone.source_id)?.kind != SourceKind::Canvas {
            return Ok(Some(false));
        }
        let files_dir = paths::files_dir_in(self.data_dir());
        let trash = self.state.trash.get();
        let found = downloads::course_downloads(store, &files_dir, tombstone)?;
        let mut left = found.links;
        for folder in found.folders {
            if downloads::keeps_files(tombstone) {
                left.push(folder);
                continue;
            }
            if let Err(reason) = trash.trash(&folder) {
                tracing::warn!(target: "pagelamp::removal", "moving to the Trash failed: {reason}");
                left.push(folder);
            }
            step();
        }
        if let Err(err) = downloads::keep_for_good(&files_dir, &left) {
            tracing::warn!(target: "pagelamp::removal", "setting files aside failed: {err}");
            return Ok(None);
        }
        if tombstone.files_pending {
            store.set_tombstone_files_pending(&tombstone.course_id, false)?;
            step();
        }
        Ok(Some(!left.is_empty()))
    }

    /// Stage 2 now: the removals in `removed_ids` ("Delete now", or trying a failed Trash move
    /// again), or every due purge (`None`). `permanent_if_no_trash`: the student chose "Delete
    /// permanently" after the Trash failed. It is never true by default anywhere: the CLI sets
    /// it only with `--permanent`, a shell only from the student's explicit choice in the
    /// removal dialog, worded as something that can't be undone. `Busy` while a sync runs.
    pub async fn purge_removed_courses(
        &self,
        removed_ids: Option<Vec<String>>,
        permanent_if_no_trash: bool,
    ) -> Result<PurgeReport> {
        let _lock = self.acquire_sync_lock()?;
        let store = self.write_store()?;
        let targets = purge_targets_in(&store, removed_ids.as_deref())?;
        for id in removed_ids.iter().flatten() {
            store.make_purge_due(id, Utc::now())?;
        }
        Ok(self.purge_locked(&store, targets, permanent_if_no_trash))
    }

    /// What `purge_removed_courses` with the same `removed_ids` would do, read-only, so a shell
    /// can show it and ask first (the CLI's `course purge`): the removals whose data it deletes,
    /// and the purged courses whose downloaded files still wait for the Trash, or to be set aside.
    /// As in the purge, a `restoring` course is left alone, and so is a purged one whose files wait
    /// for nothing. `NotFound` for an unknown id, as the purge.
    pub fn purge_targets(&self, removed_ids: Option<&[String]>) -> Result<PurgeTargets> {
        let store = self.read_store()?;
        let files_dir = paths::files_dir_in(self.data_dir());
        let mut targets = PurgeTargets {
            courses: Vec::new(),
            deletes_backup: false,
        };
        for tombstone in purge_targets_in(&store, removed_ids)? {
            let source_kind = self.source(&tombstone.source_id)?.kind;
            let acts = match tombstone.state {
                TombstoneState::Pending => {
                    targets.deletes_backup |= tombstone.delete_backup;
                    true
                }
                TombstoneState::Purged if tombstone.files_pending => true,
                // (Files to keep that the student put back where they were.)
                TombstoneState::Purged => {
                    tombstone.keep_files && source_kind == SourceKind::Canvas && {
                        let found = downloads::course_downloads(&store, &files_dir, &tombstone)?;
                        !found.folders.is_empty() || !found.links.is_empty()
                    }
                }
                TombstoneState::Restoring => false,
            };
            if acts {
                targets.courses.push(removed_course(tombstone, source_kind));
            }
        }
        Ok(targets)
    }

    /// Forget a purged course, with the student's settings for it: the next sync adds it back with
    /// default ones, if its source still lists it. A removal that isn't purged yet
    /// is undone with `restore_course` instead, and files still waiting for the Trash are
    /// moved (or deleted) first (`Invalid`). Files the student put back from there are kept
    /// (`free_folder`). `Busy` while a sync runs.
    pub fn forget_removed_course(&self, removed_id: &str) -> Result<()> {
        let _lock = self.acquire_sync_lock()?;
        let store = self.write_store()?;
        let tombstone = store
            .tombstone(removed_id)?
            .ok_or_else(|| no_removed_course(removed_id))?;
        if tombstone.state != TombstoneState::Purged {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "Only a course whose data is already deleted can be forgotten; undo this removal instead.",
            ));
        }
        if tombstone.files_pending {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "This course's downloaded files are still waiting for the Trash: try again, or \
                 delete them permanently, before forgetting it.",
            ));
        }
        if self.free_folder(&store, &tombstone)?.is_none() {
            return Err(AppError::new(
                AppErrorKind::Invalid,
                "The files in this course's folder of downloads couldn't be set aside. Close any \
                 that are open, then try again.",
            ));
        }
        Ok(store.delete_tombstone(removed_id)?)
    }

    /// Put in another Trash (tests; an embedder with its own).
    #[doc(hidden)]
    pub fn set_trash(&self, trash: Arc<dyn FileTrash>) {
        self.state.trash.set(trash);
    }

    /// S8, at a sync's start (the sync holds `sync.lock`): what a quit interrupted is settled
    /// (before the sync reads the tombstones), then due purges run, and what earlier ones
    /// left: files a failed Trash move left, the pre-update backup. Problems are logged; they
    /// never stop the sync. Returns a warning for the sync's result, if there is one to give.
    #[must_use]
    pub(crate) fn purge_due_at_sync_start(&self) -> Option<String> {
        let result = self
            .write_store()
            .and_then(|store| {
                self.settle(&store)?;
                Ok((due_or_waiting(&store)?, store))
            })
            .map(|(targets, store)| self.purge_locked(&store, targets, false));
        let report = match result {
            Ok(report) => report,
            Err(err) => {
                tracing::warn!(target: "pagelamp::removal", "purge failed: {:?}", err.kind);
                return None;
            }
        };
        if !report.purged.is_empty() || !report.files_pending.is_empty() {
            tracing::info!(
                target: "pagelamp::removal",
                "purged {} course(s); {} with files still waiting",
                report.purged.len(),
                report.files_pending.len()
            );
        }
        report.backup_failed.then(|| BACKUP_NOT_DELETED.to_string())
    }

    /// At launch: settle what a quit interrupted (`settle`), and try again to delete the
    /// pre-update backup if that failed, and to rewrite the database file after the last source
    /// went (without a source there is no sync that would), when there is anything and
    /// `sync.lock` is free (whatever runs holds it). Only a read when there is nothing; problems
    /// are logged.
    pub(crate) fn settle_at_open(&self) {
        // (With a source left it waits for a sync: it can take a while, and the launch doesn't.)
        let rewrite_due = |store: &Store| -> Result<bool> {
            let due = store.setting_or_absent(REWRITE_DUE_KEY)?.unwrap_or(false);
            Ok(due && store.list_sources()?.is_empty())
        };
        let interrupted = self.read_store().and_then(|store| {
            if rewrite_due(&store)? {
                return Ok(true);
            }
            let restoring = |t: &Tombstone| t.state == TombstoneState::Restoring;
            if store.tombstones()?.iter().any(restoring) || store.backup_deletion()?.is_some() {
                return Ok(true);
            }
            for source in store.list_sources()? {
                if !store.set_aside_record(&source.id)?.is_empty() {
                    return Ok(true);
                }
            }
            Ok(false)
        });
        if !matches!(interrupted, Ok(true)) {
            return;
        }
        let Ok(_lock) = self.acquire_sync_lock() else {
            return;
        };
        let store = match self.write_store() {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(target: "pagelamp::removal", "settling a removal or restore failed: {:?}", err.kind);
                return;
            }
        };
        if let Err(err) = self.settle(&store) {
            tracing::warn!(target: "pagelamp::removal", "settling a removal or restore failed: {:?}", err.kind);
        }
        if let Err(err) = self.delete_requested_backup(&store) {
            tracing::warn!(target: "pagelamp::removal", "could not delete the pre-update backup: {:?}", err.kind);
        }
        if rewrite_due(&store).unwrap_or(false) {
            store.checkpoint_after_purge();
        }
    }

    /// Settle what a quit interrupted (`sync.lock` held, so nothing of it runs): every
    /// `restoring` tombstone (`settle_restore`), and the folders of a source whose removal had
    /// renamed them, which get their names back.
    pub(crate) fn settle(&self, store: &Store) -> Result<()> {
        for tombstone in store.tombstones()? {
            if tombstone.state == TombstoneState::Restoring {
                settle_restore(store, &tombstone.course_id)?;
            }
        }
        let files_dir = paths::files_dir_in(self.data_dir());
        for source in store.list_sources()? {
            // (A folder that can't be renamed now is logged, and stays recorded for the next try.)
            let _ = downloads::put_back(store, &files_dir, &source.id)?;
        }
        Ok(())
    }

    /// Stage 2 for `targets` (`sync.lock` held), each on its own: a course that can't be purged
    /// is reported and the others go on (`purge_one`). Then the pre-update backup, if a purge
    /// asked for it, this one or an earlier one. A `restoring` course is left alone (its restore
    /// runs, or is settled at the next sync). Of courses removed together, Canvas's go first: a
    /// download folder that a folder source's course uses stays, as the question before said.
    fn purge_locked(
        &self,
        store: &Store,
        mut targets: Vec<Tombstone>,
        permanent_if_no_trash: bool,
    ) -> PurgeReport {
        let mut report = PurgeReport::default();
        let canvas = |t: &Tombstone| {
            let source = self.source(&t.source_id);
            source.is_ok_and(|source| source.kind == SourceKind::Canvas)
        };
        targets.sort_by_cached_key(|t| (t.purge_after, !canvas(t)));
        for tombstone in targets {
            if tombstone.state == TombstoneState::Restoring {
                continue;
            }
            if let Err(err) = self.purge_one(store, &tombstone, permanent_if_no_trash, &mut report)
            {
                tracing::warn!(target: "pagelamp::removal", "a purge failed: {:?}", err.kind);
                match tombstone.state {
                    // Its data is deleted already; only its files wait.
                    TombstoneState::Purged => report.files_pending.push(tombstone.course_id),
                    _ => report.failed.push(tombstone.course_id),
                }
            }
        }
        store.checkpoint_after_purge();
        match self.delete_requested_backup(store) {
            Ok(deleted) => report.backup_deleted = deleted,
            Err(err) => {
                tracing::warn!(target: "pagelamp::removal", "deleting the pre-update backup failed: {:?}", err.kind);
                report.backup_failed = true;
            }
        }
        report
    }

    /// One course's stage 2: the database first, marked `files_pending` in the same transaction
    /// when downloaded Canvas files are left; then the files to the Trash (a failure, or a quit
    /// before the end, is retried; deleted permanently only with `permanent`, and a failed delete
    /// is kept as pending too); `files_pending` is cleared only once every folder is handled.
    /// Files the student keeps are set aside before anything goes; where that fails (a file open
    /// on Windows), the course stays `pending` with everything it has. An error means the same.
    /// A purged course whose files wait for nothing has nothing left to purge: what is in its
    /// folder now, the student put back there.
    fn purge_one(
        &self,
        store: &Store,
        tombstone: &Tombstone,
        permanent: bool,
        report: &mut PurgeReport,
    ) -> Result<()> {
        let id = &tombstone.course_id;
        let purged = tombstone.state == TombstoneState::Purged;
        if purged && !tombstone.files_pending && !tombstone.keep_files {
            return Ok(());
        }
        let files_dir = paths::files_dir_in(self.data_dir());
        // Before the rows go: their local paths say which folders are the course's.
        let found = match self.source(&tombstone.source_id)?.kind {
            SourceKind::Canvas => downloads::course_downloads(store, &files_dir, tombstone)?,
            SourceKind::Folder | SourceKind::Ical => Default::default(),
        };
        let mut aside = found.links;
        let folders = if tombstone.keep_files {
            aside.extend(found.folders);
            Vec::new()
        } else {
            found.folders
        };
        if tombstone.state == TombstoneState::Pending {
            let shared = match tombstone.keep_files {
                true => found.shared,
                false => Vec::new(),
            };
            let copies = match downloads::keep(store, &files_dir, id, &aside, &shared)? {
                Ok(copies) => copies,
                Err(err) => {
                    tracing::warn!(target: "pagelamp::removal", "setting the kept files aside failed: {err}");
                    report.not_set_aside.push(id.clone());
                    return Ok(());
                }
            };
            store
                .in_transaction(|store| store.purge_course(id, Utc::now(), !folders.is_empty()))
                // Still pending, so it can be undone: its files go back where they were.
                .inspect_err(|_| downloads::give_back(store, &files_dir, id, &copies))?;
            report.purged.push(id.clone());
            step();
        }
        let trash = self.state.trash.get();
        let (mut waiting, mut deleted) = (false, false);
        // Purged earlier: what took the place of its folder since then (a link, or files the
        // student put back although they were kept).
        if purged && let Err(err) = downloads::keep_for_good(&files_dir, &aside) {
            tracing::warn!(target: "pagelamp::removal", "setting files aside failed: {err}");
            waiting = true;
        }
        for folder in &folders {
            if let Err(reason) = trash.trash(folder) {
                if !permanent {
                    tracing::warn!(target: "pagelamp::removal", "moving to the Trash failed: {reason}");
                    waiting = true;
                } else if let Err(err) = crate::remove_download_dir(folder) {
                    tracing::warn!(target: "pagelamp::removal", "deleting the downloaded files failed: {err}");
                    waiting = true;
                } else {
                    deleted = true;
                }
            }
            step();
        }
        if deleted {
            report.deleted_permanently.push(id.clone());
        } else if purged && !waiting && !folders.is_empty() {
            report.moved_to_trash.push(id.clone());
        }
        // Also clears a mark whose folders are gone meanwhile (e.g. deleted by hand). Where this
        // fails, the mark stays and the next purge clears it.
        if let Err(err) = store.set_tombstone_files_pending(id, waiting) {
            tracing::warn!(target: "pagelamp::removal", "could not record the files' state: {err}");
            waiting = true;
        }
        if waiting {
            report.files_pending.push(id.clone());
        }
        Ok(())
    }

    /// Delete the pre-update backup if a purge asked for that and it isn't done yet. Whether it
    /// was deleted now; an error is noted (`AppStatus::backup_deletion_failed`) and tried again
    /// at the next start, purge or sync.
    pub(crate) fn delete_requested_backup(&self, store: &Store) -> Result<bool> {
        let Some(mut request) = store.backup_deletion()? else {
            return Ok(false);
        };
        match pagelamp_core::store::delete_database_backups_made_by(
            &self.db_path(),
            request.requested_at.into(),
        ) {
            Ok(deleted) => {
                // Where this fails, the next try finds nothing to delete and clears it.
                if let Err(err) = store.set_backup_deletion(None) {
                    tracing::warn!(target: "pagelamp::removal", "could not clear the backup's request: {err}");
                }
                Ok(deleted > 0)
            }
            Err(err) => {
                request.failed = true;
                store.set_backup_deletion(Some(&request))?;
                Err(AppError::new(
                    AppErrorKind::Internal,
                    format!("Could not delete the pre-update backup: {err}"),
                ))
            }
        }
    }
}

fn removed_course(tombstone: Tombstone, source_kind: SourceKind) -> RemovedCourse {
    let purge_in_days = tombstone.purge_after.map(|after| {
        let seconds = (after - Utc::now()).num_seconds().max(0);
        u32::try_from((seconds + 86_399) / 86_400).unwrap_or(u32::MAX)
    });
    RemovedCourse {
        removed_id: tombstone.course_id.clone(),
        source_id: tombstone.source_id,
        source_kind,
        external_id: tombstone.external_id,
        course_id: tombstone.course_id,
        code: tombstone.code,
        name: tombstone.name,
        reason: tombstone.reason,
        state: tombstone.state,
        removed_at: tombstone.removed_at,
        purge_after: tombstone.purge_after,
        purged_at: tombstone.purged_at,
        purge_in_days,
        keep_files: tombstone.keep_files,
        files_pending: tombstone.files_pending,
    }
}

/// What a purge acts on: the removals in `removed_ids` (`NotFound` for an unknown one), or every
/// due purge and purged course whose files still wait for the Trash (`None`).
fn purge_targets_in(store: &Store, removed_ids: Option<&[String]>) -> Result<Vec<Tombstone>> {
    match removed_ids {
        Some(ids) => ids
            .iter()
            .map(|id| store.tombstone(id)?.ok_or_else(|| no_removed_course(id)))
            .collect(),
        None => due_or_waiting(store),
    }
}

/// Due purges, then purged courses whose files still wait for the Trash.
fn due_or_waiting(store: &Store) -> Result<Vec<Tombstone>> {
    let mut targets = store.due_purges(Utc::now())?;
    targets.extend(
        store
            .tombstones()?
            .into_iter()
            .filter(|t| t.state == TombstoneState::Purged && t.files_pending),
    );
    Ok(targets)
}

/// The end of a restore, also one a quit interrupted: the course is back (its row exists, so
/// the sync brought it) and gets the student's settings, or it goes back to `purged`. Whether
/// it is back.
fn settle_restore(store: &Store, removed_id: &str) -> Result<bool> {
    if store.get_course(removed_id)?.is_some() {
        store.in_transaction(|store| store.apply_restored_settings(removed_id, Utc::now()))?;
        relink_events(store);
        Ok(true)
    } else {
        store.set_tombstone_state(removed_id, TombstoneState::Purged)?;
        Ok(false)
    }
}

/// A course is back: a calendar feed read meanwhile left its events without a course, or with
/// another one of its code. The course is back whatever happens here, and the next sync links them
/// too.
fn relink_events(store: &Store) {
    if let Err(err) = store.relink_events() {
        tracing::warn!(target: "pagelamp::removal", "could not link calendar events to courses: {err}");
    }
}

/// The pre-update backup the removal dialog offers to delete, if there is one.
fn backup_info(store: &Store, db: &Path) -> Result<Option<BackupInfo>> {
    // The record outlives the copy: one an earlier removal deleted isn't offered again.
    if pagelamp_core::store::database_backup(db).is_none() {
        return Ok(None);
    }
    let Some(record) = store.last_migration_backup()? else {
        return Ok(None);
    };
    if record.outcome != MigrationBackupOutcome::Ok {
        return Ok(None);
    }
    let age_days = (Utc::now() - record.at).num_days().max(0);
    let old = age_days >= BACKUP_DELETE_BY_DEFAULT_DAYS;
    Ok(Some(BackupInfo {
        age_days: u32::try_from(age_days).unwrap_or(u32::MAX),
        delete_by_default: old,
        reason_code: if old { "backup_old" } else { "backup_recent" }.to_string(),
    }))
}

fn no_removed_course(id: &str) -> AppError {
    AppError::new(
        AppErrorKind::NotFound,
        format!("There is no removed course {id}."),
    )
}
