//! The downloaded files on this computer, and what a sync may do to them.
//!
//! The student can open the download folder: a file there may be one of their own, or a
//! download they have written in. So a sync never deletes a file there, and it looks only at
//! the files it is about, never at what else the folder holds:
//! - A download goes to a name of its own first (`PARTIAL_NAME`), then to the file's name.
//! - What is already at that name is replaced only when it still is, byte for byte, what
//!   PageLamp downloaded (`pagelamp_core::downloads`). Anything else may have the student's
//!   changes and is moved aside first (`place`).
//! - When Canvas gives the file another name, the new version goes beside the old copy. The
//!   old one goes to the system Trash, again only when nobody changed it (`retire`).
//! - A copy whose file left Canvas, or was locked or hidden there, stays.
//!
//! Every doubt (nothing recorded, a file that can't be read or changes while it is read)
//! counts as the student's change. Whether two paths name one file is asked of the disk, which
//! may ignore letter case or spell an accent its own way; names are never compared.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use pagelamp_core::ingest;

use crate::Trash;

/// An unfinished download, in the folder of its file. No course file gets this name (theirs
/// start with their Canvas id), so one that a killed sync left behind is PageLamp's own.
pub(crate) const PARTIAL_NAME: &str = ".pagelamp-download.part";

/// A finished download.
#[derive(Debug)]
pub(crate) struct Saved {
    /// SHA-256 of the file as Canvas sent it.
    pub sha256: String,
    /// Where the file that had its name is now, when it may have the student's changes.
    pub kept: Option<PathBuf>,
}

/// Give the finished download at `partial` (`sha256`) its name, `dest`. `known` is the SHA-256
/// of what PageLamp downloaded for this file last time. Returns where the file that was at
/// `dest` is now, when it had to be moved aside.
///
/// `partial` is left for the caller to remove when there is nothing to write: the file there
/// has these bytes already, or Canvas sent the same file as last time (only its date moved)
/// and the one there is that file, with whatever the student changed in it.
pub(crate) fn place(
    partial: &Path,
    dest: &Path,
    sha256: &str,
    known: Option<&str>,
) -> io::Result<Option<PathBuf>> {
    match fs::symlink_metadata(dest) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::rename(partial, dest)?;
            return Ok(None);
        }
        Err(err) => return Err(err),
    }
    let same_as_last_time = known == Some(sha256) && dest.is_file();
    let there = sha256_of(dest);
    if same_as_last_time || there.as_deref() == Some(sha256) {
        return Ok(None);
    }
    if there.is_some() && there.as_deref() == known {
        fs::rename(partial, dest)?;
        return Ok(None);
    }
    let aside = free_name(dest)?;
    fs::rename(dest, &aside)?;
    if let Err(err) = fs::rename(partial, dest) {
        // No new version after all: the student's file gets its name back.
        let _ = fs::rename(&aside, dest);
        return Err(err);
    }
    Ok(Some(aside))
}

/// The copy at `old` was replaced by a newer version at `new`, another name: move it to the
/// Trash if it still is what PageLamp downloaded (`known`) and lies in PageLamp's `files_dir`.
/// True when it stays because it may have the student's changes.
pub(crate) fn retire(
    old: &Path,
    new: &Path,
    files_dir: &Path,
    known: Option<&str>,
    trash: Option<&Trash>,
) -> bool {
    if !old.is_file() || same_file(old, new) {
        return false;
    }
    let there = sha256_of(old);
    if there.is_none() || there.as_deref() != known {
        return true;
    }
    if let Some(trash) = trash
        && is_in(files_dir, old)
        && let Err(reason) = trash.put(old)
    {
        tracing::warn!(target: "pagelamp::sync", "an old copy stays: {reason}");
    }
    false
}

/// Whether both paths name one file, as the disk sees it (false when either can't be asked).
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    matches!((identity(a), identity(b)), (Ok(a), Ok(b)) if a == b)
}

#[cfg(unix)]
fn identity(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).map(|meta| (meta.dev(), meta.ino()))
}

/// The path with every name as the disk spells it.
#[cfg(not(unix))]
fn identity(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// Whether `file` is in a course folder of `files_dir` (`<files_dir>/<course>/<file>`).
fn is_in(files_dir: &Path, file: &Path) -> bool {
    file.parent().and_then(Path::parent).is_some_and(|dir| {
        match (fs::canonicalize(dir), fs::canonicalize(files_dir)) {
            (Ok(dir), Ok(files_dir)) => dir == files_dir,
            _ => false,
        }
    })
}

/// The SHA-256 of the plain file at `path`. `None` for anything else (a link is the student's
/// doing), for one that can't be read, and for one that changed while it was read.
fn sha256_of(path: &Path) -> Option<String> {
    let stamp = || {
        let meta = fs::symlink_metadata(path).ok()?;
        meta.is_file().then(|| (meta.len(), meta.modified().ok()))
    };
    let before = stamp()?;
    let sha256 = ingest::sha256_file(path).ok()?;
    (stamp()? == before).then_some(sha256)
}

/// A name beside `path` that nothing has: "501-slides (my copy).pdf", then "(my copy 2)" and
/// so on. A course file never gets a name like it: theirs have no parentheses (`safe_name`).
fn free_name(path: &Path) -> io::Result<PathBuf> {
    let part = |part: Option<&std::ffi::OsStr>| part.map(|p| p.to_string_lossy().to_string());
    let stem = part(path.file_stem()).unwrap_or_default();
    let ext = part(path.extension()).map_or(String::new(), |ext| format!(".{ext}"));
    for n in 1..1000 {
        let mark = if n == 1 {
            "my copy".to_string()
        } else {
            format!("my copy {n}")
        };
        let candidate = path.with_file_name(format!("{stem} ({mark}){ext}"));
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(candidate),
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "there are too many earlier copies of this file",
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Folder {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("files/DEMO101-101")).unwrap();
            Folder(dir)
        }

        fn files(&self) -> PathBuf {
            self.0.path().join("files")
        }

        fn path(&self, name: &str) -> PathBuf {
            self.files().join("DEMO101-101").join(name)
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            fs::write(self.path(name), text).unwrap();
            self.path(name)
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.path(name)).unwrap()
        }
    }

    fn sha(text: &str) -> String {
        ingest::sha256_hex(text.as_bytes())
    }

    /// A Trash that only notes what it was given, or refuses it.
    fn trash(works: bool) -> (Trash, Arc<Mutex<Vec<PathBuf>>>) {
        let given = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&given);
        let trash = Trash::new(move |path| {
            seen.lock().unwrap().push(path.to_path_buf());
            if works {
                fs::remove_file(path).map_err(|err| err.to_string())
            } else {
                Err("couldn't be moved to the Trash".into())
            }
        });
        (trash, given)
    }

    #[test]
    fn a_file_nothing_is_recorded_of_is_moved_aside() {
        let f = Folder::new();
        let partial = f.write(PARTIAL_NAME, "v2");
        let dest = f.write("501-a.pdf", "v1");
        let aside = place(&partial, &dest, &sha("v2"), None).unwrap();
        assert_eq!(aside, Some(f.path("501-a (my copy).pdf")));
        assert_eq!(
            (f.read("501-a.pdf"), f.read("501-a (my copy).pdf")),
            ("v2".into(), "v1".into())
        );
        assert!(!partial.exists());
    }

    #[test]
    fn a_file_without_an_extension_and_taken_names_get_a_free_one() {
        let f = Folder::new();
        f.write("501-a (my copy)", "mine");
        fs::create_dir(f.path("501-a (my copy 2)")).unwrap();
        let partial = f.write(PARTIAL_NAME, "v2");
        let dest = f.write("501-a", "changed");
        let aside = place(&partial, &dest, &sha("v2"), Some(&sha("v1"))).unwrap();
        assert_eq!(aside, Some(f.path("501-a (my copy 3)")));
        assert_eq!(f.read("501-a (my copy)"), "mine");
        assert_eq!(f.read("501-a (my copy 3)"), "changed");
    }

    #[test]
    fn the_students_file_gets_its_name_back_when_the_new_version_cant_be_written() {
        let f = Folder::new();
        let dest = f.write("501-a.pdf", "changed");
        let missing = f.path(PARTIAL_NAME);
        place(&missing, &dest, &sha("v2"), Some(&sha("v1"))).unwrap_err();
        assert_eq!(f.read("501-a.pdf"), "changed");
        assert!(!f.path("501-a (my copy).pdf").exists());
    }

    /// What the student put at the name in place of the download isn't a file of PageLamp's,
    /// whatever it leads to.
    #[cfg(unix)]
    #[test]
    fn a_link_or_a_folder_at_the_name_is_moved_aside() {
        let f = Folder::new();
        let elsewhere = f.0.path().join("annotated.pdf");
        fs::write(&elsewhere, "v1").unwrap();
        std::os::unix::fs::symlink(&elsewhere, f.path("501-a.pdf")).unwrap();
        fs::create_dir(f.path("502-b.pdf")).unwrap();
        for name in ["501-a", "502-b"] {
            let partial = f.write(PARTIAL_NAME, "v2");
            let dest = f.path(&format!("{name}.pdf"));
            let aside = place(&partial, &dest, &sha("v2"), Some(&sha("v1"))).unwrap();
            assert_eq!(aside, Some(f.path(&format!("{name} (my copy).pdf"))));
            assert_eq!(fs::read_to_string(dest).unwrap(), "v2");
        }
        assert_eq!(fs::read_to_string(elsewhere).unwrap(), "v1");
        assert!(f.path("501-a (my copy).pdf").is_symlink());
        assert!(f.path("502-b (my copy).pdf").is_dir());
    }

    #[test]
    fn only_an_unchanged_copy_in_the_download_folder_goes_to_the_trash() {
        let f = Folder::new();
        let new = f.write("501-b.pdf", "v2");
        let old = f.write("501-a.pdf", "v1");
        let (bin, given) = trash(true);
        let v1 = sha("v1");
        let retire = |old: &Path, known: Option<&str>, bin: &Trash| {
            super::retire(old, &new, &f.files(), known, Some(bin))
        };
        assert!(retire(&old, None, &bin), "nothing recorded");
        assert!(retire(&old, Some(&sha("v0")), &bin), "changed");
        // A copy in another data folder isn't this one's to tidy.
        let elsewhere = f.0.path().join("501-a.pdf");
        fs::write(&elsewhere, "v1").unwrap();
        assert!(!retire(&elsewhere, Some(&v1), &bin));
        // The new version itself, by any path.
        assert!(!retire(&new, Some(&sha("v2")), &bin));
        assert!(given.lock().unwrap().is_empty());
        // No Trash, or one that refuses: the old copy stays, and that needs no word.
        let (refusing, asked) = trash(false);
        assert!(!retire(&old, Some(&v1), &refusing));
        assert_eq!(*asked.lock().unwrap(), std::slice::from_ref(&old));
        assert!(!super::retire(&old, &new, &f.files(), Some(&v1), None));
        assert_eq!(f.read("501-a.pdf"), "v1");

        assert!(!retire(&old, Some(&v1), &bin));
        assert_eq!(*given.lock().unwrap(), [old]);
        assert_eq!(f.read("501-b.pdf"), "v2");
    }

    /// On a disk that ignores letter case, both spellings are the new version.
    #[test]
    fn another_spelling_of_the_new_version_is_never_retired() {
        let f = Folder::new();
        let new = f.write("501-Slides.pdf", "v1");
        let old = f.path("501-slides.pdf");
        let (bin, given) = trash(true);
        assert!(!retire(
            &old,
            &new,
            &f.files(),
            Some(&sha("v1")),
            Some(&bin)
        ));
        assert!(given.lock().unwrap().is_empty());
        assert_eq!(f.read("501-Slides.pdf"), "v1");
    }
}
