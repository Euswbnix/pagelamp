//! Linux: reading an entry without the keyring asking to be unlocked.
//!
//! A keyring that is locked (after an automatic login, or one with a fingerprint) puts up a window
//! for its password as soon as somebody reads from it, and that window doesn't say who asked. So a
//! read that nobody started looks first: the Secret Service says of every entry whether it is
//! locked, and asks nobody for that.

use std::collections::HashMap;

use keyring::{Entry, Error, Result};
use secret_service::blocking::SecretService;
use secret_service::{EncryptionType, Error as ServiceError};

/// What the keyring says of an entry.
#[derive(Clone, Copy, Debug, Default)]
struct Found {
    open: usize,
    locked: usize,
    /// Looked at only if there is no such entry: a keyring may not look into itself while it is
    /// locked.
    keyring_locked: bool,
}

#[derive(Debug)]
enum Looks {
    /// It can be read, and nobody is asked.
    Open,
    Missing,
    /// It is locked, or this keyring can't say: reading may bring up the question.
    MayAsk,
    /// There is no keyring at all.
    None(ServiceError),
}

fn looks(found: std::result::Result<Found, ServiceError>) -> Looks {
    match found {
        // `keyring` unlocks every entry that matches, so one is enough.
        Ok(found) if found.locked > 0 => Looks::MayAsk,
        Ok(found) if found.open > 0 => Looks::Open,
        Ok(found) if found.keyring_locked => Looks::MayAsk,
        Ok(_) => Looks::Missing,
        Err(err) if no_keyring(&err) => Looks::None(err),
        Err(_) => Looks::MayAsk,
    }
}

/// Nobody is there to ask: no session bus, or no program on it that keeps secrets. (The bus has an
/// error of its own for the latter, which the library passes on as it is.)
fn no_keyring(err: &ServiceError) -> bool {
    matches!(err, ServiceError::Unavailable) || names_no_service(&err.to_string())
}

fn names_no_service(error: &str) -> bool {
    [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
    ]
    .iter()
    .any(|name| error.contains(name))
}

/// By the attributes that `keyring` stores an entry with.
fn look(service: &str, account: &str) -> std::result::Result<Found, ServiceError> {
    // No secret is sent on this connection.
    let keyring = SecretService::connect(EncryptionType::Plain)?;
    let entries =
        keyring.search_items(HashMap::from([("service", service), ("username", account)]))?;
    let mut found = Found {
        open: entries.unlocked.len(),
        locked: entries.locked.len(),
        keyring_locked: false,
    };
    if found.open + found.locked == 0 {
        found.keyring_locked = match keyring.get_default_collection() {
            Ok(collection) => collection.is_locked()?,
            // A new account has none yet.
            Err(ServiceError::NoResult) => false,
            Err(err) => return Err(err),
        };
    }
    Ok(found)
}

/// `None` where the keyring would ask the student.
pub(super) fn read_unasked(service: &str, account: &str) -> Option<Result<String>> {
    match looks(look(service, account)) {
        Looks::Open => Some(Entry::new(service, account).and_then(|entry| entry.get_password())),
        Looks::Missing => Some(Err(Error::NoEntry)),
        Looks::MayAsk => None,
        Looks::None(err) => Some(Err(Error::NoStorageAccess(Box::new(err)))),
    }
}

#[cfg(test)]
mod tests {
    //! Never the keyring: only what follows from what it says.

    use super::*;

    #[test]
    fn an_entry_is_read_only_where_the_keyring_asks_nobody() {
        let found = |open, locked, keyring_locked| {
            looks(Ok(Found {
                open,
                locked,
                keyring_locked,
            }))
        };
        assert!(matches!(found(1, 0, false), Looks::Open));
        assert!(matches!(found(0, 1, false), Looks::MayAsk));
        assert!(matches!(found(1, 1, false), Looks::MayAsk));
        assert!(matches!(found(0, 0, false), Looks::Missing));
        // A locked keyring that finds nothing doesn't know.
        assert!(matches!(found(0, 0, true), Looks::MayAsk));
        // Nor does one that can't answer. Without any there is nothing to wait for: an error, as
        // for a read that may ask.
        assert!(matches!(looks(Err(ServiceError::Locked)), Looks::MayAsk));
        assert!(matches!(looks(Err(ServiceError::NoResult)), Looks::MayAsk));
        assert!(matches!(
            looks(Err(ServiceError::Unavailable)),
            Looks::None(_)
        ));
        // As the bus words it.
        assert!(names_no_service(
            "zbus error: org.freedesktop.DBus.Error.ServiceUnknown: The name \
             org.freedesktop.secrets was not provided by any .service files"
        ));
        assert!(!names_no_service(
            "zbus error: org.freedesktop.DBus.Error.NoReply: Did not receive a reply"
        ));
    }
}
