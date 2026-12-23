//! Update preferences, the first-run / upgrade state and update-check records (v0.3 M0.4).
//!
//! The logic lives here, in the facade (plan §1.3, rule 12): the desktop app, the Swift shell
//! and the CLI only render `startup_tasks` and call the setters. Everything is stored in the
//! schema-3 `settings` table:
//!
//! | key                          | value                                                    |
//! |------------------------------|----------------------------------------------------------|
//! | `updates.prefs`              | `UpdatePrefs`                                            |
//! | `updates.disclosure_acknowledged` | `true` once the student saw what the update check sends |
//! | `updates.last_check`         | `UpdateCheckRecord`                                      |
//! | `sync.prefs`, `sync.auto_attempts` | automatic sync: the setting and its attempts (`auto_sync`) |
//! | `app.last_run_version`       | the version that last ran `startup_tasks`                |
//! | `app.whats_new_acknowledged` | the version whose What's new the student closed          |
//! | `app.whats_new_waiting`      | `WaitingWhatsNew`, from an update until it is closed     |
//! | `app.mac.last_run_version`, `app.mac.whats_new_acknowledged`, `app.mac.whats_new_waiting` | the same for the Mac app |
//!
//! `startup_tasks(now)` classifies the launch once per process (fresh install, upgrade and
//! from which version) and records the running version; everything else is recomputed on every
//! call, because the app may run for days and callers poll it on a timer. What's new waits until
//! the student closes it, also over launches: the update check and automatic sync are explained
//! there, and the check doesn't run before.
//!
//! What's new is per shell (`Shell`): the desktop app and the Mac app share the data folder,
//! and whichever asked first would otherwise take the other's upgrade. The desktop app keeps
//! the keys above, unchanged; the Mac app has its own, its first run shows nothing, and it never
//! gets the update-check topic (it updates itself with Sparkle), so only the desktop app's
//! What's new counts as the update disclosure.

use chrono::TimeDelta;
use pagelamp_core::model::Timestamp;
use pagelamp_core::store::Store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{App, Reminder, Result};

const PREFS_KEY: &str = "updates.prefs";
const DISCLOSURE_KEY: &str = "updates.disclosure_acknowledged";
const LAST_CHECK_KEY: &str = "updates.last_check";
const LAST_RUN_KEY: &str = "app.last_run_version";
const WHATS_NEW_ACK_KEY: &str = "app.whats_new_acknowledged";
const MAC_LAST_RUN_KEY: &str = "app.mac.last_run_version";
const MAC_WHATS_NEW_ACK_KEY: &str = "app.mac.whats_new_acknowledged";
const WHATS_NEW_WAITING_KEY: &str = "app.whats_new_waiting";
const MAC_WHATS_NEW_WAITING_KEY: &str = "app.mac.whats_new_waiting";

/// Which app shell opened the data folder (`App::set_shell`): What's new is per shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shell {
    /// The desktop app, and every caller that doesn't say (the CLI, tests): the keys alpha.1
    /// wrote, the update-check topic and the update disclosure.
    #[default]
    Desktop,
    /// The native Mac app: its own keys, and no update-check topic (Sparkle updates it).
    Mac,
}

impl Shell {
    fn last_run_key(self) -> &'static str {
        match self {
            Shell::Desktop => LAST_RUN_KEY,
            Shell::Mac => MAC_LAST_RUN_KEY,
        }
    }

    fn whats_new_ack_key(self) -> &'static str {
        match self {
            Shell::Desktop => WHATS_NEW_ACK_KEY,
            Shell::Mac => MAC_WHATS_NEW_ACK_KEY,
        }
    }

    fn whats_new_waiting_key(self) -> &'static str {
        match self {
            Shell::Desktop => WHATS_NEW_WAITING_KEY,
            Shell::Mac => MAC_WHATS_NEW_WAITING_KEY,
        }
    }
}

/// How often the automatic update check runs.
const CHECK_INTERVAL: TimeDelta = TimeDelta::hours(24);

/// The What's new topics, each with the release that introduces it. A student coming from an
/// older version sees the topics introduced after that version, up to the running one: a topic
/// can be listed here before its release, while its screens are still off.
const WHATS_NEW: &[(WhatsNewTopic, &str)] = &[
    (WhatsNewTopic::UpdateCheck, "0.3.0-alpha.1"),
    (WhatsNewTopic::CourseWeeks, "0.3.0-alpha.1"),
    (WhatsNewTopic::AutoSync, "0.3.0-alpha.1"),
    (WhatsNewTopic::CanvasCoverage, "0.3.0-alpha.1"),
    (WhatsNewTopic::CourseRemoval, "0.3.0-alpha.2"),
    (WhatsNewTopic::TermDates, "0.3.0-alpha.2"),
    (WhatsNewTopic::SyllabusReading, "0.3.0-alpha.3"),
    (WhatsNewTopic::Deadlines, "0.3.0-beta.1"),
    (WhatsNewTopic::AiWriting, "0.3.0-beta.1"),
    (WhatsNewTopic::Reminders, "0.3.0-beta.2"),
];

/// Where updates come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    Beta,
}

/// The student's update settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UpdatePrefs {
    /// Check for updates automatically (daily). Default on (D2).
    pub auto_check: bool,
    /// The chosen channel; `None` = the default for this build (`effective_update_channel`).
    pub channel: Option<UpdateChannel>,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        UpdatePrefs {
            auto_check: true,
            channel: None,
        }
    }
}

/// A topic of the one-time What's new sheet shown after an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WhatsNewTopic {
    /// PageLamp now checks for updates (what it sends, how to turn it off).
    UpdateCheck,
    /// Course weeks, phases and the Past group.
    CourseWeeks,
    /// PageLamp now syncs by itself while it runs (how often, what it does, how to turn it
    /// off; the row carries the setting).
    AutoSync,
    /// A Canvas sync reads more of a course (its Home page, and the pages and files that the
    /// course's texts link to) and says what it didn't read and why. The row has no control.
    CanvasCoverage,
    /// Removing finished courses: 7 days to undo, the student's own folders untouched.
    CourseRemoval,
    /// Courses without dates of their own follow the school's published term dates, so their
    /// weeks can change; one course's dates can be used for others of its term. The row opens
    /// the Courses page.
    TermDates,
    /// AI reads a syllabus into cited date proposals; setting up a model (including the
    /// ChatGPT plan) comes with it.
    SyllabusReading,
    /// The Deadlines page: ticking deadlines off (or Canvas says so), the exams ahead, a file for
    /// the student's calendar app. The row opens the page.
    Deadlines,
    /// Study plans and weekly explanations with the student's own model.
    AiWriting,
    /// Deadline and weekly reminders; the tray and starting at login (opt-in).
    Reminders,
}

/// What's new since `since` (`None`: an update from 0.1, which didn't record its version).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WhatsNew {
    pub since: Option<String>,
    pub topics: Vec<WhatsNewTopic>,
}

/// What the app should do now (M0 subset; `startup_tasks`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StartupTasks {
    /// Show What's new (upgraders only) until `acknowledge_whats_new`.
    pub whats_new: Option<WhatsNew>,
    /// Run the automatic update check now: it is on, the student saw the disclosure (onboarding
    /// or What's new), no What's new is waiting, and the last check is 24 h or more ago.
    pub update_check_due: bool,
    /// The version this launch updated from (`None`: not an update, or an update from 0.1).
    /// Shows the "quit and reopen your AI app" banner.
    pub updated_from: Option<String>,
    /// Reminders to show now (`due_reminders`); `mark_reminders_shown` once shown.
    pub due_reminders: Vec<Reminder>,
    /// Removed courses wait for their purge (it is due, or a Trash move left files): run
    /// `purge_removed_courses(None)` (the app-start purge, calendar design §8.3).
    pub purge_due: bool,
    /// Removed courses whose downloaded files still wait for the Trash.
    pub removed_files_waiting: u32,
    /// Courses whose syllabus PageLamp could read with AI (only offered, D47): at most
    /// `STARTUP_LIST_MAX`, empty while "Not now" covers them (`snooze_calendar_offers`).
    pub calendar_offers: Vec<crate::SyllabusOffer>,
    pub calendar_offers_total: u32,
    /// Ids of the courses that look finished (`lifecycle_summary().suggested`): at most
    /// `STARTUP_LIST_MAX`, empty while the banner's "Not now" covers them.
    pub removal_suggestions: Vec<String>,
    pub removal_suggestions_total: u32,
    /// Prepare the weekly note now (`write_weekly_note` with `automatic`): the student opted
    /// in, the note's model is an API key or a model on this computer (never the ChatGPT or
    /// Claude plan, plan D27), it is Monday in the reminder zone, no automatic note was tried
    /// yet that Monday (one try, whatever its outcome), no note was written that day, and there
    /// is something to write about (an active course, a deadline in the next 7 days or a plan
    /// item).
    pub prepare_weekly_note: bool,
    // (No doc line: one would give the generated TypeScript a second copy of `SyncDue`.)
    pub sync_due: SyncDue,
}

/// Whether an automatic sync is due, for each reason the shell may have to ask: automatic sync
/// is on, no What's new is waiting, no sync is running, and a source that doesn't need the
/// student was last read the setting's interval ago or never, with no retry wait running
/// (`auto_sync`). Each trigger has its own clock, since they read different things: the two
/// can differ. The shell passes the trigger that is true to `sync_all`, starts nothing else
/// on it, and shows nothing when the run is refused or fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SyncDue {
    /// From the app's timer (`AutoSyncTrigger::Unattended`): deadlines and announcements are
    /// the interval old.
    pub unattended: bool,
    /// When the student is at the app (`AutoSyncTrigger::Attended`): they just opened it, did
    /// something in its window after it came to the front, closed What's new or changed the
    /// setting. Ask for this one first then. The last full sync is the interval old, or a
    /// course waits for its first one.
    pub attended: bool,
}

/// The most items of each list in `StartupTasks` (the totals say how many there are).
pub const STARTUP_LIST_MAX: usize = 20;

/// One update check and how it ended (`record_update_check`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UpdateCheckRecord {
    pub at: Timestamp,
    pub channel: UpdateChannel,
    pub outcome: UpdateCheckOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum UpdateCheckOutcome {
    UpToDate,
    Available {
        version: String,
    },
    /// A short code (e.g. `network`, `signature`, `manifest`), never a message or URL.
    Error {
        code: String,
    },
}

/// How this process's launch was classified (computed once, by the first `startup_tasks`).
#[derive(Clone, Debug, Default)]
pub(crate) struct LaunchClass {
    /// The What's new of an update, this launch's or an earlier one's that wasn't closed.
    waiting: Option<WaitingWhatsNew>,
    /// The version this launch updated from; `None` for 0.1 or when not an update.
    updated_from: Option<String>,
}

/// What's new since a version, not closed yet (`None`: since 0.1, i.e. all of it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WaitingWhatsNew {
    since: Option<String>,
}

impl App {
    /// The shell that opened this app (default `Desktop`); set it before the first
    /// `startup_tasks`. Only the Mac app's FFI calls it.
    pub fn set_shell(&self, shell: Shell) {
        *self.state.shell.lock().unwrap_or_else(|e| e.into_inner()) = shell;
        // Classified again with this shell's keys.
        *self.state.launch.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(crate) fn shell(&self) -> Shell {
        *self.state.shell.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The student's update settings (defaults when never set or unparseable; a failed read is
    /// an error, never the defaults).
    pub fn update_prefs(&self) -> Result<UpdatePrefs> {
        prefs_in(&self.read_store()?)
    }

    pub fn set_update_prefs(&self, prefs: UpdatePrefs) -> Result<()> {
        Ok(self.write_store()?.set_setting(PREFS_KEY, &prefs)?)
    }

    /// The channel updates come from: the student's choice, else Beta for a pre-release build
    /// (e.g. 0.3.0-alpha.1) and Stable otherwise.
    pub fn effective_update_channel(&self) -> Result<UpdateChannel> {
        Ok(self
            .update_prefs()?
            .channel
            .unwrap_or_else(|| default_channel(env!("CARGO_PKG_VERSION"))))
    }

    /// What to do at launch and on the app's timer (see the module docs). `now` is the caller's
    /// clock, so the answer is testable and follows a long-running app.
    pub fn startup_tasks(&self, now: Timestamp) -> Result<StartupTasks> {
        let launch = self.launch_class()?;
        let shell = self.shell();
        let store = self.read_store()?;
        let whats_new = match launch.waiting {
            Some(WaitingWhatsNew { since }) if !whats_new_acknowledged(&store, shell)? => {
                let topics = topics_for(shell, since.as_deref());
                Some(WhatsNew { since, topics })
            }
            _ => None,
        };
        // A failed read fails the call (the app asks again on its timer): it must never look like
        // "checks on", "disclosed" or "never checked".
        let prefs = prefs_in(&store)?;
        let disclosed: bool = store.setting_or_absent(DISCLOSURE_KEY)?.unwrap_or(false);
        let last_check: Option<UpdateCheckRecord> = store.setting_or_absent(LAST_CHECK_KEY)?;
        let check_is_old = last_check.is_none_or(|check| now - check.at >= CHECK_INTERVAL);
        let tombstones = store.tombstones()?;
        let removed_files_waiting = tombstones.iter().filter(|t| t.files_pending).count();
        let purge_due = removed_files_waiting > 0 || !store.due_purges(now)?.is_empty();
        let sync_due = self.sync_due(&store, now, whats_new.is_some())?;
        drop(store);
        // Reminders, offers and suggestions never keep the rest from the shell.
        let due_reminders = self.due_reminders(now).unwrap_or_else(|err| {
            tracing::warn!(target: "pagelamp::reminders", "due reminders failed: {:?}", err.kind);
            Vec::new()
        });
        let mut calendar_offers = self.unsnoozed_calendar_offers().unwrap_or_else(|err| {
            tracing::warn!(target: "pagelamp::calendar", "offers failed: {:?}", err.kind);
            Vec::new()
        });
        let mut removal_suggestions = match self.lifecycle_summary() {
            Ok(summary) if summary.show_banner => summary.suggested,
            Ok(_) => Vec::new(),
            Err(err) => {
                tracing::warn!(target: "pagelamp::lifecycle", "suggestions failed: {:?}", err.kind);
                Vec::new()
            }
        };
        let prepare_weekly_note = self.weekly_note_due(now).unwrap_or_else(|err| {
            tracing::warn!(target: "pagelamp::ai", "weekly note check failed: {:?}", err.kind);
            false
        });
        let calendar_offers_total = u32::try_from(calendar_offers.len()).unwrap_or(u32::MAX);
        let removal_suggestions_total =
            u32::try_from(removal_suggestions.len()).unwrap_or(u32::MAX);
        calendar_offers.truncate(STARTUP_LIST_MAX);
        removal_suggestions.truncate(STARTUP_LIST_MAX);
        Ok(StartupTasks {
            update_check_due: prefs.auto_check && disclosed && whats_new.is_none() && check_is_old,
            sync_due,
            whats_new,
            updated_from: launch.updated_from,
            due_reminders,
            purge_due,
            removed_files_waiting: u32::try_from(removed_files_waiting).unwrap_or(u32::MAX),
            calendar_offers,
            calendar_offers_total,
            removal_suggestions,
            removal_suggestions_total,
            prepare_weekly_note,
        })
    }

    /// Whether this shell's What's new is waiting to be read (an automatic sync waits for it).
    pub(crate) fn whats_new_waiting(&self) -> Result<bool> {
        let launch = self.launch_class()?;
        Ok(launch.waiting.is_some() && !whats_new_acknowledged(&self.read_store()?, self.shell())?)
    }

    /// The student closed this shell's What's new. The desktop app's update-check topic counts
    /// as the update disclosure (the Mac app never shows that topic).
    pub fn acknowledge_whats_new(&self) -> Result<()> {
        let launch = self.launch_class()?;
        let shell = self.shell();
        let store = self.write_store()?;
        let shown = launch
            .waiting
            .map(|w| topics_for(shell, w.since.as_deref()));
        if shown.is_some_and(|topics| topics.contains(&WhatsNewTopic::UpdateCheck)) {
            store.set_setting(DISCLOSURE_KEY, &true)?;
        }
        store.set_setting(shell.whats_new_ack_key(), &env!("CARGO_PKG_VERSION"))?;
        store.remove_setting(shell.whats_new_waiting_key())?;
        Ok(())
    }

    /// The student saw what the update check sends (onboarding, fresh installs).
    pub fn acknowledge_update_disclosure(&self) -> Result<()> {
        Ok(self.write_store()?.set_setting(DISCLOSURE_KEY, &true)?)
    }

    /// Remember how an update check ended (for `startup_tasks` and diagnostic reports).
    pub fn record_update_check(&self, record: UpdateCheckRecord) -> Result<()> {
        Ok(self.write_store()?.set_setting(LAST_CHECK_KEY, &record)?)
    }

    pub fn last_update_check(&self) -> Result<Option<UpdateCheckRecord>> {
        Ok(self.read_store()?.setting_or_absent(LAST_CHECK_KEY)?)
    }

    /// Classify this launch once per process: a fresh install gets no What's new (its
    /// acknowledgement is set to this version), an upgrade does, until the student closes it; the
    /// running version is recorded for the next launch.
    fn launch_class(&self) -> Result<LaunchClass> {
        let mut cached = self.state.launch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(launch) = cached.as_ref() {
            return Ok(launch.clone());
        }
        let current = env!("CARGO_PKG_VERSION");
        let shell = self.shell();
        let store = self.write_store()?;
        // Before any write: a failed read leaves the launch unclassified, and the next call
        // tries again.
        let last_run: Option<String> = store.setting_or_absent(shell.last_run_key())?;
        let waiting: Option<WaitingWhatsNew> =
            store.setting_or_absent(shell.whats_new_waiting_key())?;
        let closed: Option<String> = store.setting_or_absent(shell.whats_new_ack_key())?;
        let closed = closed.is_some() && closed == last_run;
        let waiting = waiting.filter(|_| !closed);
        let all = WaitingWhatsNew { since: None };
        let (waiting, updated_from) = match last_run {
            // Quit while What's new was open: it is still to be read.
            Some(last) if last == current => (waiting, None),
            // One that an earlier update left unread starts where that one did. v0.3.0-alpha.1
            // didn't record that it waits, only that it was closed (a fresh install counts as
            // closed), and the only version before it was 0.1.
            Some(last) => {
                let since = closed.then(|| last.clone());
                let update = WaitingWhatsNew { since };
                (Some(waiting.unwrap_or(update)), Some(last))
            }
            // 0.1 never recorded a version: for the desktop app it is an update if 0.1 left
            // data behind, as it was when this app opened the data dir (a new user's onboarding
            // adds a source before the shell asks for its startup tasks), and no disclosure was
            // confirmed: 0.1 had no settings, so that one means a new user quit during the
            // onboarding. The Mac app never ran before: its first run, with nothing to show.
            None => {
                let onboarding = store.setting_or_absent::<bool>(DISCLOSURE_KEY)?.is_some();
                let upgrade =
                    shell == Shell::Desktop && self.state.used_before_at_open && !onboarding;
                (upgrade.then_some(all), None)
            }
        };
        let waiting = waiting.filter(|w| !topics_for(shell, w.since.as_deref()).is_empty());
        // The running version last: should a write fail, the next launch is the update again.
        match &waiting {
            Some(waiting) => store.set_setting(shell.whats_new_waiting_key(), waiting)?,
            // Nothing to show counts as closed, so that the next update starts here.
            None => store.set_setting(shell.whats_new_ack_key(), &current)?,
        }
        store.set_setting(shell.last_run_key(), &current)?;
        let launch = LaunchClass {
            waiting,
            updated_from,
        };
        *cached = Some(launch.clone());
        Ok(launch)
    }
}

/// Beta for pre-release builds, Stable otherwise.
fn default_channel(version: &str) -> UpdateChannel {
    match semver::Version::parse(version) {
        Ok(v) if v.pre.is_empty() => UpdateChannel::Stable,
        Ok(_) => UpdateChannel::Beta,
        Err(_) => UpdateChannel::Stable,
    }
}

/// The What's new topics that `running` has and `since` hadn't (`None`: from 0.1, i.e. all that
/// `running` has).
fn topics_since(since: Option<&str>, running: &str) -> Vec<WhatsNewTopic> {
    let since = since.and_then(|v| semver::Version::parse(v).ok());
    let running = release_of(&semver::Version::parse(running).expect("valid version"));
    WHATS_NEW
        .iter()
        .filter(|(_, introduced)| {
            let introduced = semver::Version::parse(introduced).expect("valid version");
            introduced <= running && since.as_ref().is_none_or(|since| *since < introduced)
        })
        .map(|(topic, _)| *topic)
        .collect()
}

/// The release a version stands for. A test build X.n.k is built for the release X.(n+1)
/// (docs/release-runbook.md, "The test channel"): 0.3.0-alpha.3.1 stands for 0.3.0-alpha.4, and
/// 0.3.0-beta.0.1 for 0.3.0-beta.1. Any other version stands for itself.
fn release_of(version: &semver::Version) -> semver::Version {
    let parts: Vec<&str> = version.pre.split('.').collect();
    let [name, n, _, ..] = parts[..] else {
        return version.clone();
    };
    let next = n.parse::<u64>().ok().and_then(|n| n.checked_add(1));
    let pre = next.and_then(|next| semver::Prerelease::new(&format!("{name}.{next}")).ok());
    match pre {
        Some(pre) => semver::Version {
            pre,
            ..version.clone()
        },
        None => version.clone(),
    }
}

/// `topics_since` in this build as `shell` shows them. A row shows only in a shell that does the
/// thing and has the row: the Mac app never gets the update-check topic (Sparkle updates it), nor
/// the automatic sync one for as long as it doesn't run the timer, nor the Canvas coverage, course
/// removal, term dates and syllabus reading ones while it has no entry for them (it isn't part
/// of the releases that introduce them, and doesn't show what a sync didn't read, remove
/// courses, copy dates to other courses, or read a syllabus, yet).
fn topics_for(shell: Shell, since: Option<&str>) -> Vec<WhatsNewTopic> {
    shown_by(shell, topics_since(since, env!("CARGO_PKG_VERSION")))
}

fn shown_by(shell: Shell, mut topics: Vec<WhatsNewTopic>) -> Vec<WhatsNewTopic> {
    if shell != Shell::Desktop {
        topics.retain(|topic| {
            !matches!(
                topic,
                WhatsNewTopic::UpdateCheck
                    | WhatsNewTopic::AutoSync
                    | WhatsNewTopic::CanvasCoverage
                    | WhatsNewTopic::CourseRemoval
                    | WhatsNewTopic::TermDates
                    | WhatsNewTopic::SyllabusReading
                    | WhatsNewTopic::Deadlines
            )
        });
    }
    topics
}

fn whats_new_acknowledged(store: &Store, shell: Shell) -> Result<bool> {
    Ok(store
        .setting_or_absent::<String>(shell.whats_new_ack_key())?
        .is_some_and(|version| version == env!("CARGO_PKG_VERSION")))
}

/// The student's update settings in `store` (see `App::update_prefs`).
fn prefs_in(store: &Store) -> Result<UpdatePrefs> {
    Ok(store.setting_or_absent(PREFS_KEY)?.unwrap_or_default())
}

/// "2026-10-01 14:03 UTC (beta): up_to_date | available 0.3.0-alpha.2 | error network".
pub(crate) fn describe_check(record: &UpdateCheckRecord) -> String {
    let channel = match record.channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Beta => "beta",
    };
    let outcome = match &record.outcome {
        UpdateCheckOutcome::UpToDate => "up_to_date".to_string(),
        UpdateCheckOutcome::Available { version } => format!("available {version}"),
        UpdateCheckOutcome::Error { code } => format!("error {code}"),
    };
    format!(
        "{} ({channel}): {outcome}",
        record.at.format("%Y-%m-%d %H:%M UTC")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_release_builds_default_to_beta() {
        assert_eq!(default_channel("0.3.0-alpha.1"), UpdateChannel::Beta);
        assert_eq!(default_channel("0.3.0"), UpdateChannel::Stable);
        assert_eq!(default_channel("not a version"), UpdateChannel::Stable);
    }

    #[test]
    fn topics_are_the_ones_introduced_after_the_old_version_up_to_this_one() {
        use WhatsNewTopic::*;
        let all = [
            UpdateCheck,
            CourseWeeks,
            AutoSync,
            CanvasCoverage,
            CourseRemoval,
            TermDates,
            SyllabusReading,
            Deadlines,
            AiWriting,
            Reminders,
        ];
        let beta_2 = |since| topics_since(since, "0.3.0-beta.2");
        assert_eq!(beta_2(None), all);
        assert_eq!(beta_2(Some("0.1.0")), all);
        // The reminders' screens come with beta.2, and so does their topic.
        assert_eq!(beta_2(Some("0.3.0-beta.1")), [Reminders]);
        assert_eq!(topics_since(Some("0.3.0-beta.1"), "0.3.0"), [Reminders]);
        let to_beta_1 = &all[..9];
        let beta_1 = |since| topics_since(since, "0.3.0-beta.1");
        assert_eq!(beta_1(None), to_beta_1);
        // Pre-releases order as semver does: alpha.1 < alpha.2 < alpha.3 < beta.1 < 0.3.0.
        assert_eq!(beta_1(Some("0.3.0-alpha.1")), to_beta_1[4..]);
        assert_eq!(beta_1(Some("0.3.0-alpha.2")), to_beta_1[6..]);
        assert_eq!(beta_1(Some("0.3.0-alpha.3")), [Deadlines, AiWriting]);
        assert!(beta_1(Some("0.3.0-beta.1")).is_empty());
        assert!(topics_since(Some("0.3.0-beta.2"), "0.3.0").is_empty());
        // A test build before alpha.1 (0.3.0-alpha.0.x) sorts before it: its students see
        // the rows too.
        assert_eq!(beta_1(Some("0.3.0-alpha.0.4")), to_beta_1);

        // alpha.4 has no screens for beta.1's topics, so it doesn't announce them; beta.1 then does.
        let alpha_4 = |since| topics_since(since, "0.3.0-alpha.4");
        assert!(alpha_4(Some("0.3.0-alpha.3")).is_empty());
        assert_eq!(alpha_4(Some("0.3.0-alpha.2")), [SyllabusReading]);
        assert_eq!(alpha_4(None), all[..7]);
        assert_eq!(beta_1(Some("0.3.0-alpha.4")), [Deadlines, AiWriting]);

        // A test build has the topics of the release it is built for.
        let from_alpha_3 = |running| topics_since(Some("0.3.0-alpha.3"), running);
        assert!(from_alpha_3("0.3.0-alpha.3.1").is_empty());
        assert_eq!(from_alpha_3("0.3.0-beta.0.1"), [Deadlines, AiWriting]);
        assert_eq!(
            topics_since(Some("0.3.0-alpha.2"), "0.3.0-alpha.2.1"),
            [SyllabusReading]
        );

        // The Mac app's list leaves out the rows that only the desktop app has.
        assert_eq!(shown_by(Shell::Desktop, all.to_vec()), all);
        assert_eq!(
            shown_by(Shell::Mac, all.to_vec()),
            [CourseWeeks, AiWriting, Reminders]
        );
    }

    #[test]
    fn a_test_build_stands_for_the_next_release() {
        for (version, release) in [
            ("0.3.0-alpha.3.1", "0.3.0-alpha.4"),
            ("0.3.0-alpha.3.12", "0.3.0-alpha.4"),
            ("0.3.0-alpha.0.4", "0.3.0-alpha.1"),
            ("0.3.0-beta.0.1", "0.3.0-beta.1"),
            ("0.3.0-alpha.1.0.1", "0.3.0-alpha.2"),
            ("0.3.0-alpha.4", "0.3.0-alpha.4"),
            ("0.3.0-beta.1", "0.3.0-beta.1"),
            ("0.3.0", "0.3.0"),
            ("0.3.0-alpha.x.1", "0.3.0-alpha.x.1"),
        ] {
            let parse = |v| semver::Version::parse(v).unwrap();
            assert_eq!(release_of(&parse(version)), parse(release), "{version}");
        }
    }

    /// Every topic has a row (the version that introduced it) and desktop copy in both
    /// languages: a build never announces a topic without words, nor forgets one.
    #[test]
    fn every_topic_has_a_row_and_desktop_copy() {
        fn names(value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, value) in map {
                        match (key.as_str(), value) {
                            ("const", serde_json::Value::String(name)) => out.push(name.clone()),
                            ("enum", serde_json::Value::Array(list)) => out
                                .extend(list.iter().filter_map(|v| v.as_str().map(str::to_string))),
                            _ => names(value, out),
                        }
                    }
                }
                serde_json::Value::Array(items) => items.iter().for_each(|item| names(item, out)),
                _ => {}
            }
        }
        let schema = serde_json::to_value(schemars::schema_for!(WhatsNewTopic)).unwrap();
        let mut topics = Vec::new();
        names(&schema, &mut topics);
        topics.sort();
        topics.dedup();
        assert!(topics.len() >= 3, "{schema}");
        let mut rows: Vec<String> = WHATS_NEW
            .iter()
            .map(|(topic, _)| {
                serde_json::to_value(topic)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        rows.sort();
        assert_eq!(rows, topics, "one WHATS_NEW row per topic");
        for language in ["en", "zh-CN"] {
            let path = format!(
                "{}/../../apps/desktop/src/i18n/locales/{language}/updates.json",
                env!("CARGO_MANIFEST_DIR")
            );
            let copy: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            for topic in &topics {
                for field in ["title", "body"] {
                    let text = copy["whatsNew"]["topics"][topic][field].as_str();
                    assert!(
                        text.is_some_and(|text| !text.trim().is_empty()),
                        "{language}: whatsNew.topics.{topic}.{field}"
                    );
                }
            }
        }
    }
}
