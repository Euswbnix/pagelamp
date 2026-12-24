//! A run's row in the usage ledger (`ai_usage`), from its first request to its end.
//!
//! - It is written as the run's first request is let go: the estimated input, with the cost the
//!   budget check counted, in one transaction with that check. So the check of another run counts
//!   this one, and a run that dies with the process (Ctrl-C, quitting) leaves its estimate.
//! - Before each further request it takes what the run has used so far and what one more call can
//!   cost, if the budget has room for both.
//! - At the run's end its real counts replace the estimate. A run stopped before its first
//!   request has no row.

use std::sync::{Arc, Mutex, MutexGuard};

use chrono::Utc;
use pagelamp_core::ai::{AiFeature, BlockReason, UsageRecord};
use pagelamp_core::model::Timestamp;
use pagelamp_core::store::{Store, usage_cutoff};
use pagelamp_llm::estimate::Estimate;
use pagelamp_llm::{BeforeCall, NextCall, Usage};

use super::run::{RunBackend, RunCost, RunRequest};
use super::settings::backend_key;
use super::{TokenUsage, usage};
use crate::{App, AppError, Result};

/// The outcome of a run in progress, and of one whose process ended before it did.
pub(crate) const UNFINISHED: &str = "unfinished";

/// What a run asks of the store as its first request is let go, in that very transaction, and
/// writes there: `Some` is why the request may not go. (Monday's note takes its day.)
pub(crate) type FirstRequest =
    Arc<dyn Fn(&Store) -> pagelamp_core::Result<Option<AppError>> + Send + Sync>;

/// How a run's cost is known, for its usage row.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Billing {
    /// An API key: what its calls cost, if a price is known (`Usage::micro_usd`).
    Priced,
    /// A model on this computer.
    OnDevice,
    /// A model that a server on this computer runs in the cloud: the price list doesn't know it
    /// (it would count the server as free).
    Unpriced,
    /// A run of the ChatGPT plan (its weekly cap counts it).
    Plan,
}

pub(crate) struct RunLedger {
    app: App,
    backend: RunBackend,
    backend_key: String,
    model: String,
    feature: AiFeature,
    billing: Billing,
    estimate: Estimate,
    override_budget: bool,
    first_request: Option<FirstRequest>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The row's id and time, once a request was let go.
    row: Option<(i64, Timestamp)>,
    /// Why one wasn't, when neither the feature's gate nor a cancel was the reason.
    refused: Option<AppError>,
}

impl RunLedger {
    pub(crate) fn new(app: &App, run: &RunRequest<'_>, billing: Billing) -> Result<Arc<Self>> {
        Ok(Arc::new(RunLedger {
            app: app.clone(),
            backend: run.backend.clone(),
            backend_key: backend_key(&run.choice.backend),
            model: run.choice.model.clone(),
            feature: run.feature,
            billing,
            estimate: app.run_estimate(
                run.choice,
                run.destination,
                &run.prompt,
                &run.output,
                run.max_output_tokens,
            )?,
            override_budget: run.override_budget,
            first_request: run.first_request.clone(),
            state: Mutex::default(),
        }))
    }

    /// What `run` asks before each of its requests (retries and a repair too): that it wasn't
    /// stopped, its feature's gate, and the budget.
    pub(crate) fn before_call(self: &Arc<Self>, run: &RunRequest<'_>) -> BeforeCall {
        let (ledger, may_send) = (Arc::clone(self), Arc::clone(&run.may_send));
        let cancel = run.cancel.clone();
        Arc::new(move |used| {
            if cancel.is_cancelled() || !may_send() {
                return NextCall::Cancel;
            }
            ledger.let_go(used).unwrap_or_else(|err| {
                tracing::warn!(target: "pagelamp::ai", "no request without its usage row: {err}");
                ledger.state().refused = Some(err);
                NextCall::Stop
            })
        })
    }

    fn let_go(&self, used: &Usage) -> Result<NextCall> {
        let mut state = self.state();
        self.app
            .write_store()?
            .in_transaction(|store| Ok(self.reserve(store, &mut state, used)))?
    }

    /// The run has `used` this much: if one more call may be paid for, put it in the row.
    fn reserve(&self, store: &Store, state: &mut State, used: &Usage) -> Result<NextCall> {
        if self.backend.gone(store)? {
            return Ok(NextCall::Cancel); // removed meanwhile, its key too
        }
        if state.row.is_none()
            && let Some(first) = &self.first_request
            && let Some(why) = first(store)?
        {
            state.refused = Some(why);
            return Ok(NextCall::Stop);
        }
        let (at, next) = match state.row {
            None => (Utc::now(), self.estimate.micro_usd_budget),
            Some((id, at)) => {
                // What was used is spent; the call it was an estimate of is over.
                store.update_ai_usage(id, &self.record(at, &self.model, used, UNFINISHED))?;
                (at, self.estimate.micro_usd_call)
            }
        };
        let next = next.filter(|_| self.billing == Billing::Priced);
        let blocked = match self.billing {
            Billing::Priced if !self.override_budget && usage::over_budget(store, next)? => {
                Some(BlockReason::BudgetReached)
            }
            Billing::Plan if state.row.is_none() && self.app.codex_cap_reached(store)? => {
                Some(BlockReason::WeeklyRunCapReached)
            }
            _ => None,
        };
        if let Some(reason) = blocked {
            state.refused = Some(AppError::blocked(reason, reason.as_str()));
            return Ok(NextCall::Stop);
        }
        let in_flight = Usage {
            input_uncached: used.input_uncached + self.estimate.input_tokens,
            estimated: true,
            micro_usd: next.map_or(used.micro_usd, |next| {
                Some(used.micro_usd.unwrap_or(0).saturating_add(next))
            }),
            ..*used
        };
        let record = self.record(at, &self.model, &in_flight, UNFINISHED);
        match state.row {
            Some((id, _)) => store.update_ai_usage(id, &record)?,
            None => state.row = Some((store.record_ai_usage(&record)?, at)),
        }
        Ok(NextCall::Send)
    }

    /// Why no request was let go, if none was.
    pub(crate) fn nothing_sent(&self) -> Option<AppError> {
        let mut state = self.state();
        let refused = state.refused.take().unwrap_or_else(AppError::cancelled);
        state.row.is_none().then_some(refused)
    }

    /// The run ended: its row gets what it really used, and the model that answered. Returns the
    /// counts and the cost as the facade shows them. If that can't be stored, the estimate stays, and the
    /// answer is kept. (With "remove all AI data" meanwhile, its row is gone and stays so.)
    pub(crate) fn close(&self, model: &str, used: &Usage, outcome: &str) -> RunCost {
        let row = self.state().row;
        let at = row.map_or_else(Utc::now, |(_, at)| at);
        let record = self.record(at, model, used, outcome);
        if let Some((id, _)) = row {
            let closed = self.app.write_store().and_then(|store| {
                store.update_ai_usage(id, &record)?;
                // The ledger's 13 months: older rows go with each run (and at each sync).
                Ok(store.prune_ai_usage(usage_cutoff(Utc::now()))?)
            });
            if let Err(err) = closed {
                tracing::warn!(target: "pagelamp::ai", "closing a run's usage row failed: {err}");
            }
        }
        RunCost {
            usage: TokenUsage {
                input_tokens: used.input(),
                cached_input_tokens: used.cache_read,
                output_tokens: used.output,
                reasoning_tokens: used.reasoning,
            },
            micro_usd: record.micro_usd,
            estimated: used.estimated,
        }
    }

    /// The request let go was never made (Codex couldn't start).
    pub(crate) fn take_back(&self) -> Result<()> {
        if let Some((id, at)) = self.state().row.take() {
            self.app.write_store()?.delete_ai_usage(id, at)?;
        }
        Ok(())
    }

    fn record(&self, at: Timestamp, model: &str, used: &Usage, outcome: &str) -> UsageRecord {
        let (micro_usd, cost_basis) = match self.billing {
            Billing::Priced if used.micro_usd.is_some() => (used.micro_usd, "priced"),
            Billing::Priced | Billing::Unpriced => (None, "unpriced"),
            Billing::OnDevice => (Some(0), "free_on_device"),
            Billing::Plan => (None, "plan"),
        };
        UsageRecord {
            at,
            backend: self.backend_key.clone(),
            model: model.to_string(),
            feature: self.feature,
            input_uncached: used.input_uncached,
            cache_read: used.cache_read,
            cache_write: used.cache_write,
            output: used.output,
            reasoning: used.reasoning,
            micro_usd,
            cost_basis: cost_basis.to_string(),
            estimated: used.estimated,
            outcome: outcome.to_string(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use pagelamp_core::ai::{Destination, Effort, ProviderRow};
    use pagelamp_core::ai_gate::{GatedContext, assemble};
    use pagelamp_core::secrets::MemorySecrets;
    use pagelamp_llm::{CancellationToken, OutputSpec};

    use super::super::{BackendRef, ModelChoice, prompts};
    use super::*;
    use crate::AppErrorKind;

    /// An app with OpenAI as a provider. (Nothing here sends anything.)
    fn app_in(dir: &std::path::Path) -> App {
        let app =
            App::open_at_with_secrets(dir.join("data"), Arc::new(MemorySecrets::new())).unwrap();
        let provider = ProviderRow {
            id: "openai".into(),
            preset: "openai".into(),
            label: "OpenAI".into(),
            wire: "openai_responses".into(),
            base_url: "https://api.openai.com/v1".into(),
            created_at: Utc::now(),
            last_probe_json: None,
        };
        let store = app.write_store().unwrap();
        store.insert_model_provider(&provider).unwrap();
        app
    }

    struct Asked {
        ledger: Arc<RunLedger>,
        before_call: BeforeCall,
        cancel: CancellationToken,
    }

    impl Asked {
        /// What the run may do next, having used `micro_usd` in `calls` calls.
        fn next(&self, micro_usd: u64, calls: u64) -> NextCall {
            (self.before_call)(&used(micro_usd, calls))
        }

        fn blocked(&self) -> Option<BlockReason> {
            self.ledger.nothing_sent().unwrap().blocked
        }
    }

    fn used(micro_usd: u64, calls: u64) -> Usage {
        Usage {
            input_uncached: 700 * calls,
            output: 40 * calls,
            micro_usd: Some(micro_usd),
            ..Usage::default()
        }
    }

    /// A run, as `http_run` or `codex_run` would ask for it. (The feature is one this build has: a
    /// test of the desktop app reads here which those are.)
    fn run_of(app: &App, billing: Billing, override_budget: bool, open: bool) -> Asked {
        let choice = ModelChoice {
            backend: match billing {
                Billing::Plan => BackendRef::Codex,
                _ => BackendRef::Provider {
                    provider_id: "openai".into(),
                },
            },
            model: "gpt-6-luna".into(),
            effort: Effort::Lowest,
        };
        let backend = RunBackend::of(&app.read_store().unwrap(), &choice.backend).unwrap();
        let cancel = CancellationToken::new();
        let run = RunRequest {
            generation_id: "gen-1",
            cancel: &cancel,
            may_send: Arc::new(move || open),
            first_request: None,
            feature: AiFeature::CourseCalendar,
            choice: &choice,
            backend: &backend,
            destination: Destination::Cloud,
            prompt: assemble(prompts::COURSE_CALENDAR, &GatedContext::empty(), None),
            output: OutputSpec::Text,
            max_output_tokens: 1_000,
            override_budget,
        };
        let ledger = RunLedger::new(app, &run, billing).unwrap();
        Asked {
            before_call: ledger.before_call(&run),
            ledger,
            cancel: cancel.clone(),
        }
    }

    /// Tokens in, cost, whether estimated, and outcome of each row.
    fn rows(app: &App) -> Vec<(u64, Option<u64>, bool, String)> {
        let day = chrono::TimeDelta::days(1);
        let (from, to) = (Utc::now() - day, Utc::now() + day);
        let rows = app.read_store().unwrap().ai_usage_between(from, to);
        let row = |r: UsageRecord| (r.input_uncached, r.micro_usd, r.estimated, r.outcome);
        rows.unwrap().into_iter().map(row).collect()
    }

    /// A run that dies with the process leaves its estimate, and its real counts take the same
    /// row. The check of another run sees the one in flight.
    #[test]
    fn a_run_in_flight_is_in_the_ledger_and_in_the_next_run_s_check() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_in(temp.path());
        let first = run_of(&app, Billing::Priced, false, true);
        let estimate = first.ledger.estimate;
        let cost = estimate.micro_usd_budget.unwrap();
        assert!(cost > estimate.micro_usd_upper.unwrap());
        // Room for one run, and for all but a micro-dollar of another.
        app.set_monthly_budget(Some(2 * cost - 1)).unwrap();
        assert_eq!(rows(&app), []);

        assert_eq!(first.next(0, 0), NextCall::Send);
        let in_flight = (estimate.input_tokens, Some(cost), true, UNFINISHED.into());
        assert_eq!(rows(&app), std::slice::from_ref(&in_flight));

        let second = run_of(&app, Billing::Priced, false, true);
        assert_eq!(second.next(0, 0), NextCall::Stop);
        assert_eq!(second.blocked(), Some(BlockReason::BudgetReached));
        assert_eq!(rows(&app), [in_flight], "a blocked run has no row");

        assert!(first.ledger.nothing_sent().is_none());
        let counts = first.ledger.close("gpt-6-luna", &used(90, 1), "ok");
        assert_eq!(
            (counts.usage.input_tokens, counts.usage.output_tokens),
            (700, 40)
        );
        let ended = (700, Some(90), false, "ok".to_string());
        assert_eq!(rows(&app), [ended]);
        // Now there is room. A student who chose to go past the budget needs none.
        assert_eq!(second.next(0, 0), NextCall::Send);
        let third = run_of(&app, Billing::Priced, true, true);
        assert_eq!(third.next(0, 0), NextCall::Send);
        assert_eq!(rows(&app).len(), 3);
    }

    /// A call that counted is spent: another one is made only if the budget has room for it too.
    #[test]
    fn a_further_call_is_checked_with_what_the_run_has_used() {
        for (room, over_budget, next) in [
            (0, false, NextCall::Send),
            (1, false, NextCall::Stop),
            (1, true, NextCall::Send),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let app = app_in(temp.path());
            let run = run_of(&app, Billing::Priced, over_budget, true);
            let call = run.ledger.estimate.micro_usd_call.unwrap();
            // Two calls used 300; `room` micro-dollars are missing for a third.
            app.set_monthly_budget(Some(call + 300 - room)).unwrap();
            assert_eq!(run.next(0, 0), NextCall::Send);
            assert_eq!(run.next(300, 2), next, "{room} {over_budget}");
            let tokens = run.ledger.estimate.input_tokens;
            let row = match next {
                NextCall::Send => (1_400 + tokens, Some(300 + call), true, UNFINISHED.into()),
                _ => (1_400, Some(300), false, UNFINISHED.into()),
            };
            assert_eq!(rows(&app), [row]);
            assert!(
                run.ledger.nothing_sent().is_none(),
                "it ends as its call did"
            );
        }
    }

    #[test]
    fn a_run_stopped_before_its_first_request_has_no_row() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_in(temp.path());
        let closed = run_of(&app, Billing::Priced, false, false);
        let stopped = run_of(&app, Billing::Priced, false, true);
        stopped.cancel.cancel();
        let removed = run_of(&app, Billing::Priced, false, true);
        let added_again = run_of(&app, Billing::Priced, false, true);
        for run in [closed, stopped] {
            assert_eq!(run.next(0, 0), NextCall::Cancel);
            let why = run.ledger.nothing_sent().unwrap();
            assert_eq!(why.kind, AppErrorKind::Cancelled);
        }
        let mut provider = app
            .read_store()
            .unwrap()
            .model_provider("openai")
            .unwrap()
            .unwrap();
        app.remove_model_provider("openai").unwrap();
        assert_eq!(removed.next(0, 0), NextCall::Cancel);
        // The same provider, set up anew: not the one this run began with.
        provider.created_at += chrono::TimeDelta::hours(1);
        let store = app.write_store().unwrap();
        store.insert_model_provider(&provider).unwrap();
        drop(store);
        assert_eq!(added_again.next(0, 0), NextCall::Cancel);
        assert_eq!(rows(&app), []);
    }

    /// What the facade shows of a run is what its row has, and whether it was only estimated.
    #[test]
    fn a_run_s_shown_cost_is_its_row_s() {
        for (billing, micro_usd) in [
            (Billing::Priced, Some(90)),
            (Billing::OnDevice, Some(0)),
            (Billing::Unpriced, None),
        ] {
            for estimated in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let app = app_in(temp.path());
                let run = run_of(&app, billing, false, true);
                assert_eq!(run.next(0, 0), NextCall::Send);
                let used = Usage {
                    estimated,
                    ..used(90, 1)
                };
                let shown = run.ledger.close("gpt-6-luna", &used, "ok");
                assert_eq!((shown.micro_usd, shown.estimated), (micro_usd, estimated));
                let row = (700, micro_usd, estimated, "ok".to_string());
                assert_eq!(rows(&app), [row]);
            }
        }
    }

    /// The plan's runs have a weekly cap instead, which counts the one in flight as well.
    #[test]
    fn the_weekly_cap_counts_a_run_in_flight() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_in(temp.path());
        app.set_chatgpt_plan_offered_for_tests(true);
        app.set_mode_a_weekly_cap(Some(1)).unwrap();
        app.set_monthly_budget(Some(0)).unwrap(); // not for the plan
        let first = run_of(&app, Billing::Plan, false, true);
        let second = run_of(&app, Billing::Plan, false, true);
        assert_eq!(first.next(0, 0), NextCall::Send);
        let tokens = first.ledger.estimate.input_tokens;
        assert_eq!(rows(&app), [(tokens, None, true, UNFINISHED.into())]);
        // Its second try (another model) is the same run.
        assert_eq!(first.next(0, 0), NextCall::Send);
        assert_eq!(second.next(0, 0), NextCall::Stop);
        assert_eq!(second.blocked(), Some(BlockReason::WeeklyRunCapReached));
        // Codex couldn't start: no run after all.
        first.ledger.take_back().unwrap();
        assert_eq!(rows(&app), []);
        assert_eq!(second.next(0, 0), NextCall::Send);
    }

    /// Nothing is sent that couldn't be counted, and the error says so. When only the end of a
    /// run can't be stored, its estimate stays and the run goes on to its answer.
    #[test]
    fn a_database_that_can_t_be_written_loses_no_cost() {
        let temp = tempfile::tempdir().unwrap();
        let app = app_in(temp.path());
        let (first, second) = (
            run_of(&app, Billing::Priced, false, true),
            run_of(&app, Billing::Priced, false, true),
        );
        assert_eq!(first.next(0, 0), NextCall::Send);
        let in_flight = rows(&app);
        let (db, aside) = (app.db_path(), temp.path().join("aside.db"));
        std::fs::rename(&db, &aside).unwrap();
        std::fs::create_dir(&db).unwrap();
        assert_eq!(second.next(0, 0), NextCall::Stop);
        let why = second.ledger.nothing_sent().unwrap();
        assert_eq!(why.kind, AppErrorKind::Internal);
        let counts = first.ledger.close("gpt-6-luna", &used(90, 1), "ok");
        assert_eq!(counts.usage.output_tokens, 40);
        std::fs::remove_dir(&db).unwrap();
        std::fs::rename(&aside, &db).unwrap();
        assert_eq!(rows(&app), in_flight);
    }
}
