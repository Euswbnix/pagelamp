//! What PageLamp does by itself never makes the keychain ask the student (macOS asks for the
//! password of the login keychain when a program reads what another one stored): an automatic sync
//! leaves the source out and says that it waits, a page that lists the model providers says so of a
//! key, and Monday's note isn't written. What the student starts asks as before. Temporary data
//! dirs, a keychain in memory, local mock servers; synthetic data only.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Datelike, Duration, Local, SubsecRound, Utc};
use pagelamp_app::ai::{BackendProblem, BackendRef, BackendState, ModelChoice, WeeklyNoteOptions};
use pagelamp_app::{App, AppErrorKind, AutoSyncTrigger, SyncRequest};
use pagelamp_core::ai::{AiFeature, BlockReason, Effort, ProviderRow};
use pagelamp_core::auto_sync::KEYCHAIN_ASKS_KEY;
use pagelamp_core::model::{Event, EventKind, SourceErrorKind};
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::Store;
use pagelamp_core::{Error, Result};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A keychain that asks about some entries, as macOS does about those of another program, and a
/// student who answers.
#[derive(Default)]
struct Asking {
    kept: MemorySecrets,
    about: Mutex<BTreeSet<String>>,
    /// The student's answer. "Allow", not "Always Allow": the next read asks again.
    yes: Mutex<bool>,
    /// The entries they were asked about.
    asked: Mutex<Vec<String>>,
}

impl Asking {
    fn asks_about(&self, account: &str) {
        self.about.lock().unwrap().insert(account.to_string());
    }
    fn student_says(&self, yes: bool) {
        *self.yes.lock().unwrap() = yes;
    }
    /// How often the student was asked since the last look.
    fn questions(&self) -> usize {
        std::mem::take(&mut *self.asked.lock().unwrap()).len()
    }
    fn asks(&self, account: &str) -> bool {
        self.about.lock().unwrap().contains(account)
    }
}

impl SecretBackend for Asking {
    fn get(&self, account: &str) -> Result<Option<String>> {
        if self.asks(account) {
            self.asked.lock().unwrap().push(account.to_string());
            if !*self.yes.lock().unwrap() {
                return Err(Error::Secret("the student said no".into()));
            }
        }
        self.kept.get(account)
    }
    fn get_unasked(&self, account: &str) -> Result<Option<String>> {
        if self.asks(account) {
            return Err(Error::KeychainAsks(account.to_string()));
        }
        self.kept.get(account)
    }
    /// What this program stores it may read.
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.about.lock().unwrap().remove(account);
        self.kept.set(account, secret)
    }
    fn delete(&self, account: &str) -> Result<()> {
        self.about.lock().unwrap().remove(account);
        self.kept.delete(account)
    }
}

fn open(dir: &Path) -> (App, Arc<Asking>) {
    let keychain = Arc::new(Asking::default());
    let app = App::open_at_with_secrets(dir.join("data"), keychain.clone()).unwrap();
    (app, keychain)
}

const FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\nBEGIN:VEVENT\r\n\
                    UID:ps1\r\nDTSTART:20300930T035900Z\r\nDTEND:20300930T035900Z\r\n\
                    SUMMARY:Problem Set 1\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

async fn feed_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(FEED))
        .mount(&server)
        .await;
    server
}

/// How often the server was asked since the last look.
async fn requests(server: &MockServer) -> usize {
    let n = server.received_requests().await.unwrap().len();
    server.reset().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(FEED))
        .mount(server)
        .await;
    n
}

/// Every source's last sync is 13 hours ago and no attempt waits: an automatic sync is due.
fn half_a_day_later(app: &App) {
    let store = Store::open(&app.db_path()).unwrap();
    for source in store.list_sources().unwrap() {
        store
            .record_sync(&source.id, Utc::now() - Duration::hours(13), None)
            .unwrap();
    }
    store
        .set_setting("sync.auto_attempts", &serde_json::json!({}))
        .unwrap();
}

fn by_itself(trigger: AutoSyncTrigger) -> SyncRequest {
    SyncRequest {
        automatic: Some(trigger),
        ..SyncRequest::default()
    }
}

#[tokio::test]
async fn an_automatic_sync_asks_nobody_and_says_which_source_waits() {
    let server = feed_server().await;
    let temp = tempfile::tempdir().unwrap();
    let (app, keychain) = open(temp.path());
    let waits = |app: &App| app.status().unwrap().waits_for_keychain;
    let feed = app
        .add_ical_source(&format!("{}/feed.ics", server.uri()), Some("Feed"))
        .await
        .unwrap();
    let folder = temp.path().join("courses");
    std::fs::create_dir_all(folder.join("DEMO101 Intro")).unwrap();
    std::fs::write(folder.join("DEMO101 Intro/notes.txt"), "demo").unwrap();
    let folder = app.add_folder_source(&folder, None, None).unwrap();
    app.sync_all(SyncRequest::default(), |_| {}).await.unwrap();
    requests(&server).await;
    assert!(waits(&app).is_empty());

    // Both kinds of automatic run: the timer's, and the one when the student comes back.
    keychain.asks_about(&feed.id);
    for trigger in [AutoSyncTrigger::Unattended, AutoSyncTrigger::Attended] {
        half_a_day_later(&app);
        let before = app.list_sources().unwrap();
        let run = app.sync_all(by_itself(trigger), |_| {}).await.unwrap();
        assert_eq!(keychain.questions(), 0, "{trigger:?}");
        assert_eq!(requests(&server).await, 0, "{trigger:?}");
        let of = |id: &str| run.results.iter().find(|r| r.source_id == id).unwrap();
        // The other source is read all the same.
        assert!(of(&folder.id).ok && !of(&feed.id).ok, "{trigger:?}");
        assert_eq!(waits(&app), std::slice::from_ref(&feed.id), "{trigger:?}");
        // Nothing failed: the source has no error, and its last sync is the one it had.
        let row = |rows: &[pagelamp_core::model::SourceRecord]| {
            rows.iter().find(|s| s.id == feed.id).cloned().unwrap()
        };
        let after = row(&app.list_sources().unwrap());
        assert_eq!((after.last_error, after.last_error_kind), (None, None));
        assert_eq!(after.last_synced_at, row(&before).last_synced_at);
        // It waits like any attempt that didn't end with a synced source.
        let tasks = app.startup_tasks(Utc::now()).unwrap().sync_due;
        assert!(!tasks.unattended || trigger == AutoSyncTrigger::Attended);
    }

    // A sync the student starts asks. They say no: the source goes on waiting.
    assert!(
        !app.sync_all(SyncRequest::default(), |_| {})
            .await
            .unwrap()
            .ok
    );
    assert_eq!((keychain.questions(), requests(&server).await), (1, 0));
    assert_eq!(waits(&app), std::slice::from_ref(&feed.id));
    // They say yes: it is read, and waits no more.
    keychain.student_says(true);
    let synced = app
        .sync_source(&feed.id, SyncRequest::default(), |_| {})
        .await
        .unwrap();
    assert!(synced.ok);
    assert_eq!((keychain.questions(), requests(&server).await), (1, 1));
    assert!(waits(&app).is_empty());

    // That was for once. The next automatic run finds the question there again, and asks nobody.
    half_a_day_later(&app);
    app.sync_all(by_itself(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert_eq!((keychain.questions(), requests(&server).await), (0, 0));
    assert_eq!(waits(&app), std::slice::from_ref(&feed.id));
    // Entered again, it is PageLamp's own entry: no question any more, for no run.
    app.update_source_secret(&feed.id, &format!("{}/new.ics", server.uri()))
        .await
        .unwrap();
    requests(&server).await;
    assert!(waits(&app).is_empty());
    half_a_day_later(&app);
    let run = app
        .sync_all(by_itself(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    assert!(run.ok);
    assert_eq!((keychain.questions(), requests(&server).await), (0, 1));
}

/// A question that ended without the student's sync (they chose "Always Allow" for the other
/// program, or that one stored the entry again) ends the waiting at the next automatic run.
#[tokio::test]
async fn a_source_stops_waiting_once_it_can_be_read_or_is_gone() {
    let server = feed_server().await;
    let temp = tempfile::tempdir().unwrap();
    let (app, keychain) = open(temp.path());
    let feed = app
        .add_ical_source(&format!("{}/feed.ics", server.uri()), Some("Feed"))
        .await
        .unwrap();
    let unattended = || by_itself(AutoSyncTrigger::Unattended);
    let waiting = |app: &App| -> BTreeSet<String> {
        let store = Store::open(&app.db_path()).unwrap();
        store
            .setting_or_absent(KEYCHAIN_ASKS_KEY)
            .unwrap()
            .unwrap_or_default()
    };
    keychain.asks_about(&feed.id);
    half_a_day_later(&app);
    app.sync_all(unattended(), |_| {}).await.unwrap();
    assert_eq!(waiting(&app), BTreeSet::from([feed.id.clone()]));

    keychain.about.lock().unwrap().clear();
    half_a_day_later(&app);
    assert!(app.sync_all(unattended(), |_| {}).await.unwrap().ok);
    assert!(waiting(&app).is_empty());

    // Removed while it waits: nothing of it stays.
    keychain.asks_about(&feed.id);
    half_a_day_later(&app);
    app.sync_all(unattended(), |_| {}).await.unwrap();
    assert_eq!(waiting(&app).len(), 1);
    app.remove_source(&feed.id).unwrap();
    assert!(waiting(&app).is_empty());
    assert!(app.status().unwrap().waits_for_keychain.is_empty());
    assert_eq!(keychain.questions(), 0);
}

/// Any other failure of the keychain is one, for an automatic run too.
#[tokio::test]
async fn a_missing_entry_is_still_an_error_the_source_shows() {
    let server = feed_server().await;
    let temp = tempfile::tempdir().unwrap();
    let (app, keychain) = open(temp.path());
    let feed = app
        .add_ical_source(&format!("{}/feed.ics", server.uri()), Some("Feed"))
        .await
        .unwrap();
    keychain.delete(&feed.id).unwrap();
    half_a_day_later(&app);
    app.sync_all(by_itself(AutoSyncTrigger::Unattended), |_| {})
        .await
        .unwrap();
    let row = app.list_sources().unwrap().remove(0);
    assert_eq!(
        row.last_error_kind,
        Some(SourceErrorKind::AuthExpiredOrRevoked)
    );
    assert!(app.status().unwrap().waits_for_keychain.is_empty());
}

const PROVIDER: &str = "custom-demo";
const KEY: &str = "llm:custom-demo";

fn backend() -> BackendRef {
    BackendRef::Provider {
        provider_id: PROVIDER.into(),
    }
}

/// A server of the student's own with a key, chosen for weekly notes, its notes and its unknown
/// price accepted, and a deadline to write about.
async fn with_a_keyed_model(app: &App, keychain: &Asking) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let store = Store::open(&app.db_path()).unwrap();
    store
        .insert_model_provider(&ProviderRow {
            id: PROVIDER.into(),
            preset: "custom".into(),
            label: "My server".into(),
            wire: "openai_chat".into(),
            base_url: format!("{}/v1", server.uri()),
            created_at: Utc::now().trunc_subsecs(0),
            last_probe_json: None,
        })
        .unwrap();
    keychain.set(KEY, "sk-demo-not-a-real-key").unwrap();
    let source = "ical:demo";
    store
        .upsert_source(&pagelamp_core::model::SourceRecord {
            id: source.into(),
            kind: pagelamp_core::model::SourceKind::Ical,
            label: "Feed".into(),
            config: serde_json::json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    store
        .replace_events(
            source,
            &[Event {
                id: format!("{source}/ps1"),
                source_id: source.into(),
                course_id: None,
                kind: EventKind::AssignmentDue,
                title: "Problem Set 1".into(),
                starts_at: None,
                ends_at: None,
                due_at: Some(next_monday() + Duration::days(2)),
                url: None,
                updated_at: Utc::now(),
                course_hint: None,
            }],
        )
        .unwrap();
    drop(store);
    app.set_feature_model(
        AiFeature::WeeklyNote,
        Some(ModelChoice {
            backend: backend(),
            model: "demo-model".into(),
            effort: Effort::Lowest,
        }),
    )
    .unwrap();
    let (facts, _) = app.model_disclosure(&backend(), false).unwrap();
    app.acknowledge_model_disclosure(&backend(), false, facts.version)
        .unwrap();
    app.acknowledge_unpriced_model(&backend(), "demo-model")
        .unwrap();
    server
}

/// Next week's Monday, 14:00 UTC: a Monday morning in Toronto.
fn next_monday() -> DateTime<Utc> {
    let today = Local::now().date_naive();
    let monday = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
    (monday + Duration::days(7))
        .and_hms_opt(14, 0, 0)
        .unwrap()
        .and_utc()
}

#[tokio::test]
async fn listing_the_providers_asks_nobody_for_their_keys() {
    let temp = tempfile::tempdir().unwrap();
    let (app, keychain) = open(temp.path());
    let _server = with_a_keyed_model(&app, &keychain).await;
    let status = |app: &App| {
        let mut status = app.ai_status().unwrap();
        (status.backends.remove(0), status.providers.remove(0))
    };
    let (backend, provider) = status(&app);
    assert_eq!(
        (backend.state, backend.problems),
        (BackendState::Ready, vec![])
    );
    assert_eq!(provider.key_last4.as_deref(), Some("-key"));

    // The key is there and can be used: only reading it takes the student's yes.
    keychain.asks_about(KEY);
    let (backend, provider) = status(&app);
    assert_eq!(
        (backend.state, backend.problems),
        (BackendState::Ready, vec![BackendProblem::KeychainAsks])
    );
    assert_eq!(provider.key_last4, None);
    assert_eq!(keychain.questions(), 0);

    // A key that isn't there is something else.
    keychain.delete(KEY).unwrap();
    let (backend, _) = status(&app);
    assert!(!backend.problems.contains(&BackendProblem::KeychainAsks));
}

#[tokio::test]
async fn mondays_note_asks_nobody_and_leaves_the_monday_free() {
    let temp = tempfile::tempdir().unwrap();
    let (app, keychain) = open(temp.path());
    app.set_time_zone(Some("America/Toronto")).unwrap();
    let server = with_a_keyed_model(&app, &keychain).await;
    app.set_prepare_weekly_note_on_monday(true).unwrap();
    let monday = next_monday();
    let due = |at| app.startup_tasks(at).unwrap().prepare_weekly_note;
    let write = |at, automatic| {
        let options = WeeklyNoteOptions {
            automatic,
            ..WeeklyNoteOptions::default()
        };
        let id = format!("{automatic}-{at}");
        let app = app.clone();
        async move { app.write_weekly_note_at(at, &id, options, |_| {}).await }
    };
    let asked = || async { server.received_requests().await.unwrap().len() };
    assert!(due(monday));

    // Every hour that Monday, as a surface asks: nobody is asked, neither student nor model.
    keychain.asks_about(KEY);
    for hour in 0..3 {
        let at = monday + Duration::hours(hour);
        let err = write(at, true).await.unwrap_err();
        assert_eq!(
            (err.kind, err.blocked),
            (AppErrorKind::Blocked, Some(BlockReason::KeychainAsks))
        );
        assert!(!err.message.contains("sk-demo"), "{}", err.message);
        assert!(due(at), "the Monday stays free");
    }
    assert_eq!((keychain.questions(), asked().await), (0, 0));
    assert_eq!(
        app.weekly_note_settings_at(monday).unwrap().cut_off_on,
        None
    );

    // Written by hand it asks them; after their yes the model is asked.
    keychain.student_says(true);
    let _ = write(monday + Duration::hours(3), false).await;
    assert_eq!(keychain.questions(), 1);
    assert!(asked().await >= 1);

    // The key can be read now: the automatic note is tried, once.
    keychain.about.lock().unwrap().clear();
    let before = asked().await;
    let at = monday + Duration::hours(4);
    let _ = write(at, true).await;
    assert!(asked().await > before);
    assert!(!due(at));
}
