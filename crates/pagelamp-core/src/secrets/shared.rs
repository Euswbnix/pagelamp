//! macOS: one keychain item for both of PageLamp's programs.
//!
//! The login keychain keeps a list of programs with every item. Without one, only the program that
//! stored the item is on it, and macOS asks for the keychain's password when the other one reads
//! it: the app and the `pagelamp` command are two programs to it. So an item stored here names both.
//!
//! These items have a service name of their own (`SHARED_SERVICE`). An item's list can't be changed
//! without asking, and an earlier PageLamp's items stay where they are until they are stored again:
//! reading looks here first, then there.
//!
//! The rules are apart from the keychain (`Items`), so that the tests need none.

use keyring::{Error, Result};

use super::KEYCHAIN_SERVICE;

/// The service of the items both programs may read. It begins like the earlier one, so a search in
/// Keychain Access for `dev.pagelamp` finds both.
pub const SHARED_SERVICE: &str = "dev.pagelamp.shared";

/// What became of an item to add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Added {
    New,
    /// There is one with this service and account; it was left as it is.
    Exists,
}

/// What the rules need of a keychain. A missing item is `Error::NoEntry`.
pub(super) trait Items {
    /// Adds an item that names both programs where both are known (`mac::other_program`).
    fn add(&self, service: &str, account: &str, secret: &str) -> Result<Added>;
    /// Replaces an item's secret and leaves its list as it is, or adds the item with the program
    /// that stores it alone on its list.
    fn put(&self, service: &str, account: &str, secret: &str) -> Result<()>;
    fn read(&self, service: &str, account: &str) -> Result<String>;
    fn delete(&self, service: &str, account: &str) -> Result<()>;
    /// The same, but fails where macOS would ask the student.
    fn delete_unasked(&self, service: &str, account: &str) -> Result<()>;
}

/// Stores a secret for both programs and reads it back; only then does the earlier item go, so that
/// no outdated secret stays behind. If no item for both can be made, the secret goes where it went
/// before, and macOS asks about the other program as before.
pub(super) fn store(items: &impl Items, account: &str, secret: &str) -> Result<()> {
    if let Err(err) = store_shared(items, account, secret) {
        tracing::debug!("no shared keychain item ({err}); storing it for this program alone");
        // `read` looks there first, so nothing may be left there.
        match items.delete(SHARED_SERVICE, account) {
            Ok(()) | Err(Error::NoEntry) => {}
            Err(_) => return Err(err),
        }
        return items.put(KEYCHAIN_SERVICE, account, secret);
    }
    // One that can't go without a question stays: `read` takes the new one, and `delete` removes
    // both.
    match items.delete_unasked(KEYCHAIN_SERVICE, account) {
        Ok(()) | Err(Error::NoEntry) => {}
        Err(err) => tracing::info!("an earlier keychain item stays, out of use ({err})"),
    }
    Ok(())
}

fn store_shared(items: &impl Items, account: &str, secret: &str) -> Result<()> {
    if items.add(SHARED_SERVICE, account, secret)? == Added::Exists {
        items.put(SHARED_SERVICE, account, secret)?;
    }
    if items.read(SHARED_SERVICE, account)? == secret {
        Ok(())
    } else {
        Err(Error::PlatformFailure("read back as something else".into()))
    }
}

/// The item for both programs, else the earlier one. Not after another failure of the first: a
/// refusal is an answer, not a missing item.
pub(super) fn read(items: &impl Items, account: &str) -> Result<String> {
    match items.read(SHARED_SERVICE, account) {
        Err(Error::NoEntry) => items.read(KEYCHAIN_SERVICE, account),
        found => found,
    }
}

/// Removes both, each also when the other fails. `NoEntry` only if there was neither.
pub(super) fn delete(items: &impl Items, account: &str) -> Result<()> {
    let shared = items.delete(SHARED_SERVICE, account);
    let earlier = items.delete(KEYCHAIN_SERVICE, account);
    match (shared, earlier) {
        (Err(Error::NoEntry), other) | (other, Err(Error::NoEntry)) => other,
        (shared, earlier) => shared.and(earlier),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use super::*;

    const ID: &str = "ical:demo";

    /// A keychain in memory. What is in `refuses` ("add dev.pagelamp.shared") fails.
    #[derive(Default)]
    struct Fake {
        items: RefCell<BTreeMap<(String, String), String>>,
        refuses: Vec<&'static str>,
        log: RefCell<Vec<String>>,
    }

    impl Fake {
        fn with(items: &[(&str, &str)], refuses: &[&'static str]) -> Self {
            let items = items
                .iter()
                .map(|(service, secret)| ((service.to_string(), ID.into()), secret.to_string()))
                .collect();
            Fake {
                items: RefCell::new(items),
                refuses: refuses.to_vec(),
                log: RefCell::default(),
            }
        }
        fn does(&self, what: &str, service: &str) -> Result<()> {
            let what = format!("{what} {service}");
            self.log.borrow_mut().push(what.clone());
            if self.refuses.contains(&what.as_str()) {
                return Err(Error::PlatformFailure("refused".into()));
            }
            Ok(())
        }
        /// What the item then holds: something else where "keep" is refused.
        fn keeps(&self, service: &str, secret: &str) -> String {
            let broken = self.refuses.contains(&format!("keep {service}").as_str());
            if broken { "?".into() } else { secret.into() }
        }
        fn has(&self) -> Vec<(String, String)> {
            let items = self.items.borrow();
            items
                .iter()
                .map(|((service, _), secret)| (service.clone(), secret.clone()))
                .collect()
        }
    }

    impl Items for Fake {
        fn add(&self, service: &str, account: &str, secret: &str) -> Result<Added> {
            self.does("add", service)?;
            let key = (service.to_string(), account.to_string());
            if self.items.borrow().contains_key(&key) {
                return Ok(Added::Exists);
            }
            self.items
                .borrow_mut()
                .insert(key, self.keeps(service, secret));
            Ok(Added::New)
        }
        fn put(&self, service: &str, account: &str, secret: &str) -> Result<()> {
            self.does("put", service)?;
            let key = (service.to_string(), account.to_string());
            self.items
                .borrow_mut()
                .insert(key, self.keeps(service, secret));
            Ok(())
        }
        fn read(&self, service: &str, account: &str) -> Result<String> {
            self.does("read", service)?;
            let key = (service.to_string(), account.to_string());
            self.items.borrow().get(&key).cloned().ok_or(Error::NoEntry)
        }
        fn delete(&self, service: &str, account: &str) -> Result<()> {
            self.does("delete", service)?;
            let key = (service.to_string(), account.to_string());
            let gone = self.items.borrow_mut().remove(&key);
            gone.map(drop).ok_or(Error::NoEntry)
        }
        fn delete_unasked(&self, service: &str, account: &str) -> Result<()> {
            self.does("quietly delete", service)?;
            let key = (service.to_string(), account.to_string());
            let gone = self.items.borrow_mut().remove(&key);
            gone.map(drop).ok_or(Error::NoEntry)
        }
    }

    fn is(service: &str, secret: &str) -> Vec<(String, String)> {
        vec![(service.to_string(), secret.to_string())]
    }

    #[test]
    fn a_secret_is_stored_for_both_and_the_earlier_item_goes_last() {
        let items = Fake::with(&[(KEYCHAIN_SERVICE, "old")], &[]);
        store(&items, ID, "new").unwrap();
        assert_eq!(items.has(), is(SHARED_SERVICE, "new"));
        assert_eq!(
            *items.log.borrow(),
            [
                "add dev.pagelamp.shared",
                "read dev.pagelamp.shared",
                "quietly delete dev.pagelamp"
            ]
        );
        assert_eq!(read(&items, ID).unwrap(), "new");
        // Again: the item stays, and with it its list.
        store(&items, ID, "newer").unwrap();
        assert_eq!(items.has(), is(SHARED_SERVICE, "newer"));
    }

    #[test]
    fn without_a_shared_item_it_is_stored_as_before() {
        let items = Fake::with(&[(KEYCHAIN_SERVICE, "old")], &["add dev.pagelamp.shared"]);
        store(&items, ID, "new").unwrap();
        assert_eq!(items.has(), is(KEYCHAIN_SERVICE, "new"));
        assert_eq!(read(&items, ID).unwrap(), "new");
    }

    #[test]
    fn a_shared_item_that_reads_back_wrong_is_not_kept() {
        for broken in ["keep dev.pagelamp.shared", "read dev.pagelamp.shared"] {
            // Whether or not there was one already.
            for before in [&[(KEYCHAIN_SERVICE, "old")][..], &[(SHARED_SERVICE, "old")]] {
                let items = Fake::with(before, &[broken]);
                store(&items, ID, "new").unwrap();
                assert_eq!(items.has(), is(KEYCHAIN_SERVICE, "new"), "{broken}");
            }
        }
    }

    #[test]
    fn a_secret_that_is_stored_nowhere_is_an_error_and_loses_nothing() {
        let refuses = ["add dev.pagelamp.shared", "put dev.pagelamp"];
        let items = Fake::with(&[(KEYCHAIN_SERVICE, "old")], &refuses);
        assert!(store(&items, ID, "new").is_err());
        assert_eq!(items.has(), is(KEYCHAIN_SERVICE, "old"));
        // A shared item that can be neither changed nor removed: no second one beside it, which
        // nobody would read.
        let refuses = ["put dev.pagelamp.shared", "delete dev.pagelamp.shared"];
        let items = Fake::with(&[(SHARED_SERVICE, "old")], &refuses);
        assert!(store(&items, ID, "new").is_err());
        assert_eq!(items.has(), is(SHARED_SERVICE, "old"));
    }

    #[test]
    fn an_earlier_item_that_stays_is_not_read() {
        // It could go only with a question: nobody is asked, and the new secret counts.
        let refuses = ["quietly delete dev.pagelamp"];
        let items = Fake::with(&[(KEYCHAIN_SERVICE, "old")], &refuses);
        store(&items, ID, "new").unwrap();
        assert_eq!(items.has().len(), 2);
        assert_eq!(read(&items, ID).unwrap(), "new");
        assert!(
            !items
                .log
                .borrow()
                .contains(&"delete dev.pagelamp".to_string())
        );
        // It goes with the source.
        delete(&items, ID).unwrap();
        assert!(items.has().is_empty());
    }

    #[test]
    fn an_item_of_an_earlier_version_is_read_and_left_alone() {
        let items = Fake::with(&[(KEYCHAIN_SERVICE, "old")], &[]);
        assert_eq!(read(&items, ID).unwrap(), "old");
        assert_eq!(items.has(), is(KEYCHAIN_SERVICE, "old"));
        assert!(matches!(read(&Fake::default(), ID), Err(Error::NoEntry)));
    }

    #[test]
    fn a_refusal_is_no_reason_to_ask_a_second_time() {
        let items = Fake::with(
            &[(SHARED_SERVICE, "new"), (KEYCHAIN_SERVICE, "old")],
            &["read dev.pagelamp.shared"],
        );
        assert!(matches!(read(&items, ID), Err(Error::PlatformFailure(_))));
        assert_eq!(*items.log.borrow(), ["read dev.pagelamp.shared"]);
    }

    #[test]
    fn removing_removes_both() {
        let both = [(SHARED_SERVICE, "new"), (KEYCHAIN_SERVICE, "old")];
        for there in [&both[..], &both[..1], &both[1..]] {
            let items = Fake::with(there, &[]);
            delete(&items, ID).unwrap();
            assert!(items.has().is_empty());
        }
        assert!(matches!(delete(&Fake::default(), ID), Err(Error::NoEntry)));
        // One that can't be removed is said, whichever it is, and the other goes all the same.
        for (refuses, left) in [
            ("delete dev.pagelamp.shared", is(SHARED_SERVICE, "new")),
            ("delete dev.pagelamp", is(KEYCHAIN_SERVICE, "old")),
        ] {
            let items = Fake::with(&both, &[refuses]);
            assert!(matches!(delete(&items, ID), Err(Error::PlatformFailure(_))));
            assert_eq!(items.has(), left);
        }
    }
}
