//! What removing a Canvas source does with its folders of downloads (`files/<CODE>-<Canvas id>/`,
//! docs/design/v0.3-course-calendar.md §8.3). They can hold the student's own files, so none is
//! deleted for good: each goes to the system Trash; one the Trash doesn't take is kept as
//! `<name> (kept)`; one that can't be renamed either stays where it is. The result says which is
//! where, and nothing here stops the removal.

use std::fmt;
use std::path::{Path, PathBuf};

use pagelamp_core::diagnostics::shorten_home;
use pagelamp_core::model::SourceKind;
use pagelamp_core::paths;
use pagelamp_core::removal::{SetAside, TombstoneState};
use pagelamp_core::store::Store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::course::downloads::{self, step};
use crate::{App, Result};

/// Where a folder of downloads is after its source was removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FolderOutcome {
    /// In the system Trash, with everything in it.
    InTrash,
    /// In the data folder under a name that ends in "(kept)": the Trash didn't take it, or the
    /// student chose to keep a removed course's files. Nothing in PageLamp touches it again.
    Kept,
    /// Still under its own name: it couldn't be renamed either (a file in it may be open).
    NotMoved,
    /// The folder of all downloads, which can't be read (it may be on a disk that isn't
    /// connected): nothing in it was moved.
    Unreadable,
    /// A link to a folder somewhere else, which is left as it is.
    Link,
    /// Left as it is: another source's course uses it too, or may; also a removed one, until its
    /// data is deleted (the folder goes to the Trash with it then, if no other course uses it).
    Shared,
    /// The same, but the files in it that the student chose to keep for a removed course couldn't
    /// be copied out of it. Nothing remembers that choice once the source is gone.
    NotCopied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceFolder {
    /// Its name in the data folder's `files/` before the removal; for a copy of what the student
    /// keeps out of a shared folder, the copy's name.
    pub name: String,
    pub outcome: FolderOutcome,
    /// Where it is now; None in the Trash.
    pub path: Option<String>,
}

impl SourceFolder {
    fn new(folder: &Path, outcome: FolderOutcome, now: Option<&Path>) -> SourceFolder {
        let name = folder.file_name().unwrap_or_default();
        SourceFolder {
            name: name.to_string_lossy().into_owned(),
            outcome,
            path: now.map(|path| path.display().to_string()),
        }
    }

    fn left(folder: &Path, outcome: FolderOutcome) -> SourceFolder {
        SourceFolder::new(folder, outcome, Some(folder))
    }
}

/// One line for the CLI and for an error's message.
impl fmt::Display for SourceFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = shorten_home(self.path.as_deref().unwrap_or_default());
        write!(f, "{}: ", self.name)?;
        match self.outcome {
            FolderOutcome::InTrash => write!(f, "in the Trash"),
            FolderOutcome::Kept => write!(f, "kept at {path}"),
            FolderOutcome::NotMoved => {
                write!(
                    f,
                    "couldn't be moved (a file in it may be open), still at {path}"
                )
            }
            FolderOutcome::Unreadable => {
                write!(
                    f,
                    "couldn't be read (is its disk connected?), so nothing in it was moved; still \
                     at {path}"
                )
            }
            FolderOutcome::Link => write!(f, "a link, left as it is at {path}"),
            FolderOutcome::Shared => {
                write!(
                    f,
                    "left at {path}, as long as a course of another source uses it"
                )
            }
            FolderOutcome::NotCopied => {
                write!(
                    f,
                    "left at {path}, as a course of another source uses it; the files you chose to \
                     keep couldn't be copied out of it, so copy them yourself"
                )
            }
        }
    }
}

/// What `remove_source` did with the downloads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceRemoval {
    /// Every folder of downloads its courses had, by name. Empty for a folder or calendar source.
    pub folders: Vec<SourceFolder>,
    /// Its token or feed link is still in the keychain: it couldn't be deleted there.
    pub secret_left: bool,
    /// The pre-update backup was to go as well and couldn't be deleted; each start and each sync
    /// tries again.
    pub backup_left: bool,
}

/// What the question before removing a source says about its downloads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceRemovalPreview {
    /// All the files in the folders that go to the Trash, the student's own too.
    pub downloaded_files: u32,
    pub downloaded_bytes: u64,
    /// Names of those folders in which something couldn't be read, so that there may be more files.
    pub uncounted_folders: Vec<String>,
    /// Names of folders that stay as long as another source's course uses them (`Shared`). Files
    /// in them that the student keeps for a removed course are copied.
    pub shared_folders: Vec<String>,
    /// Names of folders that are links, which are left as they are.
    pub linked_folders: Vec<String>,
}

/// What `remove_source` moved, to undo what can be if the source can't go after all.
#[derive(Default)]
pub(crate) struct MovedDownloads {
    pub removal: SourceRemoval,
    /// The pending removals whose renamed folders get their names back, with the copies it made.
    kept: Vec<(String, Vec<PathBuf>)>,
}

impl App {
    /// What removing the source `source_id` would do with its downloads.
    pub fn source_removal_preview(&self, source_id: &str) -> Result<SourceRemovalPreview> {
        let store = self.read_store()?;
        let Some(source) = store.get_source(source_id)? else {
            return Err(crate::unknown_source(source_id));
        };
        if source.kind != SourceKind::Canvas {
            return Ok(SourceRemovalPreview::default());
        }
        let files_dir = paths::files_dir_in(self.data_dir());
        let mut found = downloads::Owners::read(&store, &files_dir)?
            .downloads_of_source(&store, &files_dir, source_id)?;
        for tombstone in store.tombstones()? {
            if tombstone.source_id == source_id
                && tombstone.state == TombstoneState::Pending
                && tombstone.keep_files
            {
                let kept = downloads::course_downloads(&store, &files_dir, &tombstone)?;
                found.add_shared(kept.shared);
            }
        }
        let count = found.count();
        Ok(SourceRemovalPreview {
            downloaded_files: count.files,
            downloaded_bytes: count.bytes,
            uncounted_folders: count.uncounted,
            shared_folders: downloads::names(&found.shared),
            linked_folders: downloads::names(&found.links),
        })
    }

    /// Move the downloads of a Canvas source before its data goes (`sync.lock` held), and note
    /// in `moved` where each folder is. An error is the database's; what was moved by then is
    /// noted (`give_back_downloads`).
    pub(crate) fn move_downloads(
        &self,
        store: &Store,
        source_id: &str,
        moved: &mut MovedDownloads,
    ) -> Result<()> {
        use FolderOutcome::{InTrash, Kept, Link, NotCopied, NotMoved, Shared, Unreadable};
        let left = |outcome| move |folder: &PathBuf| SourceFolder::left(folder, outcome);
        let kept_or_not = |folder: &Path, now: Option<PathBuf>| match now {
            Some(now) => SourceFolder::new(folder, Kept, Some(&now)),
            None => SourceFolder::left(folder, NotMoved),
        };
        let files_dir = paths::files_dir_in(self.data_dir());
        let folders = &mut moved.removal.folders;
        // `files/` can be on a disk that isn't connected: the folders there stay.
        if let Err(err) = downloads::readable(&files_dir) {
            tracing::warn!(target: "pagelamp::removal", "the downloads can't be read: {err}");
            folders.push(SourceFolder::left(&files_dir, Unreadable));
            return Ok(());
        }
        // (Also a removal of this source that a quit stopped: its folders are named again now,
        // or stay recorded if one of them can't be.)
        self.settle(store)?;
        let kept = |rename: &SetAside| {
            let now = files_dir.join(&rename.to);
            SourceFolder::new(Path::new(&rename.from), Kept, Some(&now))
        };
        folders.extend(
            downloads::set_aside_already(store, &files_dir, source_id)?
                .iter()
                .map(kept),
        );
        let (mut shared, mut not_copied) = (Vec::new(), Vec::new());
        for tombstone in store.tombstones()? {
            if tombstone.source_id != source_id {
                continue;
            }
            let id = &tombstone.course_id;
            let pending = tombstone.state == TombstoneState::Pending;
            if pending {
                // What a purge that a quit stopped had renamed (a link, also when nothing is kept).
                folders.extend(
                    downloads::set_aside_already(store, &files_dir, id)?
                        .iter()
                        .map(kept),
                );
            }
            let mut copies = Vec::new();
            let mut keep = Vec::new();
            if downloads::keeps_files(&tombstone) {
                let found = downloads::course_downloads(store, &files_dir, &tombstone)?;
                keep = [found.folders, found.links].concat();
                if !pending {
                    downloads::leave_waiting(store, &files_dir, &tombstone, &mut keep)?;
                } else {
                    match downloads::copy_shared(store, &files_dir, id, &found.shared)? {
                        Ok(made) => {
                            let copy = |copy: &PathBuf| SourceFolder::new(copy, Kept, Some(copy));
                            folders.extend(made.iter().map(copy));
                            copies = made;
                            shared.extend(found.shared);
                        }
                        Err(err) => {
                            tracing::warn!(target: "pagelamp::removal", "copying the kept files failed: {err}");
                            not_copied.extend(found.shared);
                        }
                    }
                }
            }
            if pending {
                moved.kept.push((id.clone(), copies));
                step();
            }
            // Each on its own: the data goes either way, so one that can't be renamed doesn't hold
            // up the others. Recorded like a purge's while the course can be undone.
            let record = if pending { id } else { source_id };
            for (folder, now) in downloads::set_aside_each(store, &files_dir, record, keep)? {
                folders.push(kept_or_not(&folder, now));
            }
        }
        let mut found = downloads::Owners::read(store, &files_dir)?
            .downloads_of_source(store, &files_dir, source_id)?;
        found.add_shared(shared);
        folders.extend(not_copied.iter().map(left(NotCopied)));
        folders.extend(found.links.iter().map(left(Link)));
        folders.extend(found.shared.iter().map(left(Shared)));
        let trash = self.state.trash.get();
        let mut refused = Vec::new();
        for folder in found.folders {
            match trash.trash(&folder) {
                Ok(()) => folders.push(SourceFolder::new(&folder, InTrash, None)),
                Err(reason) => {
                    tracing::warn!(target: "pagelamp::removal", "moving to the Trash failed: {reason}");
                    refused.push(folder);
                }
            }
            step();
        }
        if !refused.is_empty() {
            for (folder, now) in downloads::set_aside_each(store, &files_dir, source_id, refused)? {
                folders.push(kept_or_not(&folder, now));
            }
        }
        folders.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
        Ok(())
    }

    /// The source can't go after all, so its courses stay: their folders get their names back,
    /// and `moved` says only what still isn't where it was.
    pub(crate) fn give_back_downloads(
        &self,
        store: &Store,
        source_id: &str,
        moved: &mut MovedDownloads,
    ) {
        let files_dir = paths::files_dir_in(self.data_dir());
        for (course_id, copies) in &moved.kept {
            downloads::give_back(store, &files_dir, course_id, copies);
        }
        downloads::give_back(store, &files_dir, source_id, &[]);
        moved.removal.folders.retain(|folder| match folder.outcome {
            FolderOutcome::InTrash => true,
            FolderOutcome::Kept => folder
                .path
                .as_deref()
                .is_some_and(|p| Path::new(p).exists()),
            _ => false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_folder_gets_one_line() {
        use FolderOutcome::{InTrash, Kept, Link, NotCopied, NotMoved, Shared, Unreadable};
        let folder = Path::new("/demo/files/DEMO1-1");
        let aside = Path::new("/demo/files/DEMO1-1 (kept)");
        for (folder, line) in [
            (SourceFolder::new(folder, InTrash, None), "in the Trash"),
            (
                SourceFolder::new(folder, Kept, Some(aside)),
                "kept at /demo/files/DEMO1-1 (kept)",
            ),
            (
                SourceFolder::left(folder, NotMoved),
                "couldn't be moved (a file in it may be open), still at /demo/files/DEMO1-1",
            ),
            (
                SourceFolder::left(folder, Link),
                "a link, left as it is at /demo/files/DEMO1-1",
            ),
            (
                SourceFolder::left(folder, Shared),
                "left at /demo/files/DEMO1-1, as long as a course of another source uses it",
            ),
            (
                SourceFolder::left(folder, NotCopied),
                "left at /demo/files/DEMO1-1, as a course of another source uses it; the files you \
                 chose to keep couldn't be copied out of it, so copy them yourself",
            ),
            (
                SourceFolder::left(folder, Unreadable),
                "couldn't be read (is its disk connected?), so nothing in it was moved; still at \
                 /demo/files/DEMO1-1",
            ),
        ] {
            assert_eq!(folder.to_string(), format!("DEMO1-1: {line}"));
        }
    }
}
