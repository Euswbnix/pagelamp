//! The downloaded files on this computer, and what a sync may do to them.
//!
//! The student can open the download folder: a file there may be one of their own, or a
//! download they have written in. So a sync never deletes a file there for good, and it looks
//! only at the files it is about, never at what else the folder holds:
//! - A download goes to a name of its own first (`PARTIAL_NAME`), then to the file's name.
//! - What is already at that name is moved aside first (`place`). If it still is, byte for
//!   byte, what PageLamp downloaded (`pagelamp_core::downloads`), it goes to the system Trash.
//!   Anything else may have the student's changes and stays beside the new version.
//! - A changed file keeps the name only if the download brought nothing new and its text was
//!   read before the change (`Placed::Changed`). Otherwise there must be a clean copy to read:
//!   what the student wrote is never taken for the course's text here.
//! - The old version can be under another name: Canvas renamed the file, or a new upload with
//!   an id of its own replaced it. The same rule holds for that copy (`retire`).
//! - A copy whose file left Canvas, or was locked or hidden there, stays.
//!
//! Every doubt (nothing recorded, a file that can't be read or changes while it is read, notes
//! kept beside its bytes: `has_notes`) counts as the student's change. Whether two paths name
//! one file is asked of the disk, which may ignore letter case or spell an accent its own way;
//! names are never compared.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use pagelamp_core::ingest;

use crate::Trash;

/// An unfinished download, in the folder of its file. No course file gets this name (theirs
/// start with their Canvas id), so one that a killed sync left behind is PageLamp's own.
pub(crate) const PARTIAL_NAME: &str = ".pagelamp-download.part";

/// What PageLamp knows of a file it downloads again.
#[derive(Clone, Debug)]
pub(crate) struct Known {
    /// SHA-256 of what Canvas sent last time.
    pub sha256: String,
    /// Whether the material's copy is the one at the name this download gets, and its text (or
    /// that it has none) was read from those very bytes.
    pub is_read: bool,
}

/// A finished download.
#[derive(Debug)]
pub(crate) struct Saved {
    /// SHA-256 of the file as Canvas sent it.
    pub sha256: String,
    pub placed: Placed,
}

/// What became of a download at its name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Placed {
    /// It is there, and nothing else is left to say.
    There,
    /// It is there; the file that had the name is here now.
    Beside(PathBuf),
    /// Canvas sent the same file as last time (only its date moved), and the one there is that
    /// file with the student's changes: it stays, and the download was not needed. Nor is
    /// reading it: its text is known from before the changes (`Known::is_read`).
    Changed,
}

/// Give the finished download at `partial` (`sha256`) its name, `dest`. `known` is what PageLamp
/// knows of this file from last time. `partial` is left for the caller to remove when there is
/// nothing to write.
pub(crate) fn place(
    partial: &Path,
    dest: &Path,
    sha256: &str,
    known: Option<&Known>,
    trash: Option<&Trash>,
) -> io::Result<Placed> {
    match fs::symlink_metadata(dest) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::rename(partial, dest)?;
            return Ok(Placed::There);
        }
        Err(err) => return Err(err),
    }
    if sha256_of(dest).as_deref() == Some(sha256) {
        return Ok(Placed::There);
    }
    if known.is_some_and(|known| known.is_read && known.sha256 == sha256) && dest.is_file() {
        return Ok(Placed::Changed);
    }
    let aside = free_name(dest)?;
    fs::rename(dest, &aside)?;
    if let Err(err) = fs::rename(partial, dest) {
        // No new version after all: the file that was there gets its name back.
        return Err(match fs::rename(&aside, dest) {
            Ok(()) => err,
            Err(_) => io::Error::new(
                err.kind(),
                format!("{err}; your earlier copy is now {}", aside.display()),
            ),
        });
    }
    // Looked at only now, under its new name: what a program saved until the last moment
    // counts too.
    let known = known.map(|known| known.sha256.as_str());
    if is_unchanged(&aside, known) && to_trash(&aside, trash) {
        return Ok(Placed::There);
    }
    Ok(Placed::Beside(aside))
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
    if !is_unchanged(old, known) {
        return true;
    }
    if is_in(files_dir, old) {
        to_trash(old, trash);
    }
    false
}

/// Whether the Trash took the file (false: it stays where it is).
fn to_trash(file: &Path, trash: Option<&Trash>) -> bool {
    match trash.map(|trash| trash.put(file)) {
        Some(Ok(())) => true,
        Some(Err(reason)) => {
            tracing::warn!(target: "pagelamp::sync", "an old copy stays: {reason}");
            false
        }
        None => false,
    }
}

/// Whether the file at `path` still is what PageLamp downloaded (`known`), with nothing of the
/// student's in it or on it.
fn is_unchanged(path: &Path, known: Option<&str>) -> bool {
    known.is_some() && sha256_of(path).as_deref() == known && !has_notes(path)
}

/// Whether something was noted on the file without changing its bytes: tags, comments, and the
/// highlights and notes of some PDF readers are kept in its extended attributes.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn has_notes(path: &Path) -> bool {
    match xattr::list(path) {
        Ok(mut names) => names.any(|name| !is_of_the_system(&name.to_string_lossy())),
        Err(err) => err.kind() != ErrorKind::Unsupported,
    }
}

/// Windows keeps such notes in streams of the file, which aren't looked for: they go to the
/// Recycle Bin with it, and come back with it.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn has_notes(_: &Path) -> bool {
    false
}

/// Whether the system writes this attribute by itself, on a new file or when one is opened. A
/// name that should be here and isn't costs an extra copy, never a note.
#[cfg(target_os = "macos")]
fn is_of_the_system(attribute: &str) -> bool {
    matches!(
        attribute,
        "com.apple.provenance"
            | "com.apple.quarantine"
            | "com.apple.macl"
            | "com.apple.lastuseddate#PS"
    )
}

/// Programs write only in the `user` namespace.
#[cfg(target_os = "linux")]
fn is_of_the_system(attribute: &str) -> bool {
    !attribute.starts_with("user.")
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

    /// Last time, this was downloaded, and the student changed it before it was read (or it was
    /// put somewhere else).
    fn known(text: &str) -> Known {
        Known {
            sha256: sha(text),
            is_read: false,
        }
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
        let (bin, given) = trash(true);
        let placed = place(&partial, &dest, &sha("v2"), None, Some(&bin)).unwrap();
        assert_eq!(placed, Placed::Beside(f.path("501-a (my copy).pdf")));
        assert!(given.lock().unwrap().is_empty());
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
        let placed = place(&partial, &dest, &sha("v2"), Some(&known("v1")), None).unwrap();
        assert_eq!(placed, Placed::Beside(f.path("501-a (my copy 3)")));
        assert_eq!(f.read("501-a (my copy)"), "mine");
        assert_eq!(f.read("501-a (my copy 3)"), "changed");
    }

    #[test]
    fn the_students_file_gets_its_name_back_when_the_new_version_cant_be_written() {
        let f = Folder::new();
        let dest = f.write("501-a.pdf", "changed");
        let missing = f.path(PARTIAL_NAME);
        place(&missing, &dest, &sha("v2"), Some(&known("v1")), None).unwrap_err();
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
            let (bin, _) = trash(true);
            let placed =
                place(&partial, &dest, &sha("v2"), Some(&known("v1")), Some(&bin)).unwrap();
            let aside = f.path(&format!("{name} (my copy).pdf"));
            assert_eq!(placed, Placed::Beside(aside));
            assert_eq!(fs::read_to_string(dest).unwrap(), "v2");
        }
        assert_eq!(fs::read_to_string(elsewhere).unwrap(), "v1");
        assert!(f.path("501-a (my copy).pdf").is_symlink());
        assert!(f.path("502-b (my copy).pdf").is_dir());
    }

    /// Canvas sends the same file again. Is the one at the name that file with changes, and was
    /// its text read before them? Then it stays. Else a clean one has to take the name.
    #[test]
    fn a_changed_file_keeps_its_name_only_when_its_text_is_known() {
        let read = |text| Known {
            is_read: true,
            ..known(text)
        };
        for (last_time, stays) in [
            (read("v1"), true),
            (known("v1"), false),
            (read("v0"), false),
        ] {
            let f = Folder::new();
            let dest = f.write("501-a.pdf", "changed");
            let partial = f.write(PARTIAL_NAME, "v1");
            let placed = place(&partial, &dest, &sha("v1"), Some(&last_time), None).unwrap();
            let aside = f.path("501-a (my copy).pdf");
            assert_eq!(aside.exists(), !stays);
            if stays {
                assert_eq!(placed, Placed::Changed);
                assert_eq!(f.read("501-a.pdf"), "changed");
            } else {
                assert_eq!(placed, Placed::Beside(aside));
                assert_eq!(f.read("501-a.pdf"), "v1");
                assert_eq!(f.read("501-a (my copy).pdf"), "changed");
            }
        }
    }

    /// Nothing is deleted for good, not even what PageLamp downloaded itself.
    #[test]
    fn an_unchanged_copy_goes_to_the_trash_when_its_new_version_takes_the_name() {
        let f = Folder::new();
        let dest = f.write("501-a.pdf", "v1");
        let partial = f.write(PARTIAL_NAME, "v2");
        let (bin, given) = trash(true);
        let placed = place(&partial, &dest, &sha("v2"), Some(&known("v1")), Some(&bin)).unwrap();
        assert_eq!(placed, Placed::There);
        assert_eq!(given.lock().unwrap().len(), 1);
        assert_eq!(f.read("501-a.pdf"), "v2");
        assert!(!f.path("501-a (my copy).pdf").exists());

        // Without a Trash, or with one that refuses, it stays beside the new version.
        for bin in [None, Some(trash(false).0)] {
            let aside = f.path("501-a (my copy).pdf");
            let _ = fs::remove_file(&aside);
            f.write("501-a.pdf", "v1");
            let partial = f.write(PARTIAL_NAME, "v2");
            let placed = place(
                &partial,
                &dest,
                &sha("v2"),
                Some(&known("v1")),
                bin.as_ref(),
            )
            .unwrap();
            assert_eq!(placed, Placed::Beside(aside));
            assert_eq!(f.read("501-a.pdf"), "v2");
            assert_eq!(f.read("501-a (my copy).pdf"), "v1");
        }
    }

    /// Some PDF readers keep highlights and notes in the file's extended attributes, and so do
    /// file managers with tags and comments: the bytes stay the downloaded ones.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn notes_kept_beside_a_files_bytes_count_as_the_students_change() {
        let note = "user.demo_reader.notes";
        let f = Folder::new();
        let v1 = sha("v1");
        let dest = f.write("501-a.pdf", "v1");
        if let Err(err) = xattr::set(&dest, note, b"my highlights") {
            // Not every disk can keep them.
            eprintln!("skipped: {err}");
            return;
        }
        let (bin, given) = trash(true);
        let partial = f.write(PARTIAL_NAME, "v2");
        let placed = place(&partial, &dest, &sha("v2"), Some(&known("v1")), Some(&bin)).unwrap();
        let aside = f.path("501-a (my copy).pdf");
        assert_eq!(placed, Placed::Beside(aside.clone()));
        let kept = xattr::get(&aside, note).unwrap();
        assert_eq!(kept.as_deref(), Some(&b"my highlights"[..]));
        // The same for a copy under an old name.
        assert!(retire(&aside, &dest, &f.files(), Some(&v1), Some(&bin)));
        assert!(given.lock().unwrap().is_empty());
        // Only the date moved in Canvas: the file with the notes stays where it is.
        let partial = f.write(PARTIAL_NAME, "v1");
        let placed = place(&partial, &aside, &v1, Some(&known("v1")), Some(&bin)).unwrap();
        assert_eq!(placed, Placed::There);
        assert!(xattr::get(&aside, note).unwrap().is_some());
    }

    /// What macOS writes on a file that was downloaded or opened is nobody's note.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_systems_own_attributes_are_no_change() {
        let f = Folder::new();
        let dest = f.write("501-a.pdf", "v1");
        for name in ["com.apple.quarantine", "com.apple.lastuseddate#PS"] {
            xattr::set(&dest, name, b"0081;00000000;Demo;").unwrap();
        }
        assert!(is_unchanged(&dest, Some(&sha("v1"))));
        xattr::set(&dest, "com.apple.metadata:_kMDItemUserTags", b"demo").unwrap();
        assert!(!is_unchanged(&dest, Some(&sha("v1"))));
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
