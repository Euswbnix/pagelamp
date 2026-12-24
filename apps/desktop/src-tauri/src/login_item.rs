//! Where the login item starts PageLamp from. The autostart plugin writes the program's path into
//! it once, as it is turned on. Two things go wrong with that:
//!
//! - PageLamp was opened from its disk image, or macOS runs it from a temporary copy (an app
//!   that was downloaded and never moved in Finder: "App Translocation"). That place is gone after
//!   a restart, so no login item is made from there (`passing`): Settings asks the student to move
//!   PageLamp to Applications, and the first start from a lasting place makes the item.
//! - PageLamp was moved later. A start from the new place writes its path into the item (`moved`)
//!   and leaves everything else in it as it is: what the student turned off stays off.
//!
//! And on macOS the item says which app it belongs to (`plist_of_app`), which the plugin leaves out.
//!
//! On macOS and Linux the item is a file of our own. On Windows it is a value in the registry, and
//! the installer puts PageLamp in one place; but the plugin writes the path without quotes, which a
//! space in it needs (`C:\\Users\\Jane Doe\\…`: Windows would try `C:\\Users\\Jane` first), and it fails
//! where the user has no key for such values yet, as on a new account (`make_room`).

use std::path::{Path, PathBuf};

/// What a start does about the login item, while running in the background is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtStart {
    Nothing,
    /// The student asked for it where none could be made.
    Make,
    /// It is there: see that it starts this PageLamp.
    Follow,
}

/// `passing`: this PageLamp runs from a place that won't last. `waits`: it was asked for and
/// couldn't be made. `there`: the item exists; one that is gone was removed, and stays so.
pub fn at_start(passing: bool, waits: bool, there: bool) -> AtStart {
    match (passing, waits, there) {
        (true, ..) => AtStart::Nothing,
        (false, true, _) => AtStart::Make,
        (false, false, true) => AtStart::Follow,
        (false, false, false) => AtStart::Nothing,
    }
}

/// The program as the login item names it (the autostart plugin's own choice).
pub fn program() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(image) = std::env::var_os("APPIMAGE") {
        return Some(image.into());
    }
    let program = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    let program = program.canonicalize().ok()?;
    Some(program)
}

/// Whether PageLamp runs from a disk image or a temporary copy macOS made of it. Both are mounted
/// read-only; the folders an app is installed in never are.
#[cfg(target_os = "macos")]
pub fn passing() -> bool {
    program().is_some_and(|program| read_only(&program))
}

/// Elsewhere there is no such place.
#[cfg(not(target_os = "macos"))]
pub fn passing() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn read_only(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut found = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` ends with a zero byte and outlives the call; `found` is only read after the
    // call says that it filled it in.
    unsafe {
        libc::statfs(path.as_ptr(), found.as_mut_ptr()) == 0
            && found.assume_init().f_flags & libc::MNT_RDONLY as u32 != 0
    }
}

/// The login item's file, as the autostart plugin names it. `None` where there is none.
#[cfg(not(windows))]
pub fn file(home: &Path, identifier: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(home.join(format!("Library/LaunchAgents/{identifier}.plist")))
    } else if cfg!(target_os = "linux") {
        Some(home.join(format!(
            ".config/autostart/{}.desktop",
            pagelamp_core::brand::PRODUCT_NAME
        )))
    } else {
        None
    }
}

/// Windows: the user's programs that start at login.
#[cfg(windows)]
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Before the plugin makes the item: it opens the registry's key and doesn't make it. One that is
/// there stays as it is.
#[cfg(windows)]
pub fn make_room() -> windows_registry::Result<()> {
    windows_registry::CURRENT_USER.create(RUN_KEY).map(drop)
}

/// Whether the value is there, whatever Windows keeps beside it.
#[cfg(windows)]
pub fn value_there() -> bool {
    windows_registry::CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string(pagelamp_core::brand::PRODUCT_NAME))
        .is_ok()
}

/// Windows: `follow` for the value the plugin writes. What Windows keeps beside it (whether the
/// student turned the item off in the Task Manager) isn't touched.
#[cfg(windows)]
pub fn follow_value(program: &Path) -> windows_registry::Result<bool> {
    follow_value_in(RUN_KEY, pagelamp_core::brand::PRODUCT_NAME, program)
}

#[cfg(windows)]
fn follow_value_in(key: &str, name: &str, program: &Path) -> windows_registry::Result<bool> {
    let key = windows_registry::CURRENT_USER
        .options()
        .read()
        .write()
        .open(key)?;
    let command = run_command(&program.display().to_string());
    if key.get_string(name)? == command {
        return Ok(false);
    }
    key.set_string(name, command)?;
    Ok(true)
}

/// What Windows runs at login: the program in quotes (a path there can't have one), and our
/// argument.
#[cfg(any(windows, test))]
fn run_command(program: &str) -> String {
    format!("\"{program}\" {}", crate::background::HIDDEN_ARG)
}

/// Sees that the item in `file` starts `program`, and on macOS that it belongs to the app; whether
/// it had to be changed. Also right after it was made: the plugin writes the path as it is, and a
/// `&` or a space in it needs more.
#[cfg(not(windows))]
pub fn follow(file: &Path, program: &Path) -> std::io::Result<bool> {
    let text = std::fs::read_to_string(file)?;
    let Some(program) = program.to_str() else {
        return Ok(false);
    };
    let changed = if cfg!(target_os = "macos") {
        let named = plist_for(&text, program);
        // The plugin names the file after the app's identifier.
        let identifier = file.file_stem().and_then(|stem| stem.to_str());
        identifier
            .and_then(|id| plist_of_app(named.as_deref().unwrap_or(&text), id))
            .or(named)
    } else {
        desktop_entry_for(&text, program)
    };
    let Some(changed) = changed else {
        return Ok(false);
    };
    // In one step: a login meanwhile finds the old item or the new one.
    let beside = file.with_extension("new");
    std::fs::write(&beside, changed)?;
    std::fs::rename(&beside, file)?;
    Ok(true)
}

/// A LaunchAgent with `program` as what it starts. `None` if it says so already, or isn't laid out
/// as the plugin writes it.
#[cfg(any(not(windows), test))]
fn plist_for(text: &str, program: &str) -> Option<String> {
    const BEFORE: &str = "<array><string>";
    let escaped = program
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    replaced(text, BEFORE, "</string>", &escaped)
}

/// A LaunchAgent that says which app it belongs to. Without that, macOS names whoever signed the
/// program: "Software from “…” can run in the background", as the item appears, and in System
/// Settings → Login Items. `None` if it says so already, or isn't laid out as the plugin writes it.
#[cfg(any(not(windows), test))]
fn plist_of_app(text: &str, identifier: &str) -> Option<String> {
    const KEY: &str = "<key>AssociatedBundleIdentifiers</key>";
    let at = text.find("<key>ProgramArguments</key>")?;
    (!text.contains(KEY)).then(|| {
        let (before, after) = text.split_at(at);
        format!("{before}{KEY}\n  <string>{identifier}</string>\n  {after}")
    })
}

/// The same for an XDG autostart entry (its `Exec=` line, with our argument at the end).
#[cfg(any(not(windows), test))]
fn desktop_entry_for(text: &str, program: &str) -> Option<String> {
    let end = format!(" {}\n", crate::background::HIDDEN_ARG);
    replaced(text, "\nExec=", &end, &exec_argument(program))
}

/// `text` with what stands between the first `before` and the next `after` replaced by `by`.
#[cfg(any(not(windows), test))]
fn replaced(text: &str, before: &str, after: &str, by: &str) -> Option<String> {
    let start = text.find(before)? + before.len();
    let end = start + text[start..].find(after)?;
    (&text[start..end] != by).then(|| format!("{}{by}{}", &text[..start], &text[end..]))
}

/// A path as an argument of `Exec=` (Desktop Entry Specification): in quotes if it has a character
/// that means something there, and `%` doubled. The backslashes of the quoting are doubled once
/// more, as in every value of such a file.
#[cfg(any(not(windows), test))]
fn exec_argument(program: &str) -> String {
    let doubled = program.replace('%', "%%");
    let plain = |c: char| c.is_alphanumeric() || "/._-+,:@%".contains(c);
    if doubled.chars().all(plain) {
        return doubled;
    }
    let mut quoted = String::from("\"");
    for c in doubled.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As auto-launch 0.5 writes them.
    fn agent(program: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD \
             PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist \
             version=\"1.0\">\n  <dict>\n  <key>Label</key>\n  <string>dev.pagelamp.desktop\
             </string>\n  <key>ProgramArguments</key>\n  <array><string>{program}</string><string>\
             --hidden</string></array>\n  <key>RunAtLoad</key>\n  <true/>\n  </dict>\n</plist>"
        )
    }
    fn entry(exec: &str, more: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nVersion=1.0\nName=PageLamp\nComment=PageLamp\
             startup script\nExec={exec} --hidden\nStartupNotify=false\nTerminal=false{more}"
        )
    }

    #[test]
    fn a_start_makes_the_item_only_where_it_was_asked_for_and_not_from_a_passing_place() {
        use AtStart::*;
        for (passing, waits, there, does) in [
            // From the disk image: whatever there is stays as it is.
            (true, false, false, Nothing),
            (true, true, false, Nothing),
            (true, false, true, Nothing),
            (true, true, true, Nothing),
            // From a lasting place, for the first time.
            (false, true, false, Make),
            (false, true, true, Make),
            (false, false, true, Follow),
            // The student removed it.
            (false, false, false, Nothing),
        ] {
            let found = at_start(passing, waits, there);
            assert_eq!(found, does, "{passing} {waits} {there}");
        }
    }

    #[test]
    fn a_moved_app_is_written_into_the_agent_and_nothing_else_changes() {
        let old = "/Users/demo/Downloads/PageLamp.app/Contents/MacOS/pagelamp-desktop";
        let new = "/Applications/PageLamp.app/Contents/MacOS/pagelamp-desktop";
        assert_eq!(plist_for(&agent(old), new), Some(agent(new)));
        assert_eq!(plist_for(&agent(new), new), None);
        // A folder's name that XML would trip over, which the plugin writes as it is.
        let odd = "/Users/demo/R&D <new>/PageLamp.app/Contents/MacOS/pagelamp-desktop";
        let escaped =
            "/Users/demo/R&amp;D &lt;new&gt;/PageLamp.app/Contents/MacOS/pagelamp-desktop";
        assert_eq!(plist_for(&agent(odd), odd), Some(agent(escaped)));
        assert_eq!(plist_for(&agent(escaped), odd), None);
        // Not one of ours.
        assert_eq!(plist_for("<plist><dict/></plist>", new), None);
        assert_eq!(plist_for("", new), None);
    }

    #[test]
    fn a_moved_image_is_written_into_the_entry_and_what_was_turned_off_stays_off() {
        let off = "\nHidden=true\nX-GNOME-Autostart-enabled=false\n";
        let old = "/home/demo/Downloads/PageLamp_0.3.0_amd64.AppImage";
        let new = "/home/demo/Apps/PageLamp_0.3.0_amd64.AppImage";
        for more in ["", off] {
            let changed = desktop_entry_for(&entry(old, more), new);
            assert_eq!(changed, Some(entry(new, more)));
            assert_eq!(desktop_entry_for(&entry(new, more), new), None);
        }
        // A space ends an argument there: the plugin's own line would start "/home/demo/My".
        let spaced = "/home/demo/My Apps/PageLamp.AppImage";
        let quoted = "\"/home/demo/My Apps/PageLamp.AppImage\"";
        let written = desktop_entry_for(&entry(spaced, ""), spaced);
        assert_eq!(written, Some(entry(quoted, "")));
        assert_eq!(desktop_entry_for(&entry(quoted, ""), spaced), None);
        assert_eq!(
            desktop_entry_for("[Desktop Entry]\nName=Other\n", new),
            None
        );
    }

    #[test]
    fn a_path_is_quoted_as_the_specification_asks() {
        for (path, argument) in [
            (
                "/opt/PageLamp/pagelamp-desktop",
                "/opt/PageLamp/pagelamp-desktop",
            ),
            ("/home/demo/课程/PageLamp", "/home/demo/课程/PageLamp"),
            ("/home/demo/100%/PageLamp", "/home/demo/100%%/PageLamp"),
            ("/home/demo/a b", "\"/home/demo/a b\""),
            // Quoted with one backslash, which the file's own rule doubles.
            ("/home/demo/$x", r#""/home/demo/\\$x""#),
            (r"/home/demo/a\b", r#""/home/demo/a\\\\b""#),
        ] {
            assert_eq!(exec_argument(path), argument);
        }
    }

    #[test]
    fn windows_gets_the_path_in_quotes() {
        let program = r"C:\Users\Jane Doe\AppData\Local\PageLamp\pagelamp-desktop.exe";
        assert_eq!(
            run_command(program),
            r#""C:\Users\Jane Doe\AppData\Local\PageLamp\pagelamp-desktop.exe" --hidden"#
        );
    }

    /// In a key of the test's own, never the one Windows reads at a login.
    #[test]
    #[cfg(windows)]
    fn the_value_follows_the_program_and_is_never_made() {
        let user = windows_registry::CURRENT_USER;
        let path = format!("Software\\PageLamp test {}", std::process::id());
        let program = Path::new(r"C:\Users\Jane Doe\PageLamp\pagelamp-desktop.exe");
        // Neither the key nor the value is there: nothing is made.
        assert!(follow_value_in(&path, "PageLamp", program).is_err());
        let key = user.create(&path).unwrap();
        assert!(follow_value_in(&path, "PageLamp", program).is_err());
        assert!(key.get_string("PageLamp").is_err());
        // As the plugin writes it.
        key.set_string("PageLamp", format!("{} --hidden", program.display()))
            .unwrap();
        let followed = follow_value_in(&path, "PageLamp", program);
        let now = key.get_string("PageLamp");
        let again = follow_value_in(&path, "PageLamp", program);
        user.remove_tree(&path).unwrap();
        assert!(followed.unwrap());
        assert_eq!(now.unwrap(), run_command(&program.display().to_string()));
        assert!(!again.unwrap(), "it says so already");
    }

    #[test]
    fn the_app_is_written_before_the_program_and_once() {
        let item = agent("/Applications/PageLamp.app/Contents/MacOS/pagelamp-desktop");
        let tied = plist_of_app(&item, "dev.pagelamp.test").unwrap();
        let key =
            "<key>AssociatedBundleIdentifiers</key>\n  <string>dev.pagelamp.test</string>\n  ";
        assert_eq!(
            tied,
            item.replace(
                "<key>ProgramArguments</key>",
                &format!("{key}<key>ProgramArguments</key>")
            )
        );
        assert_eq!(plist_of_app(&tied, "dev.pagelamp.test"), None);
        // Not one of ours.
        assert_eq!(plist_of_app("<plist><dict/></plist>", "x"), None);
    }

    /// macOS then names PageLamp, not whoever signed it.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_launch_agent_says_which_app_it_belongs_to() {
        let program = "/Applications/PageLamp.app/Contents/MacOS/pagelamp-desktop";
        let folder = tempfile::tempdir().unwrap();
        let item = folder.path().join("dev.pagelamp.test.plist");
        // One that an earlier build made, for the same program.
        std::fs::write(&item, agent(program)).unwrap();
        assert!(follow(&item, Path::new(program)).unwrap());
        let read = plist::Value::from_file(&item).unwrap();
        let of = |key: &str| read.as_dictionary().unwrap().get(key).cloned();
        assert_eq!(
            of("AssociatedBundleIdentifiers"),
            Some("dev.pagelamp.test".into())
        );
        let arguments = of("ProgramArguments").unwrap().into_array().unwrap();
        assert_eq!(arguments, [program.into(), "--hidden".into()]);
        assert_eq!(of("RunAtLoad"), Some(true.into()));
        assert!(!follow(&item, Path::new(program)).unwrap(), "once");
    }

    /// The file in a folder of the test's own, never this computer's login items.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn the_file_follows_the_program_in_one_step() {
        let home = tempfile::tempdir().unwrap();
        let item = file(home.path(), "dev.pagelamp.test").unwrap();
        let program = Path::new("/somewhere/else/pagelamp-desktop");
        // None there: nothing is made.
        assert!(follow(&item, program).is_err());
        assert!(!item.exists());
        std::fs::create_dir_all(item.parent().unwrap()).unwrap();
        let written = |path: &str| {
            if cfg!(target_os = "macos") {
                agent(path)
            } else {
                entry(path, "")
            }
        };
        std::fs::write(&item, written("/old/pagelamp-desktop")).unwrap();
        assert!(follow(&item, program).unwrap());
        let now = std::fs::read_to_string(&item).unwrap();
        let moved = written("/somewhere/else/pagelamp-desktop");
        if cfg!(target_os = "macos") {
            assert_eq!(
                Some(&now),
                plist_of_app(&moved, "dev.pagelamp.test").as_ref()
            );
        } else {
            assert_eq!(now, moved);
        }
        assert!(!follow(&item, program).unwrap(), "it says so already");
        let left = std::fs::read_dir(item.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "no copy stays beside it");
    }

    /// macOS's own system volume is mounted read-only, as a disk image is; a home folder isn't.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_read_only_volume_is_a_passing_place() {
        assert!(read_only(Path::new("/bin/ls")));
        assert!(!read_only(tempfile::tempdir().unwrap().path()));
        assert!(!read_only(Path::new("/Applications")));
        assert!(!read_only(Path::new("/nowhere/at/all")));
    }
}
