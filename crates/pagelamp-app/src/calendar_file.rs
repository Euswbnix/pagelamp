//! Writing an exported calendar where the student chose (`App::save_calendar_ics`).

use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// The number of the next temporary file of this process.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` to `path`: a new temporary file next to it (readable by the student alone on
/// macOS and Linux), then renamed over it, so a file that was there is replaced whole or not at
/// all. Each call has a temporary file of its own, with a short name (the target's name, near
/// the longest a name can be, isn't in it), and removes only that one when anything fails.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if path.file_name().is_none() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "no file name"));
    }
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let (temp, mut file) = new_temp(folder)?;
    let written = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// A new file in `folder` that no one else has: `.pagelamp-<process>-<n>.tmp`, the next name
/// when one is there already (another process's that had the same id, say).
fn new_temp(folder: &Path) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    let mut tries = 0;
    loop {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = folder.join(format!(".pagelamp-{}-{n}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::write_private;

    #[test]
    fn a_file_is_written_whole_and_replaces_one_that_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("PageLamp.ics");
        std::fs::write(&path, "old text that is longer than the new one").unwrap();
        write_private(&path, b"BEGIN:VCALENDAR\r\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"BEGIN:VCALENDAR\r\n");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["PageLamp.ics"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    fn names_in(folder: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Two saves to the same file at once, in one process: each has its own temporary file, and
    /// the file is one of the two, whole.
    #[test]
    fn two_writes_at_once_each_write_their_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("PageLamp.ics");
        let texts: Vec<Vec<u8>> = (0..8u8).map(|n| vec![b'a' + n; 200_000]).collect();
        std::thread::scope(|scope| {
            for text in &texts {
                let path = &path;
                scope.spawn(move || write_private(path, text).unwrap());
            }
        });
        let written = std::fs::read(&path).unwrap();
        assert!(texts.contains(&written), "{} bytes", written.len());
        assert_eq!(names_in(dir.path()), ["PageLamp.ics"]);
    }

    /// A name near the longest a file can have, and a temporary file someone else left that has
    /// the next name: both are fine, and that file stays.
    #[test]
    fn a_long_name_and_a_file_left_by_another_are_fine() {
        let dir = tempfile::tempdir().unwrap();
        let long = format!("{}.ics", "a".repeat(250));
        write_private(&dir.path().join(&long), b"text").unwrap();
        let next = super::NEXT_TEMP.load(std::sync::atomic::Ordering::Relaxed);
        let theirs: Vec<String> = (next..next + 8)
            .map(|n| format!(".pagelamp-{}-{n}.tmp", std::process::id()))
            .collect();
        for name in &theirs {
            std::fs::write(dir.path().join(name), "theirs").unwrap();
        }
        write_private(&dir.path().join("PageLamp.ics"), b"mine").unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("PageLamp.ics")).unwrap(),
            b"mine"
        );
        for name in &theirs {
            assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), b"theirs");
        }
        let mut expected: Vec<String> = theirs.clone();
        expected.extend(["PageLamp.ics".to_string(), long]);
        expected.sort();
        assert_eq!(names_in(dir.path()), expected);
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should go: the rename fails.
        let path = dir.path().join("taken.ics");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), "kept").unwrap();
        assert!(write_private(&path, b"text").is_err());
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["taken.ics"]);
        assert!(write_private(&dir.path().join("missing").join("a.ics"), b"text").is_err());
    }
}
