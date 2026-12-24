//! macOS: one keychain item for both of PageLamp's programs.
//!
//! The login keychain keeps a list of programs with every item. Without one, only the program that
//! stored the item is on it, and macOS asks for the keychain's password when the other one reads
//! it: the app and the `pagelamp` command are two programs to it. So an item stored here names both.
//!
//! These items have a service name of their own (`SHARED_SERVICE`), and none is made that names one
//! program only: its list would stay, and macOS would ask for ever. An item's list can't be changed
//! without asking, so an earlier PageLamp's items stay where they are until they are stored again:
//! reading looks here first, then there.
//!
//! The rules are apart from the keychain (`Items`), so that the tests need none.

use std::sync::{Mutex, PoisonError};

use keyring::{Error, Result};

use super::{KEYCHAIN_SERVICE, describe_keyring_error};

/// The service of the items both programs may read. It begins like the earlier one, so a search in
/// Keychain Access for `dev.pagelamp` finds both.
pub const SHARED_SERVICE: &str = "dev.pagelamp.shared";

/// What became of an item to add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Added {
    New,
    /// There is one with this service and account; it was left as it is.
    Exists,
    /// None that names both programs can be made here: nothing was stored.
    Not,
}

/// What the rules need of a keychain. A missing item is `Error::NoEntry`.
pub(super) trait Items {
    /// Adds an item that names both programs, or none.
    fn add(&self, service: &str, account: &str, secret: &str) -> Result<Added>;
    /// Replaces the secret of an item that is there, and leaves its list as it is.
    fn replace(&self, service: &str, account: &str, secret: &str) -> Result<()>;
    /// Replaces an item's secret, or adds an item that names this program alone.
    fn put(&self, service: &str, account: &str, secret: &str) -> Result<()>;
    fn read(&self, service: &str, account: &str) -> Result<String>;
    /// The same, but fails where macOS would ask the student (`refused` knows that failure).
    fn read_unasked(&self, service: &str, account: &str) -> Result<String>;
    fn delete(&self, service: &str, account: &str) -> Result<()>;
    /// The same, but fails where macOS would ask the student.
    fn delete_unasked(&self, service: &str, account: &str) -> Result<()>;
    /// The student said no, or the keychain is locked or gone: whatever is tried next would ask
    /// again.
    fn refused(&self, err: &Error) -> bool;
}

/// Storing and removing are several steps each: one at a time in this program, or two of them could
/// remove each other's item and both report success.
static WRITING: Mutex<()> = Mutex::new(());

/// Stores a secret for both programs and reads it back; only then does the earlier item go, so that
/// no outdated secret stays behind. Where no item for both can be made, the secret goes where it
/// went before, and macOS asks about the other program as before.
///
/// After an error `read` finds the secret that was there before. Only where an item took the new one
/// and then can't be read back or removed does nobody know.
pub(super) fn store(items: &impl Items, account: &str, secret: &str) -> Result<()> {
    let _alone = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let new = match items.replace(SHARED_SERVICE, account, secret) {
        Ok(()) => false,
        Err(Error::NoEntry) => match items.add(SHARED_SERVICE, account, secret)? {
            Added::New => true,
            Added::Not => return items.put(KEYCHAIN_SERVICE, account, secret),
            // The other program stored one in this very moment.
            Added::Exists => {
                items.replace(SHARED_SERVICE, account, secret)?;
                false
            }
        },
        // It holds what it held. It must not go: the earlier item, if one stayed, is outdated.
        Err(err) => return Err(err),
    };
    match items.read(SHARED_SERVICE, account) {
        Ok(kept) if kept == secret => {
            // An earlier one that can't go without a question stays: `read` takes the new one, and
            // `delete` removes both.
            if let Err(err) = there(items.delete_unasked(KEYCHAIN_SERVICE, account)) {
                let why = describe(&err, secret);
                tracing::info!("an earlier keychain item stays, out of use ({why})");
            }
            Ok(())
        }
        Err(err) if items.refused(&err) => {
            if new {
                // Nobody knows what is in it. It goes without a question, or stays.
                let _ = items.delete_unasked(SHARED_SERVICE, account);
            }
            Err(err)
        }
        // Not what was stored. `read` looks there first, so it can't stay.
        _ if new => {
            there(items.delete(SHARED_SERVICE, account))?;
            items.put(KEYCHAIN_SERVICE, account, secret)
        }
        // What it held before is gone already: the new secret has to be safe first.
        _ => {
            items.put(KEYCHAIN_SERVICE, account, secret)?;
            there(items.delete(SHARED_SERVICE, account))
        }
    }
}

/// An item that wasn't there to delete is gone too.
fn there(deleted: Result<()>) -> Result<()> {
    match deleted {
        Err(Error::NoEntry) => Ok(()),
        other => other,
    }
}

/// For the log: never the error's own text, which can hold what is stored.
fn describe(err: &Error, secret: &str) -> String {
    describe_keyring_error(err).replace(secret, "[redacted]")
}

/// The item for both programs, else the earlier one. Not after another failure of the first: a
/// refusal is an answer, not a missing item.
pub(super) fn read(items: &impl Items, account: &str) -> Result<String> {
    match items.read(SHARED_SERVICE, account) {
        Err(Error::NoEntry) => items.read(KEYCHAIN_SERVICE, account),
        found => found,
    }
}

/// `read` without a question: `None` where macOS would ask the student. One item is enough for that:
/// what lies in the earlier one is out of date if the one for both is there.
pub(super) fn read_unasked(items: &impl Items, account: &str) -> Option<Result<String>> {
    let found = match items.read_unasked(SHARED_SERVICE, account) {
        Err(Error::NoEntry) => items.read_unasked(KEYCHAIN_SERVICE, account),
        found => found,
    };
    match found {
        Err(err) if items.refused(&err) => None,
        found => Some(found),
    }
}

/// Removes both, each also when the other fails; the earlier one first, so that it is never the one
/// left to read. `NoEntry` only if there was neither.
pub(super) fn delete(items: &impl Items, account: &str) -> Result<()> {
    let _alone = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let earlier = items.delete(KEYCHAIN_SERVICE, account);
    let shared = match &earlier {
        // Once is enough to be asked.
        Err(err) if items.refused(err) => items.delete_unasked(SHARED_SERVICE, account),
        _ => items.delete(SHARED_SERVICE, account),
    };
    match (earlier, shared) {
        (Err(Error::NoEntry), other) | (other, Err(Error::NoEntry)) => other,
        (earlier, shared) => earlier.and(shared),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    const ID: &str = "ical:demo";
    const OLD: &str = "old-demo-secret";
    const NEW: &str = "new-demo-secret";
    /// An earlier item that stayed behind holds something older still.
    const OUTDATED: &str = "outdated-demo-secret";

    /// How an operation of the stand-in fails.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Fails {
        /// The student said no, or the keychain is locked.
        No,
        /// Anything else.
        Otherwise,
        /// With the item: it is stored as something else. (With anything else: no failure.)
        Garbled,
        /// `add` only: no item for both can be made.
        NoList,
    }

    /// A keychain in memory: its items by service, and what fails ("add dev.pagelamp.shared").
    #[derive(Default)]
    struct Fake {
        items: Mutex<BTreeMap<String, String>>,
        fails: Vec<(&'static str, Fails)>,
        /// Fails with this error instead.
        error: Option<fn() -> Error>,
        log: Mutex<Vec<String>>,
        slow: bool,
    }

    impl Fake {
        fn with(items: &[(&str, &str)], fails: &[(&'static str, Fails)]) -> Self {
            let items = items.iter().map(|(s, v)| (s.to_string(), v.to_string()));
            Fake {
                items: Mutex::new(items.collect()),
                fails: fails.to_vec(),
                ..Fake::default()
            }
        }
        fn how(&self, what: &str) -> Option<Fails> {
            let found = self.fails.iter().find(|(op, _)| *op == what);
            found.map(|(_, how)| *how)
        }
        fn does(&self, what: &str, service: &str) -> Result<()> {
            let what = format!("{what} {service}");
            if self.slow {
                std::thread::sleep(Duration::from_millis(2));
            }
            let who = std::thread::current().name().unwrap_or("").to_string();
            let line = if self.slow {
                format!("{who}: {what}")
            } else {
                what.clone()
            };
            self.log.lock().unwrap().push(line);
            match self.how(&what) {
                Some(Fails::No) => Err(Error::NoStorageAccess("said no".into())),
                Some(Fails::Otherwise) => Err(self
                    .error
                    .map_or_else(|| Error::PlatformFailure("broken".into()), |e| e())),
                _ => Ok(()),
            }
        }
        fn keep(&self, what: &str, service: &str, secret: &str) {
            let garbled = self.how(&format!("{what} {service}")) == Some(Fails::Garbled);
            let kept = if garbled { "?" } else { secret };
            self.items
                .lock()
                .unwrap()
                .insert(service.into(), kept.into());
        }
        fn has(&self, service: &str) -> Option<String> {
            self.items.lock().unwrap().get(service).cloned()
        }
        fn all(&self) -> Vec<(String, String)> {
            self.items.lock().unwrap().clone().into_iter().collect()
        }
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
        /// What the next start finds.
        fn found(&self) -> Option<String> {
            read(&Fake::with(&self.pairs(), &[]), ID).ok()
        }
        fn pairs(&self) -> Vec<(&'static str, &'static str)> {
            let known = |v: &str| {
                [OLD, NEW, OUTDATED, "?"]
                    .into_iter()
                    .find(|k| *k == v)
                    .unwrap()
            };
            [KEYCHAIN_SERVICE, SHARED_SERVICE]
                .into_iter()
                .filter_map(|service| Some((service, known(&self.has(service)?))))
                .collect()
        }
    }

    impl Items for Fake {
        fn add(&self, service: &str, _: &str, secret: &str) -> Result<Added> {
            self.does("add", service)?;
            if self.how(&format!("add {service}")) == Some(Fails::NoList) {
                return Ok(Added::Not);
            }
            if self.has(service).is_some() {
                return Ok(Added::Exists);
            }
            self.keep("add", service, secret);
            Ok(Added::New)
        }
        fn replace(&self, service: &str, _: &str, secret: &str) -> Result<()> {
            // Whether it is there comes first: nobody is asked about an item that isn't.
            if self.has(service).is_none() {
                return Err(Error::NoEntry);
            }
            self.does("replace", service)?;
            self.keep("replace", service, secret);
            Ok(())
        }
        fn put(&self, service: &str, _: &str, secret: &str) -> Result<()> {
            self.does("put", service)?;
            self.keep("put", service, secret);
            Ok(())
        }
        fn read(&self, service: &str, _: &str) -> Result<String> {
            let there = self.has(service).ok_or(Error::NoEntry)?;
            self.does("read", service)?;
            Ok(there)
        }
        fn read_unasked(&self, service: &str, _: &str) -> Result<String> {
            let there = self.has(service).ok_or(Error::NoEntry)?;
            self.does("quietly read", service)?;
            Ok(there)
        }
        fn delete(&self, service: &str, _: &str) -> Result<()> {
            self.has(service).ok_or(Error::NoEntry)?;
            self.does("delete", service)?;
            self.items.lock().unwrap().remove(service);
            Ok(())
        }
        fn delete_unasked(&self, service: &str, _: &str) -> Result<()> {
            self.has(service).ok_or(Error::NoEntry)?;
            self.does("quietly delete", service)?;
            self.items.lock().unwrap().remove(service);
            Ok(())
        }
        fn refused(&self, err: &Error) -> bool {
            matches!(err, Error::NoStorageAccess(_))
        }
    }

    fn is(service: &str, secret: &str) -> Vec<(String, String)> {
        vec![(service.to_string(), secret.to_string())]
    }

    #[test]
    fn a_secret_is_stored_for_both_and_the_earlier_item_goes_last() {
        let items = Fake::with(&[(KEYCHAIN_SERVICE, OLD)], &[]);
        store(&items, ID, NEW).unwrap();
        assert_eq!(items.all(), is(SHARED_SERVICE, NEW));
        assert_eq!(
            items.log(),
            [
                "add dev.pagelamp.shared",
                "read dev.pagelamp.shared",
                "quietly delete dev.pagelamp"
            ]
        );
        assert_eq!(read(&items, ID).unwrap(), NEW);
        // Again: the item stays, and with it its list.
        store(&items, ID, OLD).unwrap();
        assert_eq!(items.all(), is(SHARED_SERVICE, OLD));
        assert!(items.log().contains(&"replace dev.pagelamp.shared".into()));
    }

    #[test]
    fn where_no_item_for_both_can_be_made_nothing_changes() {
        // A build without our signature, or the command installed by itself.
        let nobody = [("add dev.pagelamp.shared", Fails::NoList)];
        let items = Fake::with(&[(KEYCHAIN_SERVICE, OLD)], &nobody);
        store(&items, ID, NEW).unwrap();
        assert_eq!(items.all(), is(KEYCHAIN_SERVICE, NEW));
        assert_eq!(read(&items, ID).unwrap(), NEW);
        // An item for both that is there already is kept up to date by it all the same.
        let items = Fake::with(&[(SHARED_SERVICE, OLD)], &nobody);
        store(&items, ID, NEW).unwrap();
        assert_eq!(items.all(), is(SHARED_SERVICE, NEW));
    }

    #[test]
    fn an_item_for_both_that_cant_be_replaced_stays_as_it_is() {
        for how in [Fails::No, Fails::Otherwise] {
            for before in [
                &[(SHARED_SERVICE, OLD)][..],
                &[(KEYCHAIN_SERVICE, OUTDATED), (SHARED_SERVICE, OLD)],
            ] {
                let items = Fake::with(before, &[("replace dev.pagelamp.shared", how)]);
                assert!(store(&items, ID, NEW).is_err());
                assert_eq!(items.pairs(), before);
                assert_eq!(items.log(), ["replace dev.pagelamp.shared"]);
            }
        }
    }

    #[test]
    fn a_new_item_that_reads_back_wrong_goes_before_the_earlier_way() {
        let garbled = [("add dev.pagelamp.shared", Fails::Garbled)];
        let items = Fake::with(&[(KEYCHAIN_SERVICE, OLD)], &garbled);
        store(&items, ID, NEW).unwrap();
        assert_eq!(items.all(), is(KEYCHAIN_SERVICE, NEW));
        let log = items.log();
        assert_eq!(log[2..], ["delete dev.pagelamp.shared", "put dev.pagelamp"]);
    }

    #[test]
    fn a_replaced_item_that_reads_back_wrong_goes_after_the_earlier_way() {
        let garbled = [("replace dev.pagelamp.shared", Fails::Garbled)];
        for before in [
            &[(SHARED_SERVICE, OLD)][..],
            &[(KEYCHAIN_SERVICE, OUTDATED), (SHARED_SERVICE, OLD)],
        ] {
            let items = Fake::with(before, &garbled);
            store(&items, ID, NEW).unwrap();
            assert_eq!(items.all(), is(KEYCHAIN_SERVICE, NEW));
            let log = items.log();
            assert_eq!(log[2..], ["put dev.pagelamp", "delete dev.pagelamp.shared"]);
        }
    }

    #[test]
    fn an_earlier_item_that_stays_is_not_read() {
        // It could go only with a question: nobody is asked, and the new secret counts.
        let items = Fake::with(
            &[(KEYCHAIN_SERVICE, OLD)],
            &[("quietly delete dev.pagelamp", Fails::No)],
        );
        store(&items, ID, NEW).unwrap();
        assert_eq!(items.all().len(), 2);
        assert_eq!(read(&items, ID).unwrap(), NEW);
        assert!(!items.log().contains(&"delete dev.pagelamp".to_string()));
        // It goes with the source.
        delete(&items, ID).unwrap();
        assert!(items.all().is_empty());
    }

    /// Every start, and every one or two things that go wrong in it.
    #[test]
    fn whatever_fails_nothing_is_lost_and_nobody_is_asked_twice() {
        use Fails::{Garbled, No, NoList, Otherwise};
        let starts: [&[(&'static str, &'static str)]; 4] = [
            &[],
            &[(KEYCHAIN_SERVICE, OLD)],
            &[(SHARED_SERVICE, OLD)],
            &[(KEYCHAIN_SERVICE, OUTDATED), (SHARED_SERVICE, OLD)],
        ];
        let steps = [
            ("replace dev.pagelamp.shared", &[No, Otherwise, Garbled][..]),
            ("add dev.pagelamp.shared", &[No, Otherwise, Garbled, NoList]),
            ("read dev.pagelamp.shared", &[No, Otherwise]),
            ("put dev.pagelamp", &[No, Otherwise]),
            ("delete dev.pagelamp.shared", &[No, Otherwise]),
            ("quietly delete dev.pagelamp.shared", &[No, Otherwise]),
            ("quietly delete dev.pagelamp", &[No, Otherwise]),
        ];
        let one: Vec<_> = steps
            .iter()
            .flat_map(|(step, how)| how.iter().map(|how| (*step, *how)))
            .collect();
        let mut fails: Vec<Vec<_>> = one.iter().map(|f| vec![*f]).collect();
        for a in &one {
            fails.extend(one.iter().filter(|b| b.0 > a.0).map(|b| vec![*a, *b]));
        }
        let mut failed = 0;
        for start in starts {
            for fails in &fails {
                let items = Fake::with(start, fails);
                let before = items.found();
                let stored = store(&items, ID, NEW);
                let case = format!("{start:?} {fails:?}: {stored:?} {:?}", items.log());
                if stored.is_ok() {
                    assert_eq!(items.found().as_deref(), Some(NEW), "{case}");
                } else {
                    failed += 1;
                    // What `store` can't help: an item took something, and it can be neither read
                    // back nor put right.
                    let garbled = fails.iter().any(|(_, how)| *how == Garbled);
                    let unsure = garbled || stored_unread(fails, start);
                    assert!(unsure || items.found() == before, "{case}");
                }
                // After a no, only what asks nobody.
                let log = items.log();
                let no = log.iter().position(|step| items.how(step) == Some(No));
                let after = no.map_or(&[][..], |at| &log[at + 1..]);
                assert!(after.iter().all(|s| s.starts_with("quietly")), "{case}");
            }
        }
        assert!(failed > 50, "{failed}");
    }

    /// The replaced item can't be read back: what it holds is the new secret, and `store` can only
    /// say that it doesn't know. The same for a new one that can't go either.
    fn stored_unread(fails: &[(&str, Fails)], start: &[(&str, &str)]) -> bool {
        let there = start.iter().any(|(service, _)| *service == SHARED_SERVICE);
        let has = |step: &str| fails.iter().any(|(s, _)| *s == step);
        has("read dev.pagelamp.shared")
            && (there
                || has("quietly delete dev.pagelamp.shared")
                || has("delete dev.pagelamp.shared"))
    }

    #[test]
    fn two_at_once_dont_undo_each_other() {
        let items = Arc::new(Fake {
            slow: true,
            ..Fake::with(&[(KEYCHAIN_SERVICE, OLD)], &[])
        });
        let run = |name: &str, does: fn(&Fake)| {
            let items = items.clone();
            let thread = std::thread::Builder::new().name(name.into());
            thread.spawn(move || does(&items)).unwrap()
        };
        let threads = [
            run("a", |items| store(items, ID, OLD).unwrap()),
            run("b", |items| store(items, ID, NEW).unwrap()),
            run("c", |items| drop(delete(items, ID))),
            run("d", |items| store(items, ID, NEW).unwrap()),
        ];
        for thread in threads {
            thread.join().unwrap();
        }
        // Each one's steps in one piece.
        let mut who: Vec<_> = items.log().iter().map(|l| l[..1].to_string()).collect();
        who.dedup();
        let mut each = who.clone();
        each.sort();
        each.dedup();
        assert_eq!(who.len(), each.len(), "{:?}", items.log());
    }

    #[test]
    fn an_item_of_an_earlier_version_is_read_and_left_alone() {
        let items = Fake::with(&[(KEYCHAIN_SERVICE, OLD)], &[]);
        assert_eq!(read(&items, ID).unwrap(), OLD);
        assert_eq!(items.all(), is(KEYCHAIN_SERVICE, OLD));
        let read = read(&Fake::default(), ID);
        assert!(matches!(read, Err(Error::NoEntry)));
    }

    #[test]
    fn a_refusal_is_no_reason_to_ask_a_second_time() {
        let both = [(SHARED_SERVICE, NEW), (KEYCHAIN_SERVICE, OUTDATED)];
        let items = Fake::with(&both, &[("read dev.pagelamp.shared", Fails::No)]);
        assert!(read(&items, ID).is_err());
        assert_eq!(items.log(), ["read dev.pagelamp.shared"]);
    }

    #[test]
    fn a_read_nobody_started_asks_nobody() {
        let quiet = |items: &Fake| {
            let found = read_unasked(items, ID);
            assert!(
                items.log().iter().all(|op| op.starts_with("quietly read")),
                "{:?}",
                items.log()
            );
            found
        };
        const ASKS: [(&str, Fails); 2] = [
            ("quietly read dev.pagelamp.shared", Fails::No),
            ("quietly read dev.pagelamp", Fails::No),
        ];
        // Whatever is there and may be read, as `read` finds it.
        for there in [
            &[][..],
            &[(KEYCHAIN_SERVICE, OLD)],
            &[(SHARED_SERVICE, NEW)],
            &[(KEYCHAIN_SERVICE, OUTDATED), (SHARED_SERVICE, NEW)],
        ] {
            let items = Fake::with(there, &[]);
            let found = quiet(&items).expect("no question");
            assert_eq!(found.ok(), read(&items, ID).ok(), "{there:?}");
        }
        // An item that macOS would ask about. The outdated one is no way around the question.
        let earlier = [(KEYCHAIN_SERVICE, OLD)];
        assert!(quiet(&Fake::with(&earlier, &ASKS)).is_none());
        let both = Fake::with(
            &[(KEYCHAIN_SERVICE, OUTDATED), (SHARED_SERVICE, NEW)],
            &ASKS[..1],
        );
        assert!(quiet(&both).is_none());
        assert_eq!(both.log(), ["quietly read dev.pagelamp.shared"]);
        // Nothing stored: no question, and no secret either.
        assert!(matches!(
            quiet(&Fake::with(&[], &ASKS)),
            Some(Err(Error::NoEntry))
        ));
        // Any other failure is one, as for `read`.
        let broken = [("quietly read dev.pagelamp.shared", Fails::Otherwise)];
        let items = Fake::with(&[(SHARED_SERVICE, NEW)], &broken);
        assert!(matches!(
            quiet(&items),
            Some(Err(Error::PlatformFailure(_)))
        ));
    }

    #[test]
    fn removing_removes_both() {
        let both = [(KEYCHAIN_SERVICE, OLD), (SHARED_SERVICE, NEW)];
        for there in [&both[..], &both[..1], &both[1..]] {
            let items = Fake::with(there, &[]);
            delete(&items, ID).unwrap();
            assert!(items.all().is_empty());
        }
        let deleted = delete(&Fake::default(), ID);
        assert!(matches!(deleted, Err(Error::NoEntry)));
        // One that can't be removed is said, whichever it is, and the other goes all the same.
        for how in [Fails::No, Fails::Otherwise] {
            for (step, left) in [
                ("delete dev.pagelamp.shared", is(SHARED_SERVICE, NEW)),
                ("delete dev.pagelamp", is(KEYCHAIN_SERVICE, OLD)),
            ] {
                let items = Fake::with(&both, &[(step, how)]);
                assert!(delete(&items, ID).is_err());
                assert_eq!(items.all(), left);
            }
        }
        // After a no the other one goes only if nobody has to be asked.
        let items = Fake::with(&both, &[("delete dev.pagelamp", Fails::No)]);
        assert!(delete(&items, ID).is_err());
        let log = items.log();
        assert_eq!(
            log,
            ["delete dev.pagelamp", "quietly delete dev.pagelamp.shared"]
        );
    }

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl Write for Log {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_log_never_holds_a_secret() {
        let errors: [fn() -> Error; 7] = [
            || Error::BadEncoding(NEW.into()),
            || Error::BadDataFormat(NEW.into(), format!("bad blob {NEW}").into()),
            || Error::BadStoreFormat(NEW.into()),
            || Error::Invalid("password".into(), NEW.into()),
            || Error::NotSupportedByStore(NEW.into()),
            || Error::PlatformFailure(format!("refused {NEW}").into()),
            || Error::NoStorageAccess(format!("refused {NEW}").into()),
        ];
        for error in errors {
            let log = Log::default();
            let writer = log.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_writer(move || writer.clone())
                .finish();
            tracing::subscriber::with_default(subscriber, || {
                let fails = [("quietly delete dev.pagelamp", Fails::Otherwise)];
                let items = Fake {
                    error: Some(error),
                    ..Fake::with(&[(KEYCHAIN_SERVICE, OLD)], &fails)
                };
                store(&items, ID, NEW).unwrap();
            });
            let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
            assert!(text.contains("an earlier keychain item stays"), "{text}");
            assert!(!text.contains(NEW), "{text}");
        }
    }
}
