//! The macOS login keychain behind `shared`: an item with a list of programs that may read it.
//!
//! The list is made with functions that have been marked deprecated since macOS 10.10. There is no
//! other way to it: the newer keychain knows access groups instead, which need a provisioning
//! profile for each program, and a command-line program can't hold one.

use std::ffi::CString;
use std::os::raw::c_char;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{PoisonError, RwLock};

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, OSStatus, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use keyring::{Entry, Error, Result};
use security_framework::base::Error as MacError;
use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement, SecStaticCode};
use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
use security_framework_sys::base::errSecDuplicateItem;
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

/// The other of PageLamp's two programs: where it lies and the identifier it is signed with. Only
/// inside an app, where both lie side by side. The command by itself knows of no app, but its
/// signature is that of the one inside, so an item that names one names the other.
fn beside(program: &Path) -> Option<(PathBuf, &'static str)> {
    let folder = program.parent()?;
    let app = folder.parent()?.parent()?;
    if !folder.ends_with("Contents/MacOS") || app.extension()? != "app" {
        return None;
    }
    match program.file_name()?.to_str()? {
        name if name == APP.0 => Some((folder.join(COMMAND.0), COMMAND.1)),
        // The app's signature covers the whole folder.
        name if name == COMMAND.0 => Some((app.to_path_buf(), APP.1)),
        _ => None,
    }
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

/// The other program, if it is there and signed by the same team as this one. Anything else is not
/// put on an item's list: a build without a signature stores items for itself, as before.
fn other_program() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?.canonicalize().ok()?;
    let (path, identifier) = beside(&own)?;
    let rule: SecRequirement = requirement(&own_team()?, Some(identifier))?.parse().ok()?;
    let url = CFURL::from_path(&path, path.is_dir())?;
    // Whose signature it is, not whether every file is unchanged: macOS checks a program itself
    // when it asks for the item.
    SecStaticCode::from_path(&url, Flags::NONE)
        .ok()?
        .check_validity(Flags::BASIC_VALIDATE_ONLY, &rule)
        .ok()?;
    Some(path)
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

/// Whether macOS may ask is one setting for the whole program. `delete_unasked` turns it off and
/// holds this alone meanwhile; everything else shares it, so that nobody's question is lost.
static MAY_ASK: RwLock<()> = RwLock::new(());

fn asking<T>(does: impl FnOnce() -> T) -> T {
    let _shared = MAY_ASK.read().unwrap_or_else(PoisonError::into_inner);
    does()
}

/// The user's login keychain.
pub(super) struct LoginKeychain;

impl LoginKeychain {
    fn add_item(
        service: &str,
        account: &str,
        secret: &str,
    ) -> std::result::Result<Added, MacError> {
        // The one `keyring` reads from.
        let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User)?;
        let text = |s: &str| CFString::new(s).into_CFType();
        // SAFETY: constants of the framework.
        let mut item = unsafe {
            vec![
                (
                    kSecClass,
                    CFType::wrap_under_get_rule(kSecClassGenericPassword.cast()),
                ),
                (kSecUseKeychain, keychain.as_CFType()),
                (kSecAttrService, text(service)),
                (kSecAttrAccount, text(account)),
                (kSecAttrLabel, text(service)),
                (
                    kSecValueData,
                    CFData::from_buffer(secret.as_bytes()).into_CFType(),
                ),
            ]
        };
        // Without another program the list is macOS's own: the program that stores the item.
        if let Some(other) = other_program() {
            // SAFETY: a constant of the framework.
            item.push((unsafe { kSecAttrAccess }, access(service, &other)?));
        }
        let item: Vec<(CFString, CFType)> = item
            .into_iter()
            // SAFETY: the keys are constants of the framework.
            .map(|(key, value)| (unsafe { CFString::wrap_under_get_rule(key) }, value))
            .collect();
        let item = CFDictionary::from_CFType_pairs(&item);
        // SAFETY: `item` outlives the call; no result is asked for.
        match unsafe { SecItemAdd(item.as_concrete_TypeRef(), ptr::null_mut()) } {
            status if status == errSecDuplicateItem => Ok(Added::Exists),
            status => check(status).map(|()| Added::New),
        }
    }
}

impl Items for LoginKeychain {
    fn add(&self, service: &str, account: &str, secret: &str) -> Result<Added> {
        asking(|| Self::add_item(service, account, secret))
            .map_err(|err| Error::PlatformFailure(Box::new(err)))
    }
    fn put(&self, service: &str, account: &str, secret: &str) -> Result<()> {
        asking(|| Entry::new(service, account)?.set_password(secret))
    }
    fn read(&self, service: &str, account: &str) -> Result<String> {
        asking(|| Entry::new(service, account)?.get_password())
    }
    fn delete(&self, service: &str, account: &str) -> Result<()> {
        asking(|| Entry::new(service, account)?.delete_credential())
    }
    fn delete_unasked(&self, service: &str, account: &str) -> Result<()> {
        // A question may be open for as long as the student likes: don't wait for it.
        let Ok(_alone) = MAY_ASK.try_write() else {
            return Err(Error::PlatformFailure("the keychain is in use".into()));
        };
        let _quiet = SecKeychain::disable_user_interaction()
            .map_err(|err| Error::PlatformFailure(Box::new(err)))?;
        Entry::new(service, account)?.delete_credential()
    }
}

#[cfg(test)]
mod tests {
    //! Never the keychain: only which program is named, and by what rule.

    use super::*;

    #[test]
    fn each_program_knows_the_other_inside_an_app_only() {
        let at = |path: &str| beside(Path::new(path));
        assert_eq!(
            at("/Applications/PageLamp.app/Contents/MacOS/pagelamp-desktop"),
            Some((
                "/Applications/PageLamp.app/Contents/MacOS/pagelamp".into(),
                "pagelamp"
            ))
        );
        assert_eq!(
            at("/Applications/PageLamp.app/Contents/MacOS/pagelamp"),
            Some(("/Applications/PageLamp.app".into(), "dev.pagelamp.desktop"))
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
    }

    #[test]
    fn a_list_can_be_made_without_a_keychain() {
        assert!(access("dev.pagelamp.test", &std::env::current_exe().unwrap()).is_ok());
        assert!(access("dev.pagelamp.test", Path::new("/nowhere/pagelamp")).is_err());
    }
}
