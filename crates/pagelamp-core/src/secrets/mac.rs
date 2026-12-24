//! The macOS login keychain behind `shared`: an item with a list of programs that may read it.
//!
//! The list is made with functions that have been marked deprecated since macOS 10.10. There is no
//! other way to it: the newer keychain knows access groups instead, which need a provisioning
//! profile for each program, and a command-line program can't hold one.

use std::ffi::CString;
use std::fs;
use std::os::raw::c_char;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{PoisonError, RwLock, TryLockError};
use std::time::{Duration, Instant};

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, OSStatus, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use keyring::{Entry, Error, Result};
use security_framework::base::Error as MacError;
use security_framework::item::{
    ItemClass, ItemSearchOptions, ItemUpdateOptions, ItemUpdateValue, update_item,
};
use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement, SecStaticCode};
use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
use security_framework_sys::base::{errSecDuplicateItem, errSecItemNotFound};
use security_framework_sys::item::{
    kSecAttrAccount, kSecAttrLabel, kSecAttrService, kSecClass, kSecClassGenericPassword,
    kSecUseKeychain, kSecValueData,
};
use security_framework_sys::keychain_item::SecItemAdd;

use super::shared::{Added, Items};

// Not in security-framework-sys.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecAttrAccess: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    fn SecTrustedApplicationCreateFromPath(path: *const c_char, app: *mut CFTypeRef) -> OSStatus;
    fn SecAccessCreate(
        descriptor: CFStringRef,
        trusted: CFArrayRef,
        access: *mut CFTypeRef,
    ) -> OSStatus;
    fn SecCodeCopySigningInformation(
        code: CFTypeRef,
        flags: u32,
        information: *mut CFDictionaryRef,
    ) -> OSStatus;
}
/// `kSecCSSigningInformation`: the certificates and the team too.
const SIGNING_INFORMATION: u32 = 1 << 1;

/// The app's program and identifier, and those of the command that lies beside it.
const APP: (&str, &str) = ("pagelamp-desktop", "dev.pagelamp.desktop");
const COMMAND: (&str, &str) = ("pagelamp", "pagelamp");

fn check(status: OSStatus) -> std::result::Result<(), MacError> {
    if status == 0 {
        Ok(())
    } else {
        Err(MacError::from_code(status))
    }
}

/// The other of PageLamp's two programs.
#[derive(Debug, PartialEq, Eq)]
struct Other {
    /// What its signature is on: the program, or the app around it.
    code: PathBuf,
    program: PathBuf,
    identifier: &'static str,
}

/// Only inside an app, where both lie side by side. The command by itself knows of no app.
fn beside(program: &Path) -> Option<Other> {
    let folder = program.parent()?;
    let app = folder.parent()?.parent()?;
    if !folder.ends_with("Contents/MacOS") || app.extension()? != "app" {
        return None;
    }
    let (code, other) = match program.file_name()?.to_str()? {
        name if name == APP.0 => (folder.join(COMMAND.0), COMMAND),
        name if name == COMMAND.0 => (app.to_path_buf(), APP),
        _ => return None,
    };
    Some(Other {
        code,
        program: folder.join(other.0),
        identifier: other.1,
    })
}

/// Signed by this team with a certificate from Apple; `identifier` too, if given.
fn requirement(team: &str, identifier: Option<&str>) -> Option<String> {
    // Both go into a rule's text, so nothing that could end a string.
    let plain = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    if !plain(team) || !identifier.is_none_or(plain) {
        return None;
    }
    let mut rule = format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\"");
    if let Some(identifier) = identifier {
        rule.push_str(&format!(" and identifier \"{identifier}\""));
    }
    Some(rule)
}

/// The team that signed this program. `None` for a build without a team's signature.
fn own_team() -> Option<String> {
    let own = SecCode::for_self(Flags::NONE).ok()?;
    let mut information: CFDictionaryRef = ptr::null();
    // SAFETY: `own` is a valid code object, and the call sets `information` to a dictionary that is
    // ours to release, or fails.
    let information: CFDictionary<CFString, CFType> = unsafe {
        check(SecCodeCopySigningInformation(
            own.as_CFTypeRef(),
            SIGNING_INFORMATION,
            &mut information,
        ))
        .ok()?;
        CFDictionary::wrap_under_create_rule(information)
    };
    // SAFETY: a constant of the framework.
    let key = unsafe { CFString::wrap_under_get_rule(kSecCodeInfoTeamIdentifier) };
    let team = information.find(&key)?.downcast::<CFString>()?.to_string();
    let rule: SecRequirement = requirement(&team, None)?.parse().ok()?;
    own.check_validity(Flags::NONE, &rule).ok()?;
    Some(team)
}

/// The other program, if it is there, is what our team signed, and unchanged since. Anything else
/// is not put on an item's list, and then no item for both is made.
///
/// What remains: macOS takes the program's identity from the file at the time the list is made. A
/// program that runs as the same user and may write to the app could swap the file for that moment.
/// `add_item` checks before and after, which leaves it very little of one. Without a provisioning
/// profile for each program there is no way to name the identity itself.
fn other_program() -> Option<Other> {
    // Without symbolic links, as far as the app's folder; its own files are looked at below.
    let own = std::env::current_exe().ok()?.canonicalize().ok()?;
    let other = beside(&own)?;
    let rule: SecRequirement = requirement(&own_team()?, Some(other.identifier))?
        .parse()
        .ok()?;
    is_signed(&other, &rule).then_some(other)
}

fn is_signed(other: &Other, rule: &SecRequirement) -> bool {
    // Not a link to somewhere else.
    if !fs::symlink_metadata(&other.program).is_ok_and(|file| file.is_file()) {
        return false;
    }
    let Some(url) = CFURL::from_path(&other.code, other.code.is_dir()) else {
        return false;
    };
    // The whole program for every processor; not the app's other files, which don't run.
    let flags = Flags::CHECK_ALL_ARCHITECTURES | Flags::DO_NOT_VALIDATE_RESOURCES;
    SecStaticCode::from_path(&url, Flags::NONE)
        .and_then(|code| code.check_validity(flags, rule))
        .is_ok()
}

/// This program (`None`) or the one at `path`, as an entry for an item's list.
fn trusted(path: Option<&Path>) -> std::result::Result<CFType, MacError> {
    let path = path
        .map(|p| CString::new(p.as_os_str().as_bytes()))
        .transpose()
        .map_err(|_| MacError::from_code(security_framework_sys::base::errSecParam))?;
    let mut app: CFTypeRef = ptr::null();
    // SAFETY: `path` outlives the call; null stands for the calling program. The call sets `app` to
    // an object that is ours to release, or fails.
    unsafe {
        check(SecTrustedApplicationCreateFromPath(
            path.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            &mut app,
        ))?;
        Ok(CFType::wrap_under_create_rule(app))
    }
}

/// An item's list with this program and `other` on it.
fn access(name: &str, other: &Path) -> std::result::Result<CFType, MacError> {
    let programs = CFArray::from_CFTypes(&[trusted(None)?, trusted(Some(other))?]);
    let mut access: CFTypeRef = ptr::null();
    // SAFETY: both arguments outlive the call, which sets `access` to an object that is ours to
    // release, or fails.
    unsafe {
        check(SecAccessCreate(
            CFString::new(name).as_concrete_TypeRef(),
            programs.as_concrete_TypeRef(),
            &mut access,
        ))?;
        Ok(CFType::wrap_under_create_rule(access))
    }
}

/// Whether macOS may ask is one setting for the whole program. What must not ask turns it off and
/// holds this alone meanwhile; everything else shares it, so that nobody's question is lost.
static MAY_ASK: RwLock<()> = RwLock::new(());

/// How long a quiet read waits for the others. They take a moment, unless macOS is asking the
/// student for one of them: that can take as long as the student likes.
const QUIET_WAIT: Duration = Duration::from_secs(2);

fn asking<T>(does: impl FnOnce() -> T) -> T {
    let _shared = MAY_ASK.read().unwrap_or_else(PoisonError::into_inner);
    does()
}

/// `does` with macOS's questions turned off: where it would ask, it fails (`is_refusal`). Fails the
/// same way if a question is open for something else after `wait`.
fn unasked<T>(wait: Duration, does: impl FnOnce() -> Result<T>) -> Result<T> {
    let until = Instant::now() + wait;
    let _alone = loop {
        match MAY_ASK.try_write() {
            Ok(alone) => break alone,
            Err(TryLockError::Poisoned(alone)) => break alone.into_inner(),
            Err(TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(Error::NoStorageAccess("the keychain is in use".into()));
            }
        }
    };
    // Turned on again before others may go on: dropped first.
    let _quiet = SecKeychain::disable_user_interaction().map_err(failed)?;
    does()
}

/// The user's login keychain.
pub(super) struct LoginKeychain;

/// The student said no, or the keychain is locked or not there: `errSecUserCanceled`,
/// `errSecAuthFailed`, `errSecInteractionNotAllowed`, `errSecInteractionRequired`,
/// `errSecNotAvailable`, `errSecReadOnly`, `errSecNoSuchKeychain`, `errSecInvalidKeychain`,
/// `errSecNoDefaultKeychain`, and no permission to write.
fn is_refusal(code: OSStatus) -> bool {
    matches!(
        code,
        -128 | -25293 | -25308 | -25315 | -25291 | -25292 | -25294 | -25295 | -25307 | -61
    )
}

fn failed(err: MacError) -> Error {
    match err.code() {
        code if code == errSecItemNotFound => Error::NoEntry,
        _ => Error::PlatformFailure(Box::new(err)),
    }
}

impl LoginKeychain {
    /// The one `keyring` uses.
    fn keychain() -> std::result::Result<SecKeychain, MacError> {
        SecKeychain::default_for_domain(SecPreferencesDomain::User)
    }

    fn add_item(
        service: &str,
        account: &str,
        secret: &str,
    ) -> std::result::Result<Added, MacError> {
        let Some(other) = other_program() else {
            return Ok(Added::Not);
        };
        let Ok(access) = access(service, &other.code) else {
            return Ok(Added::Not);
        };
        if other_program().as_ref() != Some(&other) {
            return Ok(Added::Not);
        }
        let text = |s: &str| CFString::new(s).into_CFType();
        // SAFETY: constants of the framework.
        let item = unsafe {
            [
                (
                    kSecClass,
                    CFType::wrap_under_get_rule(kSecClassGenericPassword.cast()),
                ),
                (kSecUseKeychain, Self::keychain()?.as_CFType()),
                (kSecAttrAccess, access),
                (kSecAttrService, text(service)),
                (kSecAttrAccount, text(account)),
                (kSecAttrLabel, text(service)),
                (
                    kSecValueData,
                    CFData::from_buffer(secret.as_bytes()).into_CFType(),
                ),
            ]
            .map(|(key, value)| (CFString::wrap_under_get_rule(key), value))
        };
        let item = CFDictionary::from_CFType_pairs(&item);
        // SAFETY: `item` outlives the call; no result is asked for.
        match unsafe { SecItemAdd(item.as_concrete_TypeRef(), ptr::null_mut()) } {
            0 => Ok(Added::New),
            status if status == errSecDuplicateItem => Ok(Added::Exists),
            status if is_refusal(status) => Err(MacError::from_code(status)),
            // A macOS that takes no such item: as before, then.
            status => {
                tracing::info!("no keychain item for both programs (status {status})");
                Ok(Added::Not)
            }
        }
    }

    fn replace_item(
        service: &str,
        account: &str,
        secret: &str,
    ) -> std::result::Result<(), MacError> {
        let keychains = [Self::keychain()?];
        let mut item = ItemSearchOptions::new();
        item.keychains(&keychains)
            .class(ItemClass::generic_password())
            .service(service)
            .account(account);
        let mut change = ItemUpdateOptions::new();
        change.set_value(ItemUpdateValue::Data(CFData::from_buffer(
            secret.as_bytes(),
        )));
        update_item(&item, &change)
    }
}

impl Items for LoginKeychain {
    fn add(&self, service: &str, account: &str, secret: &str) -> Result<Added> {
        asking(|| Self::add_item(service, account, secret)).map_err(failed)
    }
    fn replace(&self, service: &str, account: &str, secret: &str) -> Result<()> {
        asking(|| Self::replace_item(service, account, secret)).map_err(failed)
    }
    fn put(&self, service: &str, account: &str, secret: &str) -> Result<()> {
        asking(|| Entry::new(service, account)?.set_password(secret))
    }
    fn read(&self, service: &str, account: &str) -> Result<String> {
        asking(|| Entry::new(service, account)?.get_password())
    }
    fn read_unasked(&self, service: &str, account: &str) -> Result<String> {
        unasked(QUIET_WAIT, || Entry::new(service, account)?.get_password())
    }
    fn delete(&self, service: &str, account: &str) -> Result<()> {
        asking(|| Entry::new(service, account)?.delete_credential())
    }
    fn delete_unasked(&self, service: &str, account: &str) -> Result<()> {
        // A question may be open for as long as the student likes: don't wait for it.
        unasked(Duration::ZERO, || {
            Entry::new(service, account)?.delete_credential()
        })
    }
    fn refused(&self, err: &Error) -> bool {
        match err {
            Error::NoStorageAccess(_) => true,
            Error::PlatformFailure(err) => err
                .downcast_ref::<MacError>()
                .is_some_and(|err| is_refusal(err.code())),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Never the keychain: only which program is named, and by what rule.

    use super::*;

    #[test]
    fn each_program_knows_the_other_inside_an_app_only() {
        let at = |path: &str| beside(Path::new(path));
        let folder = Path::new("/Applications/PageLamp.app/Contents/MacOS");
        assert_eq!(
            at("/Applications/PageLamp.app/Contents/MacOS/pagelamp-desktop"),
            Some(Other {
                code: folder.join("pagelamp"),
                program: folder.join("pagelamp"),
                identifier: "pagelamp",
            })
        );
        assert_eq!(
            at("/Applications/PageLamp.app/Contents/MacOS/pagelamp"),
            Some(Other {
                code: "/Applications/PageLamp.app".into(),
                program: folder.join("pagelamp-desktop"),
                identifier: "dev.pagelamp.desktop",
            })
        );
        for elsewhere in [
            "/usr/local/bin/pagelamp",
            "/Users/demo/PageLamp/Contents/MacOS/pagelamp",
            "/Applications/PageLamp.app/Contents/Helpers/pagelamp",
            "/Applications/PageLamp.app/Contents/MacOS/something-else",
            "pagelamp",
        ] {
            assert_eq!(at(elsewhere), None, "{elsewhere}");
        }
    }

    /// With programs that macOS itself brings, signed by Apple.
    #[test]
    fn a_changed_program_or_a_link_to_one_is_not_named() {
        let folder = tempfile::tempdir().unwrap();
        let other = |name: &str| Other {
            code: folder.path().join(name),
            program: folder.path().join(name),
            identifier: "com.apple.ls",
        };
        let rule = |text: &str| text.parse::<SecRequirement>().unwrap();
        let apples = rule("anchor apple and identifier \"com.apple.ls\"");
        fs::copy("/bin/ls", folder.path().join("whole")).unwrap();
        assert!(is_signed(&other("whole"), &apples));
        assert!(!is_signed(
            &other("whole"),
            &rule("identifier \"pagelamp\"")
        ));
        assert!(!is_signed(&other("missing"), &apples));
        std::os::unix::fs::symlink("/bin/ls", folder.path().join("link")).unwrap();
        assert!(!is_signed(&other("link"), &apples));
        // One byte of the program itself, the signature untouched.
        let mut bytes = fs::read("/bin/ls").unwrap();
        let text = b"usage: ls";
        let at = bytes.windows(text.len()).position(|w| w == text).unwrap();
        bytes[at] = b'U';
        fs::write(folder.path().join("changed"), bytes).unwrap();
        assert!(!is_signed(&other("changed"), &apples));
    }

    #[test]
    fn a_no_is_told_from_other_failures() {
        let refused = |code| {
            let err = MacError::from_code(code);
            LoginKeychain.refused(&Error::PlatformFailure(Box::new(err)))
        };
        for no in [-128, -25293, -25308, -25291] {
            assert!(refused(no), "{no}");
        }
        assert!(!refused(-50) && !refused(-25299));
        assert!(LoginKeychain.refused(&Error::NoStorageAccess("locked".into())));
        assert!(!LoginKeychain.refused(&Error::NoEntry));
        assert!(matches!(
            failed(MacError::from_code(errSecItemNotFound)),
            Error::NoEntry
        ));
    }

    /// Only macOS's setting for this program; no keychain is opened.
    #[test]
    fn questions_are_off_only_while_something_reads_unasked() {
        let may_ask = || SecKeychain::user_interaction_allowed().unwrap();
        assert!(may_ask());
        assert!(!unasked(Duration::ZERO, || Ok(may_ask())).unwrap());
        assert!(may_ask());
        // Also after a failure.
        assert!(unasked::<()>(Duration::ZERO, || Err(Error::NoEntry)).is_err());
        assert!(may_ask());
        // While something else may be asking the student, it waits a little, then gives up as
        // where macOS would ask. Nothing is read, and the other one keeps its question.
        asking(|| {
            let started = Instant::now();
            let wait = Duration::from_millis(60);
            let found = unasked::<()>(wait, || panic!("read while another may be asking"));
            assert!(LoginKeychain.refused(&found.unwrap_err()));
            assert!(started.elapsed() >= wait);
            assert!(may_ask());
        });
        // One that takes a moment only is waited for.
        std::thread::scope(|scope| {
            let (begun, wait_for) = std::sync::mpsc::channel();
            scope.spawn(move || {
                asking(|| {
                    begun.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(50));
                })
            });
            wait_for.recv().unwrap();
            assert!(!unasked(QUIET_WAIT, || Ok(may_ask())).unwrap());
        });
    }

    #[test]
    fn the_rule_names_the_team_and_nothing_can_slip_into_it() {
        assert_eq!(
            requirement("ABCDE12345", Some("dev.pagelamp.desktop")).unwrap(),
            "anchor apple generic and certificate leaf[subject.OU] = \"ABCDE12345\" and \
             identifier \"dev.pagelamp.desktop\""
        );
        for team in ["", "A\" or anchor apple", "A B"] {
            assert_eq!(requirement(team, None), None, "{team}");
        }
        assert_eq!(requirement("ABCDE12345", Some("")), None);
        // macOS can read it.
        let rule = requirement("ABCDE12345", Some("pagelamp")).unwrap();
        assert!(rule.parse::<SecRequirement>().is_ok());
    }

    #[test]
    fn a_build_without_a_teams_signature_names_nobody() {
        // The test program itself: signed by the linker at most.
        assert_eq!(own_team(), None);
        assert_eq!(other_program(), None);
        // So no item for both, and the keychain isn't even looked at.
        let added = LoginKeychain::add_item("dev.pagelamp.test", "nobody", "nothing");
        assert_eq!(added.unwrap(), Added::Not);
    }

    #[test]
    fn a_list_can_be_made_without_a_keychain() {
        assert!(access("dev.pagelamp.test", &std::env::current_exe().unwrap()).is_ok());
        assert!(access("dev.pagelamp.test", Path::new("/nowhere/pagelamp")).is_err());
    }
}
