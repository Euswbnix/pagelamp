//! The calls behind one reading, counted as they happen, so that the ceiling covers all of them.
//!
//! PageLamp may make several calls for a reading: a call that breaks off is tried again (three
//! tries at most), a server that refuses the answer format is asked in a simpler one, and an
//! answer that doesn't fit the format is sent back once for a repair. Its ledger has the tokens
//! of all of them, but guesses them where the provider gave no count. A guess can be too low, and
//! nobody can tell which call it was for, so in such a reading every call that a provider may bill
//! counts here at the most it can cost:
//!
//! - a try that failed, unless the provider refused the request with an HTTP status: the same
//!   error inside an answer that had begun isn't free (`may_be_billed`);
//! - the answers, used or thrown away.
//!
//! Room for a call and a repair is kept before a reading starts. A failed try takes some of it;
//! when another one doesn't fit any more, the reading is stopped while the driver waits before
//! trying again, so that call is never sent.
//!
//! The driver tells of a failed try in its log only. `listen` hears it there: no text is read,
//! only why the try failed. A test compares the calls counted with the calls a server got.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use anyhow::{Result, ensure};
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::{Event, Metadata, Subscriber, span};

/// The most one call can cost, in micro-dollars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallCosts {
    pub first: u64,
    /// The prompt and the first answer again, and another answer.
    pub repair: u64,
}

impl CallCosts {
    /// What a reading needs under the ceiling. Any model's server may refuse the answer format,
    /// and then a repair can follow.
    pub fn reading(self) -> u64 {
        self.first.saturating_add(self.repair)
    }
}

/// How the last call of a reading ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastCall {
    /// It brought an answer, usable or not.
    Answered,
    /// It failed, and the driver said so.
    Failed,
    /// Nobody said.
    Unknown,
}

/// What a reading counts against the ceiling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charge {
    pub micro_usd: u64,
    /// Calls that may be billed although PageLamp has no tokens of them.
    pub unrecorded_calls: u32,
}

/// Counts the calls of one reading.
pub struct Meter {
    costs: CallCosts,
    /// What the reading may use of the ceiling.
    room: u64,
    state: Mutex<State>,
    stop: Notify,
}

#[derive(Default)]
struct State {
    started: bool,
    repairing: bool,
    /// Failed tries that may be billed.
    failed: Charge,
    last_failure: Option<String>,
    stopped: bool,
}

impl Meter {
    pub fn new(costs: CallCosts, room: u64) -> Arc<Meter> {
        Arc::new(Meter {
            costs,
            room,
            state: Mutex::default(),
            stop: Notify::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The prompt is on its way.
    pub fn started(&self) {
        self.state().started = true;
    }

    /// An answer came that doesn't fit the format: the repair call is next.
    pub fn repairing(&self) {
        self.state().repairing = true;
    }

    /// A try failed for the reason `kind` (PageLamp's code). `status`: the provider answered the
    /// request itself with an HTTP error.
    pub fn failed(&self, kind: &str, status: bool) {
        let mut state = self.state();
        state.last_failure = Some(kind.to_string());
        if status && !may_be_billed(kind) {
            return;
        }
        let answered = if state.repairing { self.costs.first } else { 0 };
        let next = if state.repairing {
            self.costs.repair
        } else {
            self.costs.reading()
        };
        let this = if state.repairing {
            self.costs.repair
        } else {
            self.costs.first
        };
        state.failed.micro_usd = state.failed.micro_usd.saturating_add(this);
        state.failed.unrecorded_calls += 1;
        let used = state.failed.micro_usd.saturating_add(answered);
        if used.saturating_add(next) > self.room {
            state.stopped = true;
            self.stop.notify_one();
        }
    }

    /// Resolves when another try wouldn't fit under the ceiling.
    pub async fn no_room_left(&self) {
        self.stop.notified().await;
    }

    pub fn stopped(&self) -> bool {
        self.state().stopped
    }

    /// Whether the last failure the driver spoke of was `kind`.
    pub fn last_failure_was(&self, kind: &str) -> bool {
        self.state().last_failure.as_deref() == Some(kind)
    }

    /// The reading is over. `recorded`: what the tokens in PageLamp's ledger cost; they cover
    /// every call that was answered.
    pub fn charge(&self, recorded: Option<u64>, last: LastCall) -> Charge {
        let state = self.state();
        let mut charge = state.failed;
        if !state.started {
            return charge;
        }
        if let Some(recorded) = recorded {
            charge.micro_usd = charge.micro_usd.saturating_add(recorded);
            return charge;
        }
        let mut add = |micro_usd: u64| {
            charge.micro_usd = charge.micro_usd.saturating_add(micro_usd);
            charge.unrecorded_calls += 1;
        };
        if state.repairing {
            add(self.costs.first);
        }
        if last != LastCall::Failed {
            add(if state.repairing {
                self.costs.repair
            } else {
                self.costs.first
            });
        }
        charge
    }

    /// Hear the driver's failed tries until the returned value goes. One reading at a time.
    pub fn watch(self: &Arc<Meter>) -> Watching {
        *watched() = Some(self.clone());
        Watching
    }
}

/// Whether a request that was refused for the reason `kind` may still be on the bill. (A call
/// that broke off may be, whatever the reason: `Meter::failed`.)
pub fn may_be_billed(kind: &str) -> bool {
    !matches!(
        kind,
        "auth_rejected"
            | "billing_or_quota"
            | "rate_limited"
            | "invalid_request"
            | "model_not_found"
            | "context_too_long"
    )
}

// ----- the driver's log ---------------------------------------------------------------------------

static WATCHED: Mutex<Option<Arc<Meter>>> = Mutex::new(None);

fn watched() -> MutexGuard<'static, Option<Arc<Meter>>> {
    WATCHED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends `Meter::watch`.
pub struct Watching;

impl Drop for Watching {
    fn drop(&mut self) {
        *watched() = None;
    }
}

/// Listen to the driver's log, in this whole process. Without it the ceiling can't be kept, so
/// another listener in its place is an error.
pub fn listen() -> Result<()> {
    static LISTENING: OnceLock<bool> = OnceLock::new();
    let listening =
        LISTENING.get_or_init(|| tracing::subscriber::set_global_default(DriverLog).is_ok());
    ensure!(
        *listening,
        "the calls can't be counted, so the ceiling can't be kept"
    );
    Ok(())
}

/// Takes the driver's "model call failed" lines and nothing else. It writes nothing.
struct DriverLog;

impl Subscriber for DriverLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target() == "pagelamp::llm"
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::INFO)
    }

    fn event(&self, event: &Event<'_>) {
        let mut line = FailedTry::default();
        event.record(&mut line);
        if let (Some(kind), true) = (&line.kind, line.counts_tries)
            && let Some(meter) = &*watched()
        {
            meter.failed(kind, line.status);
        }
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

/// The fields that make a line one about a failed try.
#[derive(Default)]
struct FailedTry {
    kind: Option<String>,
    counts_tries: bool,
    /// It has an HTTP status: the request was refused, and no answer had begun.
    status: bool,
}

impl Visit for FailedTry {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "kind" {
            self.kind = Some(value.to_string());
        }
    }

    fn record_u64(&mut self, field: &Field, _: u64) {
        self.counts_tries |= field.name() == "tries";
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        // The driver logs an `Option` here.
        if field.name() == "status" {
            self.status = format!("{value:?}") != "None";
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COSTS: CallCosts = CallCosts {
        first: 10,
        repair: 15,
    };

    fn meter(room: u64) -> Arc<Meter> {
        let meter = Meter::new(COSTS, room);
        meter.started();
        meter
    }

    fn charge(micro_usd: u64, unrecorded_calls: u32) -> Charge {
        Charge {
            micro_usd,
            unrecorded_calls,
        }
    }

    #[test]
    fn a_reading_that_works_at_once_costs_its_tokens() {
        assert_eq!(meter(25).charge(Some(4), LastCall::Answered), charge(4, 0));
        // Nothing was sent.
        let blocked = Meter::new(COSTS, 25);
        assert_eq!(blocked.charge(None, LastCall::Unknown), charge(0, 0));
    }

    /// Only the last try's tokens are recorded: the ones before it may be billed too.
    #[test]
    fn every_try_that_broke_off_counts() {
        let meter = meter(100);
        meter.failed("network", false);
        meter.failed("overloaded", true);
        assert_eq!(meter.charge(Some(4), LastCall::Answered), charge(24, 2));
        meter.failed("timeout", false);
        assert_eq!(meter.charge(None, LastCall::Failed), charge(30, 3));
    }

    /// Being refused at the end doesn't make the calls before it free.
    #[test]
    fn a_refusal_is_free_but_not_what_came_before_it() {
        let refused = meter(100);
        refused.failed("rate_limited", true);
        assert_eq!(refused.charge(None, LastCall::Failed), charge(0, 0));
        let after_a_break = meter(100);
        after_a_break.failed("network", false);
        after_a_break.failed("rate_limited", true);
        assert_eq!(after_a_break.charge(None, LastCall::Failed), charge(10, 1));
        // The first answer came and was billed; its repair was refused.
        let repair = meter(100);
        repair.repairing();
        repair.failed("rate_limited", true);
        assert_eq!(repair.charge(None, LastCall::Failed), charge(10, 1));
    }

    /// The same reasons come up inside an answer that had begun: the prompt was read.
    #[test]
    fn a_refusal_without_a_status_isn_t_free() {
        for kind in ["rate_limited", "invalid_request"] {
            let meter = meter(100);
            meter.failed(kind, false);
            assert_eq!(
                meter.charge(None, LastCall::Failed),
                charge(10, 1),
                "{kind}"
            );
        }
    }

    #[test]
    fn answers_that_were_thrown_away_count() {
        let wrong_format = meter(100);
        assert_eq!(wrong_format.charge(None, LastCall::Answered), charge(10, 1));
        let twice = meter(100);
        twice.repairing();
        assert_eq!(twice.charge(None, LastCall::Answered), charge(25, 2));
        // A repair that worked: both calls are in the recorded tokens.
        assert_eq!(twice.charge(Some(7), LastCall::Answered), charge(7, 0));
        // A repair that broke off once before it worked.
        twice.failed("network", false);
        assert_eq!(twice.charge(Some(7), LastCall::Answered), charge(22, 1));
    }

    #[test]
    fn it_stops_before_a_call_that_might_not_fit() {
        // The failed try, the next one and its repair: 10 + 10 + 15.
        for (room, stops) in [(35, false), (34, true)] {
            let meter = meter(room);
            meter.failed("rate_limited", true);
            assert!(!meter.stopped(), "a refusal takes no room");
            meter.failed("network", false);
            assert_eq!(meter.stopped(), stops, "{room}");
            // What was spent fits whatever comes back.
            assert!(meter.charge(None, LastCall::Failed).micro_usd <= room);
        }
        // The first answer, the failed repair and another one: 10 + 15 + 15.
        for (room, stops) in [(40, false), (39, true)] {
            let meter = meter(room);
            meter.repairing();
            meter.failed("timeout", false);
            assert_eq!(meter.stopped(), stops, "{room}");
        }
    }

    #[test]
    fn only_refused_requests_are_certainly_free() {
        for free in ["auth_rejected", "rate_limited", "invalid_request"] {
            assert!(!may_be_billed(free), "{free}");
        }
        for unsure in ["network", "timeout", "overloaded", "internal", "bad_output"] {
            assert!(may_be_billed(unsure), "{unsure}");
        }
    }
}
