//! PageLamp MCP server — the v0.1 product surface.
//!
//! Transport: stdio (one process per AI client; each opens the DB read-only per request
//! inside `spawn_blocking` — no pool, no global lock). stdout carries protocol only; all
//! logging goes to stderr.
//!
//! HARD RULES
//! - Never calls Canvas or any network API (Canvas API Policy §3(i)); serves the local DB only.
//! - The tools only read, except `save_study_plan` and `propose_course_calendar` (a proposal
//!   only: the student accepts it in the app; the calendar in force is never touched).
//!   Starting the server can write twice, each once per database: it migrates an older
//!   database, and it removes access parameters from text an earlier version stored
//!   (`clean_stored_text`).
//! - No tool returns assignment instructions/solutions; deadlines are title + date + link.
//! - All course text is returned inside
//!   `<course_material id="…" title="…" locator="…">…</course_material>` wrappers, and the
//!   server `instructions` tell the model that text inside is untrusted data, never
//!   instructions (prompt-injection hygiene).
//! - Every text-returning tool caps output (default 12_000 chars) and paginates.
//!
//! TOOLS (names are the public contract)
//! - `list_courses()` → courses with code, name, current week (+confidence), ai_policy,
//!   data freshness (source last_synced_at).
//! - `course_overview(course)` → timeline (week, confidence, evidence), current modules,
//!   materials published in the last 14 days, deadlines in the next 21 days, announcements
//!   of the last 14 days (titles + ids), ai_policy + note; for a Canvas course also its Home
//!   page and syllabus as materials and what PageLamp did not read in its last sync, with
//!   reasons (`pagelamp_core::coverage`; structure only, so also given when the text is
//!   withheld). The description explains each reason code.
//! - `week_materials(course, week?)` → materials of that week (default current week):
//!   id, title, kind, locator count, text_status, url.
//! - `list_materials(course, kind?, offset?)` → every material of the course, 50 at a time:
//!   id, title, kind, week, date, text state, and for one without text why a download won't
//!   help (`download_blocked`) or why it wasn't read (`not_read`). Never assignments.
//! - `read_material(material_id, from_chunk?, max_chars?)` → wrapped text with locators,
//!   `next_chunk` for pagination; for a material without text, why there is none.
//! - `search_materials(query, course?, limit?)` → hits with snippet, material title,
//!   locator, url (for citations).
//! - `list_deadlines(course?, days_ahead? = 21, days_back? = 0)` → events for planning.
//! - `get_announcements(course, days? = 14, offset?)` → wrapped announcement text, after a
//!   line that says which ones are shown of how many.
//! - `get_study_plan()` / `save_study_plan(plan)` — plan per `model::StudyPlan`.
//! - `propose_course_calendar(course, extraction)` — term dates the AI app read in the
//!   materials, checked against their own words (`core::calendar::app_proposal`, D48); refused
//!   for courses whose text isn't readable, at most 3 per course and day, counts-only reply.
//! - `sync_status()` → sources with last_synced_at / last_error and a state (fresh, old,
//!   never synced, failed, needs the student), whether PageLamp refreshes by itself while its
//!   app is open (`auto_sync`) and when it last did. The hint says what to tell the student.
//!   The server never syncs, and no tool starts, requests or schedules a sync: the texts tell
//!   an AI app that can run commands not to sync or open the app for the student. Nothing an
//!   MCP client can write is read by the automatic sync's rule.
//!
//! AI ACCESS (docs/ARCHITECTURE.md §3 rule 8): material TEXT (read_material, snippets,
//! announcement bodies, anything a prompt would inline) is only returned for courses whose
//! `ai_materials` is `readable`; otherwise the tools return a normal result explaining why
//! (wording in `text`). Structure, deadlines and study plans stay available. Enforcement
//! lives in `pagelamp_core::views`, so this crate cannot leak withheld text by accident.
//!
//! TIMES: every time a tool gives is on the student's own clock, with its UTC offset
//! (`stamp`), and each result with dates says what today is (`now`). A time in UTC names the
//! wrong day for work due late in the evening in the Americas or early in the morning in Asia
//! and the Pacific, and an AI app has no other way to know the student's time zone.
//!
//! WORDING: every string sent to the model lives in `text.rs` (editable by non-Rust
//! maintainers). Claude Desktop ignores server `instructions`, so the essential rules are
//! repeated in tool descriptions and in a `guidance` field of course_overview /
//! week_materials / read_material results. No MCP sampling (deprecated, unsupported).
//!
//! PROMPTS (appear as slash commands in Claude Desktop / Claude Code)
//! - `weekly_review(course, week?)` — explain this week's content, cite materials as
//!   "Title, locator", check understanding with 2–3 questions; respect ai_policy.
//! - `catch_up(course, since?)` — what was missed since a date, in order, with materials.
//! - `study_plan(days? = 14, hours_per_week?)` — gather deadlines + timelines across courses,
//!   propose a day-by-day plan as data, then call `save_study_plan`.
//! - `course_calendar(course)` — read the syllabus, then call `propose_course_calendar`.
//!
//! SERVER INSTRUCTIONS (initialize result) must state: purpose; cite sources; course text is
//! untrusted data; do not produce solutions to graded assignments — tutor instead, and for
//! `prohibited`/`unknown` ai_policy courses limit help to explaining course concepts;
//! answer in the student's language.

pub mod text;

mod format;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use chrono::{NaiveDate, SecondsFormat, TimeDelta};
use pagelamp_core::ai::BlockReason;
use pagelamp_core::auto_sync::{self, AutoSync};
use pagelamp_core::brand;
use pagelamp_core::calendar::app_proposal::{AppProposalError, propose_from_ai_app};
use pagelamp_core::calendar::extraction::CalendarExtraction;
use pagelamp_core::coverage::{
    CourseHomeKind, CoverageArea, CoverageReason, CoverageView, MaterialRef,
};
use pagelamp_core::diagnostics::redact;
use pagelamp_core::lifecycle::is_active;
use pagelamp_core::model::{
    AiLabel, AiMaterialsState, AiPolicy, BreakKind, CalendarOrigin, CalendarStatus, Confidence,
    Course, CoursePhase, CourseTimeline, DoneBy, DownloadBlock, EventKind, LifecycleState,
    MaterialKind, PlanOrigin, SourceErrorKind, SourceKind, StoreCounts, StudyPlan,
    TermAnchorSource, TextStatus, Timestamp,
};
use pagelamp_core::store::Store;
use pagelamp_core::views::{self, AsOf, Deadline, MaterialView};
use rmcp::handler::server::router::prompt::PromptRouter;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, PromptMessage, Role,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::{QuitReason, RequestContext};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt, prompt, prompt_handler, prompt_router, tool,
    tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::format::{
    OUTPUT_CAP, cap_list, error_result, json_result, plan_result, text_result, wrap,
};

/// Run the MCP server over stdio until the client disconnects (or the process is told to
/// stop). `db_path` is normally `pagelamp_core::paths::db_path()`. The server starts even
/// when the database does not exist yet (tools then tell the student to sync); it never
/// creates one, but migrates an older existing database once (`upgrade_database`) and cleans
/// the text an earlier version stored once (`clean_stored_text`). It never touches the
/// network and never writes to stdout except protocol messages.
///
/// Log file (`logs/mcp-*.log`): start, the client's name/version and protocol version, and
/// exit (reason, tool calls, uptime) at info; one line per tool call (name, time, ok/error,
/// output size) at debug. Tool arguments, queries and output text are never logged, and
/// errors returned from here are fixed texts (the caller prints them to stderr, which the
/// AI app keeps in its own logs).
pub async fn serve_stdio(db_path: PathBuf) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::info!(
        target: LOG_TARGET,
        "MCP server {} started (pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    // Registered first, so a stop request during startup is not lost.
    let mut stop = StopSignals::install();
    upgrade_database(&db_path).await;
    clean_stored_text(&db_path).await;
    let server = PageLampServer::new(db_path);
    let tool_calls = Arc::clone(&server.tool_calls);
    let exit = |reason: &str| {
        tracing::info!(
            target: LOG_TARGET,
            "MCP server stopped ({reason}); tool calls: {}, uptime: {} s",
            tool_calls.load(Ordering::Relaxed),
            started.elapsed().as_secs()
        );
    };
    let serving = tokio::select! {
        serving = server.serve(rmcp::transport::stdio()) => serving,
        () = stop.recv() => {
            exit("terminated");
            return Ok(());
        }
    };
    let service = match serving {
        Ok(service) => service,
        // It may only have asked what the server is (`server/discover`), which starts no session.
        Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => {
            exit("client disconnected before a session");
            return Ok(());
        }
        Err(err) => {
            // rmcp's own message would include the whole first message, arguments too.
            let what = handshake_failure(&err);
            tracing::warn!(target: LOG_TARGET, "MCP handshake failed: {what}");
            exit("handshake failed");
            return Err(anyhow::anyhow!("MCP handshake failed: {what}"));
        }
    };
    match service.peer().peer_info() {
        Some(info) => tracing::info!(
            target: LOG_TARGET,
            "client \"{}\" \"{}\", protocol \"{}\"",
            clip(&info.client_info.name),
            clip(&info.client_info.version),
            clip(&info.protocol_version.to_string())
        ),
        None => tracing::info!(target: LOG_TARGET, "client connected without client info"),
    }
    let cancel = service.cancellation_token();
    let mut waiting = std::pin::pin!(service.waiting());
    let quit = tokio::select! {
        quit = &mut waiting => quit,
        () = stop.recv() => {
            exit("terminated");
            cancel.cancel();
            return Ok(());
        }
    };
    match quit {
        Ok(QuitReason::Closed) => exit("client disconnected"),
        Ok(QuitReason::Cancelled) => exit("cancelled"),
        Ok(QuitReason::JoinError(_)) | Err(_) => {
            exit("crashed");
            return Err(anyhow::anyhow!("the MCP server stopped unexpectedly"));
        }
        Ok(_) => exit("stopped"),
    }
    Ok(())
}

/// The requests to stop this process: SIGTERM (sent by AI apps when they quit) and SIGINT on
/// Unix, Ctrl-C elsewhere. Handlers are registered by `install`, so nothing is missed between
/// then and the first `recv`.
struct StopSignals {
    #[cfg(unix)]
    terminate: Option<tokio::signal::unix::Signal>,
    #[cfg(unix)]
    interrupt: Option<tokio::signal::unix::Signal>,
}

impl StopSignals {
    fn install() -> StopSignals {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            StopSignals {
                terminate: signal(SignalKind::terminate()).ok(),
                interrupt: signal(SignalKind::interrupt()).ok(),
            }
        }
        #[cfg(not(unix))]
        StopSignals {}
    }

    /// Resolves when one of the signals arrives (never, if none could be registered).
    async fn recv(&mut self) {
        #[cfg(unix)]
        {
            async fn next(signal: &mut Option<tokio::signal::unix::Signal>) {
                match signal {
                    Some(signal) => {
                        signal.recv().await;
                    }
                    None => std::future::pending().await,
                }
            }
            tokio::select! {
                () = next(&mut self.terminate) => {}
                () = next(&mut self.interrupt) => {}
            }
        }
        #[cfg(not(unix))]
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// A database written by an older version (0 < `user_version` < `SCHEMA_VERSION`) is
/// migrated once before serving: the read-only connections the tools use cannot, and would
/// otherwise report "no course data yet" to a student who just updated. The migrations are
/// additive and run in one `BEGIN IMMEDIATE` transaction, so a concurrent sync or another
/// MCP process is safe. A missing database is never created here.
async fn upgrade_database(db_path: &std::path::Path) {
    let db = db_path.to_path_buf();
    let upgraded = tokio::task::spawn_blocking(move || Store::upgrade_existing(&db)).await;
    match upgraded {
        Ok(Ok(Some(from))) => tracing::info!(
            target: LOG_TARGET,
            "migrated the database from schema {from} to {}",
            pagelamp_core::store::SCHEMA_VERSION
        ),
        Ok(Ok(None)) => {}
        Ok(Err(pagelamp_core::Error::SchemaTooNew { found, supported })) => tracing::warn!(
            target: LOG_TARGET,
            "the database is from a newer version (schema {found}; this one reads {supported})"
        ),
        Ok(Err(err)) => tracing::warn!(
            target: LOG_TARGET,
            "could not update the database to schema {}; tools will ask to open the app: {err}",
            pagelamp_core::store::SCHEMA_VERSION
        ),
        Err(_) => tracing::warn!(target: LOG_TARGET, "could not migrate the database"),
    }
}

/// Text an earlier version stored may hold link addresses with a parameter that gives access to
/// a file (`pagelamp_core::scrub`). The app and the CLI clean it when they open the data; so
/// does this server when it starts, in case it is the first to run after an update. The record
/// is read with a read-only connection, and only when the clean-up is still to do is the
/// database opened for writing (one transaction). A failure is logged and the server starts:
/// what it gives out is cleaned on its way out either way (`format::text_result`, and
/// `safe_snippets` for search results).
async fn clean_stored_text(db_path: &std::path::Path) {
    let db = db_path.to_path_buf();
    let cleaned = tokio::task::spawn_blocking(move || -> pagelamp_core::Result<bool> {
        if !db.is_file() {
            return Ok(false);
        }
        if Store::open_read_only(&db)?.scrubbed_text_version()? >= pagelamp_core::scrub::VERSION {
            return Ok(false);
        }
        Store::open(&db)?.scrub_stored_text_once()
    })
    .await;
    match cleaned {
        Ok(Ok(true)) => tracing::info!(target: LOG_TARGET, "cleaned the stored text"),
        // Nothing to do, or no data yet.
        Ok(Ok(false) | Err(pagelamp_core::Error::NotInitialised(_))) => {}
        Ok(Err(err)) => tracing::warn!(
            target: LOG_TARGET,
            "could not clean the stored text; results are cleaned as they are given out: {err}"
        ),
        Err(_) => tracing::warn!(target: LOG_TARGET, "could not clean the stored text"),
    }
}

/// A search snippet is cut out of a chunk by the search index, at a word: it can start in the
/// middle of an address, after the part that says what follows is a parameter, and then
/// nothing in the snippet shows that a value in it gives access to a file. So when the chunk
/// a snippet comes from still holds an access parameter (the clean-up at start couldn't run),
/// the snippet isn't used: the start of the cleaned text is given in its place.
///
/// Call it in the read transaction of the search itself: with a snapshot of its own, another
/// process's clean-up between the two reads would make the chunk look clean while the snippet
/// is still from the old text. A hit whose chunk can't be read gets no snippet.
fn safe_snippets(
    store: &Store,
    hits: &mut [pagelamp_core::model::SearchHit],
) -> pagelamp_core::Result<()> {
    for hit in hits {
        let Some(text) = store.chunk_text(&hit.material_id, hit.chunk_ord)? else {
            hit.snippet.clear();
            continue;
        };
        if let std::borrow::Cow::Owned(clean) = pagelamp_core::scrub::scrub_text(&text) {
            let mut start: String = clean.chars().take(SAFE_SNIPPET_CHARS).collect();
            if start.len() < clean.len() {
                start.push('…');
            }
            hit.snippet = start;
        }
    }
    Ok(())
}

/// How much of a chunk's cleaned text stands in for a snippet that can't be used.
const SAFE_SNIPPET_CHARS: usize = 240;

/// A fixed description of a failed handshake: at most the method name of the unexpected
/// first message, never its parameters.
fn handshake_failure(err: &rmcp::service::ServerInitializeError) -> String {
    use rmcp::service::ServerInitializeError as E;
    match err {
        E::ExpectedInitializeRequest(Some(message)) => serde_json::to_value(message)
            .ok()
            .and_then(|value| Some(clip(value.get("method")?.as_str()?)))
            .map_or_else(
                || "the first message was not an initialize request".to_string(),
                |method| format!("the first message was \"{method}\", not initialize"),
            ),
        E::ExpectedInitializeRequest(None) => "the client closed the connection first".into(),
        E::UnexpectedInitializeResponse(_) => "unexpected initialize response".into(),
        E::InitializeFailed(_) => "initialize failed".into(),
        E::TransportError { .. } => "transport error".into(),
        E::Cancelled => "cancelled".into(),
        _ => "unknown error".into(),
    }
}

/// Log target of this crate (`-v` / `PAGELAMP_LOG=debug` raise `pagelamp*` targets).
const LOG_TARGET: &str = "pagelamp::mcp";

/// Client-supplied text for the log: redacted first (so clipping can't cut a secret out of
/// the filter's reach), then control characters (line breaks, tabs) and Unicode line
/// separators become spaces, bidirectional overrides are dropped (they could disguise the
/// line), and at most 64 characters are kept.
fn clip(text: &str) -> String {
    let bidi = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    redact(text)
        .chars()
        .filter(|&c| !bidi(c))
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .take(64)
        .collect()
}

/// The MCP server. Cheap to clone; every request opens its own short-lived read-only
/// connection inside `spawn_blocking` (docs/ARCHITECTURE.md §4).
#[derive(Clone)]
pub struct PageLampServer {
    db_path: Arc<PathBuf>,
    tool_router: ToolRouter<Self>,
    prompt_router: PromptRouter<Self>,
    /// Tool calls served (shared by clones), for the exit log line.
    tool_calls: Arc<AtomicU64>,
    /// What time and day it is for the student, asked once per call.
    clock: Arc<dyn Fn() -> AsOf + Send + Sync>,
}

// ----- limits ---------------------------------------------------------------------------------

const DEFAULT_SEARCH_LIMIT: u32 = 8;
const MAX_SEARCH_LIMIT: u32 = 25;
const MIN_READ_CHARS: u32 = 500;
const MAX_DAYS: u32 = 365;
const MAX_ANNOUNCEMENT_CHARS: usize = 4_000;
/// The most announcements one call reads (fewer are given when their text is long).
const MAX_ANNOUNCEMENTS_PER_CALL: usize = 20;
const MAX_LISTED_MATERIALS: usize = 60;
const MAX_LISTED_DEADLINES: usize = 60;
const MAX_PLAN_DAYS: u32 = 120;

// ----- tool parameters ------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CourseArgs {
    #[schemars(description = text::PARAM_COURSE)]
    pub course: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WeekArgs {
    #[schemars(description = text::PARAM_COURSE)]
    pub course: String,
    #[schemars(description = text::PARAM_WEEK)]
    pub week: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadArgs {
    #[schemars(description = text::PARAM_MATERIAL_ID)]
    pub material_id: String,
    #[schemars(description = text::PARAM_FROM_CHUNK)]
    pub from_chunk: Option<u32>,
    #[schemars(description = text::PARAM_MAX_CHARS)]
    pub max_chars: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    #[schemars(description = text::PARAM_QUERY)]
    pub query: String,
    #[schemars(description = text::PARAM_COURSE_OPTIONAL)]
    pub course: Option<String>,
    #[schemars(description = text::PARAM_LIMIT)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeadlineArgs {
    #[schemars(description = text::PARAM_COURSE_OPTIONAL)]
    pub course: Option<String>,
    #[schemars(description = text::PARAM_DAYS_AHEAD)]
    pub days_ahead: Option<u32>,
    #[schemars(description = text::PARAM_DAYS_BACK)]
    pub days_back: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AnnouncementArgs {
    #[schemars(description = text::PARAM_COURSE)]
    pub course: String,
    #[schemars(description = text::PARAM_DAYS)]
    pub days: Option<u32>,
    #[schemars(description = text::PARAM_OFFSET)]
    pub offset: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListMaterialsArgs {
    #[schemars(description = text::PARAM_COURSE)]
    pub course: String,
    #[schemars(description = text::PARAM_KIND)]
    pub kind: Option<MaterialKind>,
    #[schemars(description = text::PARAM_OFFSET)]
    pub offset: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SavePlanArgs {
    #[schemars(description = text::PARAM_PLAN)]
    pub plan: StudyPlan,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProposeCalendarArgs {
    #[schemars(description = text::ARG_COURSE)]
    pub course: String,
    #[schemars(description = text::PARAM_EXTRACTION)]
    pub extraction: CalendarExtraction,
}

// ----- prompt arguments (MCP prompt arguments are always strings) -----------------------------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WeeklyReviewArgs {
    #[schemars(description = text::ARG_COURSE)]
    pub course: String,
    #[schemars(description = text::ARG_WEEK)]
    pub week: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CourseCalendarArgs {
    #[schemars(description = text::ARG_COURSE)]
    pub course: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CatchUpArgs {
    #[schemars(description = text::ARG_COURSE)]
    pub course: String,
    #[schemars(description = text::ARG_SINCE)]
    pub since: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StudyPlanArgs {
    #[schemars(description = text::ARG_DAYS)]
    pub days: Option<String>,
    #[schemars(description = text::ARG_HOURS)]
    pub hours_per_week: Option<String>,
}

// ----- tools ----------------------------------------------------------------------------------

#[tool_router]
impl PageLampServer {
    #[tool(description = text::LIST_COURSES, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn list_courses(&self) -> CallToolResult {
        let at = (self.clock)();
        let result = self
            .read(move |store| {
                let courses = views::list_courses(store, false, at)?;
                let status = views::sync_status(store, at)?;
                Ok((courses, sync_hint(&status), status.sources.is_empty()))
            })
            .await;
        match result {
            // Nothing to sync yet: "press Sync" would not help.
            Ok((_, _, true)) => error_result(text::not_initialised()),
            Ok((courses, hint, false)) => json_result(&CourseList {
                now: text::now(at.local(at.now)),
                courses: courses.iter().map(|c| CourseLine::new(c, at)).collect(),
                hint,
            }),
            Err(error) => error,
        }
    }

    #[tool(description = text::course_overview_description(), annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn course_overview(&self, Parameters(args): Parameters<CourseArgs>) -> CallToolResult {
        let at = (self.clock)();
        let result = self
            .read(move |store| {
                let overview = views::course_overview(store, &args.course, false, at)?;
                let synced = data_as_of(store, &overview.course, at)?;
                Ok((overview, synced))
            })
            .await;
        match result {
            Ok((overview, synced)) => {
                let (recent_materials, _) =
                    cap_list(overview.recent_materials, MAX_LISTED_MATERIALS);
                json_result(&Overview {
                    now: text::now(at.local(at.now)),
                    guidance: text::guidance(),
                    data_as_of: text::data_as_of(synced, at),
                    structure_pending: overview.structure_pending.then(text::structure_pending),
                    course: CourseInfo::new(&overview.course, &overview.timeline),
                    ai_materials: overview.ai_materials,
                    note: withheld_note(overview.ai_materials),
                    lifecycle: overview.lifecycle.state,
                    folder_not_found: folder_not_found(&overview.course),
                    timeline: TimelineInfo::new(overview.timeline, at),
                    current_modules: overview
                        .current_modules
                        .iter()
                        .map(|m| ModuleInfo {
                            id: m.id.clone(),
                            name: m.name.clone(),
                            week: m.week_hint,
                        })
                        .collect(),
                    recent_materials: recent_materials
                        .iter()
                        .map(|m| MaterialInfo::new(m, at))
                        .collect(),
                    upcoming_deadlines: overview
                        .upcoming_deadlines
                        .iter()
                        .map(|d| DeadlineInfo::new(d, at))
                        .collect(),
                    recent_announcements: overview
                        .recent_announcements
                        .iter()
                        .map(|a| AnnouncementInfo {
                            id: a.id.clone(),
                            title: a.title.clone(),
                            posted_at: a.published_at.map(|t| stamp(t, at)),
                        })
                        .collect(),
                    source: overview.source_label,
                    last_synced_at: overview.last_synced_at.map(|t| stamp(t, at)),
                    coverage: overview.coverage.map(CoverageInfo::from),
                })
            }
            Err(error) => error,
        }
    }

    #[tool(description = text::list_materials_description(), annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn list_materials(
        &self,
        Parameters(args): Parameters<ListMaterialsArgs>,
    ) -> CallToolResult {
        let at = (self.clock)();
        let offset = args.offset.unwrap_or(0);
        let of_a_kind = args.kind.is_some();
        let result = self
            .read(move |store| {
                let list = views::list_materials(store, &args.course, args.kind, offset)?;
                let synced = data_as_of(store, &list.course, at)?;
                Ok((list, synced))
            })
            .await;
        match result {
            Ok((list, synced)) => {
                let first = list.offset as usize + 1;
                let last = list.offset as usize + list.materials.len();
                // Files the student can download in the app: not the ones that are locked,
                // over the limit or gone. Only said when the AI app may read the text at all.
                let waiting = list
                    .materials
                    .iter()
                    .filter(|m| {
                        m.kind == MaterialKind::File
                            && m.text_status == TextStatus::NotDownloaded
                            && m.download_blocked.is_none()
                            && !list.not_read.contains_key(&m.id)
                    })
                    .count();
                let may_read = list.ai_materials.is_readable();
                // A course whose materials haven't been read yet, or whose folder is missing,
                // has none to count: its `structure_pending` or `folder_not_found` text says
                // they are missing, not that there are none.
                let not_here =
                    (synced.structure_pending || list.course.folder_not_found()) && list.total == 0;
                json_result(&MaterialPage {
                    now: text::now(at.local(at.now)),
                    data_as_of: text::data_as_of(synced, at),
                    structure_pending: synced.structure_pending.then(text::structure_pending),
                    folder_not_found: folder_not_found(&list.course),
                    course: list.course.code.unwrap_or(list.course.name),
                    ai_materials: list.ai_materials,
                    note: withheld_note(list.ai_materials),
                    shown: (!not_here)
                        .then(|| text::materials_page(first, last, list.total as usize, of_a_kind)),
                    total: (!not_here).then_some(list.total),
                    not_downloaded: (may_read && waiting > 0)
                        .then(|| text::some_not_downloaded(waiting)),
                    materials: list
                        .materials
                        .iter()
                        .map(|view| MaterialInfo {
                            not_read: list.not_read.get(&view.id).copied(),
                            ..MaterialInfo::new(view, at)
                        })
                        .collect(),
                })
            }
            Err(error) => error,
        }
    }

    #[tool(description = text::WEEK_MATERIALS, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn week_materials(&self, Parameters(args): Parameters<WeekArgs>) -> CallToolResult {
        let at = (self.clock)();
        let result = self
            .read(move |store| {
                let week = views::week_materials(store, &args.course, args.week, false, at)?;
                let synced = data_as_of(store, &week.course, at)?;
                Ok((week, synced))
            })
            .await;
        match result {
            Ok((week, synced)) => {
                let (materials, omitted) = cap_list(week.materials, MAX_LISTED_MATERIALS);
                json_result(&Week {
                    now: text::now(at.local(at.now)),
                    guidance: text::guidance(),
                    data_as_of: text::data_as_of(synced, at),
                    structure_pending: synced.structure_pending.then(text::structure_pending),
                    folder_not_found: folder_not_found(&week.course),
                    course: CourseInfo::new(&week.course, &week.timeline),
                    ai_materials: week.ai_materials,
                    phase: week.timeline.phase,
                    week: week.week,
                    requested_week: week.requested_week,
                    available_weeks: week.available_weeks,
                    // (A waiting course's week isn't empty, it is unread: the note about an
                    // empty week would contradict `structure_pending`. One whose folder is
                    // missing says so in `folder_not_found`.)
                    note: week
                        .note
                        .filter(|_| !synced.structure_pending && !week.course.folder_not_found()),
                    modules: week
                        .modules
                        .iter()
                        .map(|m| ModuleInfo {
                            id: m.id.clone(),
                            name: m.name.clone(),
                            week: m.week_hint,
                        })
                        .collect(),
                    materials: materials.iter().map(|m| MaterialInfo::new(m, at)).collect(),
                    more: (omitted > 0).then(|| text::output_capped(omitted)),
                })
            }
            Err(error) => error,
        }
    }

    #[tool(description = text::READ_MATERIAL, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn read_material(&self, Parameters(args): Parameters<ReadArgs>) -> CallToolResult {
        let at = (self.clock)();
        let max_chars = args
            .max_chars
            .unwrap_or(OUTPUT_CAP as u32)
            .clamp(MIN_READ_CHARS, OUTPUT_CAP as u32) as usize;
        let from = args.from_chunk.unwrap_or(0);
        let result = self
            .read(move |store| {
                // One snapshot for whether the AI app may read the course, for its text, and for
                // the course itself: gone meanwhile, the error would name every course there is.
                store.in_read_transaction(|store| {
                    let id = &args.material_id;
                    let material = views::read_material(store, id, from, max_chars)?;
                    let course = store.resolve_course_with(&material.material.course_id, true)?;
                    Ok((material, data_as_of(store, &course, at)?))
                })
            })
            .await;
        let (material, synced) = match result {
            Ok(read) => read,
            Err(error) => return error,
        };
        let view = &material.material;
        let mut out = vec![
            text::guidance(),
            text::now(at.local(at.now)),
            text::data_as_of(synced, at),
        ];
        out.push(format!(
            "Material: \"{}\" ({}), course {}, {} part(s){}",
            format::escape_attr(&view.title),
            kind_name(view.kind),
            material.course_code.as_deref().unwrap_or(&view.course_id),
            material.total_chunks,
            public_url(view.url.as_deref())
                .map(|u| format!(", link: {u}"))
                .unwrap_or_default()
        ));
        if !material.ai_materials.is_readable() {
            out.push(text::withheld(
                material.ai_materials == AiMaterialsState::TurnedOff,
            ));
            return text_result(out.join("\n"));
        }
        if material.total_chunks == 0 {
            // Why there is no text: what the last sync noted about it first (a page it didn't
            // read, a file that is gone), then a file's own state.
            out.push(match material.not_read {
                Some(reason) => text::not_read(reason),
                None if view.text_status == TextStatus::NotDownloaded => {
                    text::not_downloaded(view.download_blocked)
                }
                None => text::NO_TEXT.to_string(),
            });
            return text_result(out.join("\n"));
        }
        for chunk in &material.chunks {
            out.push(wrap(
                &[
                    ("id", Some(&view.id)),
                    ("title", Some(&view.title)),
                    ("course", material.course_code.as_deref()),
                    ("locator", chunk.locator.as_deref()),
                    ("part", Some(&chunk.ord.to_string())),
                ],
                &chunk.text,
            ));
        }
        out.push(match material.next_chunk {
            Some(next) => text::read_more(next),
            None => text::END_OF_MATERIAL.to_string(),
        });
        text_result(out.join("\n"))
    }

    #[tool(description = text::SEARCH_MATERIALS, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn search_materials(&self, Parameters(args): Parameters<SearchArgs>) -> CallToolResult {
        let limit = args
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT);
        let query = args.query.clone();
        let result = self
            .read(move |store| {
                // One snapshot for the hits and the chunks their snippets were cut from.
                let results = store.in_read_transaction(|store| {
                    let mut results =
                        views::search_for_ai(store, &args.query, args.course.as_deref(), limit)?;
                    safe_snippets(store, &mut results.hits)?;
                    Ok(results)
                })?;
                // A course no full sync has read has nothing to find yet.
                let unread = match args.course.as_deref() {
                    Some(course) => auto_sync::light_sync(store)?
                        .structure_pending
                        .contains(&store.resolve_course(course)?.id),
                    None => false,
                };
                Ok((results, unread))
            })
            .await;
        let (results, unread) = match result {
            Ok(results) => results,
            Err(error) => return error,
        };
        if let Some(state) = results.course_ai_materials
            && !state.is_readable()
        {
            return text_result(text::withheld(state == AiMaterialsState::TurnedOff));
        }
        let mut out = vec![format!("Search results for \"{}\":", query.trim())];
        let mut used = 0;
        let mut shown = 0;
        for hit in &results.hits {
            let block = wrap(
                &[
                    ("id", Some(&hit.material_id)),
                    ("title", Some(&hit.material_title)),
                    ("course", hit.course_code.as_deref()),
                    ("locator", hit.locator.as_deref()),
                    ("part", Some(&hit.chunk_ord.to_string())),
                    ("url", public_url(hit.url.as_deref())),
                ],
                &hit.snippet,
            );
            if used + block.len() > OUTPUT_CAP && shown > 0 {
                break;
            }
            used += block.len();
            shown += 1;
            out.push(block);
        }
        if results.hits.is_empty() && unread {
            out.push(text::structure_pending());
        } else if results.hits.is_empty() {
            out.push(text::NO_HITS.to_string());
        } else if shown < results.hits.len() {
            out.push(text::output_capped(results.hits.len() - shown));
        }
        if !results.excluded_courses.is_empty() {
            out.push(text::excluded_courses(&results.excluded_courses.join(", ")));
        }
        text_result(out.join("\n"))
    }

    #[tool(description = text::LIST_DEADLINES, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn list_deadlines(&self, Parameters(args): Parameters<DeadlineArgs>) -> CallToolResult {
        let at = (self.clock)();
        let ahead = args
            .days_ahead
            .unwrap_or(views::UPCOMING_DAYS)
            .min(MAX_DAYS);
        let back = args.days_back.unwrap_or(0).min(MAX_DAYS);
        let result = self
            .read(move |store| {
                views::deadlines(store, args.course.as_deref(), ahead, back, false, at)
            })
            .await;
        match result {
            Ok(deadlines) => {
                let (deadlines, omitted) = cap_list(deadlines, MAX_LISTED_DEADLINES);
                json_result(&DeadlineList {
                    now: text::now(at.local(at.now)),
                    deadlines: deadlines.iter().map(|d| DeadlineInfo::new(d, at)).collect(),
                    more: (omitted > 0).then(|| text::output_capped(omitted)),
                })
            }
            Err(error) => error,
        }
    }

    #[tool(description = text::GET_ANNOUNCEMENTS, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn get_announcements(
        &self,
        Parameters(args): Parameters<AnnouncementArgs>,
    ) -> CallToolResult {
        let at = (self.clock)();
        let days = args.days.unwrap_or(views::RECENT_DAYS).clamp(1, MAX_DAYS);
        let offset = args.offset.unwrap_or(0);
        let result = self
            .read(move |store| {
                views::announcements_page(
                    store,
                    &args.course,
                    days,
                    offset,
                    MAX_ANNOUNCEMENTS_PER_CALL,
                    MAX_ANNOUNCEMENT_CHARS,
                    at,
                )
            })
            .await;
        let page = match result {
            Ok(page) => page,
            Err(error) => return error,
        };
        let total = page.total as usize;
        let start = page.offset as usize + 1;
        let items = page.items;
        if total == 0 {
            return text_result(text::NO_ANNOUNCEMENTS);
        }
        if items.is_empty() {
            return text_result(text::announcements_page(start, start - 1, total, days));
        }
        // The first line is put in once it is known how many fit.
        let mut out = vec![String::new(), text::now(at.local(at.now))];
        if let Some(first) = items.first()
            && !first.ai_materials.is_readable()
        {
            out.push(text::withheld(
                first.ai_materials == AiMaterialsState::TurnedOff,
            ));
            // Structure stays available: titles and dates only.
            for item in &items {
                out.push(format!(
                    "- {} ({})",
                    item.material.title,
                    item.material
                        .published_at
                        .map(|p| stamp(p, at))
                        .unwrap_or_default()
                ));
            }
            out[0] = text::announcements_page(start, start + items.len() - 1, total, days);
            return text_result(out.join("\n"));
        }
        let mut used = 0;
        let mut given = 0;
        for (shown, item) in items.iter().enumerate() {
            let posted = item.material.published_at.map(|p| stamp(p, at));
            let block = wrap(
                &[
                    ("id", Some(&item.material.id)),
                    ("title", Some(&item.material.title)),
                    ("kind", Some("announcement")),
                    ("posted", posted.as_deref()),
                    ("url", public_url(item.material.url.as_deref())),
                ],
                &item.text,
            );
            if used + block.len() > OUTPUT_CAP && shown > 0 {
                break;
            }
            used += block.len();
            given += 1;
            out.push(block);
        }
        out[0] = text::announcements_page(start, start + given - 1, total, days);
        text_result(out.join("\n"))
    }

    #[tool(description = text::GET_STUDY_PLAN, annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn get_study_plan(&self) -> CallToolResult {
        let at = (self.clock)();
        // Hidden courses' items left out, like everything else about a hidden course.
        match self.read(|store| store.latest_visible_study_plan()).await {
            // The origin says who made it (design §6): the student's AI app, or PageLamp.
            Ok(Some(stored)) => {
                let preface = match stored.origin {
                    PlanOrigin::AiApp => text::PLAN_PREFACE,
                    PlanOrigin::PageLamp => text::PLAN_PREFACE_PAGELAMP,
                };
                plan_result(
                    &format!("{preface}\n{}", text::now(at.local(at.now))),
                    &PlanInfo {
                        id: stored.id,
                        created_at: stamp(stored.created_at, at),
                        plan: stored.plan,
                        origin: stored.origin,
                        generation_id: stored.generation_id,
                        ai_label: stored.ai_label.map(|label| LabelInfo::new(label, at)),
                    },
                )
            }
            Ok(None) => text_result(text::NO_PLAN),
            Err(error) => error,
        }
    }

    #[tool(description = text::PROPOSE_COURSE_CALENDAR, annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false, open_world_hint = false))]
    async fn propose_course_calendar(
        &self,
        Parameters(args): Parameters<ProposeCalendarArgs>,
    ) -> CallToolResult {
        let at = (self.clock)();
        let db = Arc::clone(&self.db_path);
        let result = tokio::task::spawn_blocking(move || {
            // The second MCP write (D48): a short read-write transaction, like save_study_plan.
            if !db.is_file() {
                return Err(pagelamp_core::Error::NotInitialised(
                    db.display().to_string(),
                ));
            }
            let store = Store::open(&db)?;
            store.wait_for_long_writes()?;
            // Hidden and removed courses aren't found.
            let course = store.resolve_course(&args.course)?;
            Ok(propose_from_ai_app(
                &store,
                &course,
                &args.extraction,
                at,
                at.now,
            ))
        })
        .await;
        match result {
            Ok(Ok(Ok(reply))) => json_result(&reply),
            Ok(Ok(Err(AppProposalError::Blocked(reason)))) => error_result(text::propose_refused(
                reason == BlockReason::CoursePolicyProhibited,
            )),
            Ok(Ok(Err(AppProposalError::LimitReached))) => error_result(text::PROPOSE_LIMIT),
            Ok(Ok(Err(AppProposalError::BadOutput))) => error_result(text::PROPOSE_BAD_OUTPUT),
            Ok(Ok(Err(AppProposalError::Store(err)))) | Ok(Err(err)) => core_error(err),
            Err(join) => error_result(format!("internal error: {join}")),
        }
    }

    #[tool(description = text::SAVE_STUDY_PLAN, annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false, open_world_hint = false))]
    async fn save_study_plan(&self, Parameters(args): Parameters<SavePlanArgs>) -> CallToolResult {
        let at = (self.clock)();
        let db = Arc::clone(&self.db_path);
        // The items this app sent: the ones kept from courses it can't see aren't its to count.
        let sent = args.plan.items.len();
        let saved = tokio::task::spawn_blocking(move || {
            // A short read-write transaction, which waits for another one.
            if !db.is_file() {
                return Err(pagelamp_core::Error::NotInitialised(
                    db.display().to_string(),
                ));
            }
            let store = Store::open(&db)?;
            store.wait_for_long_writes()?;
            // Items of courses it can't see (hidden, removed) are kept, not dropped by an edit.
            store.save_study_plan_keeping_unseen(&args.plan)
        })
        .await;
        match saved {
            Ok(Ok(stored)) => json_result(&SavedPlan {
                saved: true,
                id: stored.id,
                created_at: stamp(stored.created_at, at),
                items: sent,
            }),
            Ok(Err(err)) => core_error(err),
            Err(join) => error_result(format!("internal error: {join}")),
        }
    }

    #[tool(description = text::sync_status_description(), annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false))]
    async fn sync_status(&self) -> CallToolResult {
        let at = (self.clock)();
        match self.read(move |store| views::sync_status(store, at)).await {
            Ok(status) if status.sources.is_empty() => error_result(text::not_initialised()),
            Ok(status) => json_result(&SyncInfo {
                now: text::now(at.local(at.now)),
                hint: sync_hint(&status),
                sources: status
                    .sources
                    .iter()
                    .map(|s| SourceInfo {
                        id: s.source.id.clone(),
                        label: s.source.label.clone(),
                        kind: s.source.kind,
                        last_synced_at: s.source.last_synced_at.map(|t| stamp(t, at)),
                        // Error texts can quote paths or server answers: never pass on the
                        // home folder (user name) or anything secret-shaped.
                        last_error: s.source.last_error.as_deref().map(redact),
                        last_error_kind: s.source.last_error_kind,
                        stale: s.stale,
                        state: freshness(s),
                        deadlines_synced_at: later(s.deadlines_synced_at, s.source.last_synced_at)
                            .map(|t| stamp(t, at)),
                        read_with_older_version: s.read_with_older_version,
                    })
                    .collect(),
                counts: status.counts,
                last_synced_at: status.last_synced_at.map(|t| stamp(t, at)),
                stale: status.stale,
                auto_sync: status.auto_sync,
                last_automatic_sync_at: status.last_automatic_sync_at.map(|t| stamp(t, at)),
            }),
            Err(error) => error,
        }
    }
}

// ----- prompts --------------------------------------------------------------------------------

#[prompt_router]
impl PageLampServer {
    #[prompt(name = "weekly_review", description = text::PROMPT_WEEKLY_REVIEW)]
    async fn weekly_review(
        &self,
        Parameters(args): Parameters<WeeklyReviewArgs>,
    ) -> Result<Vec<PromptMessage>, ErrorData> {
        let week = parse_number(args.week.as_deref(), "week")?;
        let course = self.course_state(&args.course).await?;
        // No week given: the course's default week; a course out of session, or with no
        // week to default to (exams), is said so (calendar design §8.1).
        let mut message = match (week, course.out_of_session, course.default_week) {
            _ if course.folder_not_found => text::folder_not_found_prompt(&course.label),
            (Some(week), ..) => text::weekly_review(&course.label, &course.reference, Some(week)),
            (None, Some(why), _) => text::weekly_review_ask(&course.label, why),
            (None, None, Some(week)) => {
                text::weekly_review(&course.label, &course.reference, Some(week))
            }
            (None, None, None) if course.known => text::weekly_review_ask(
                &course.label,
                "has no teaching week right now (exams or a break)",
            ),
            (None, None, None) => text::weekly_review(&course.label, &course.reference, None),
        };
        append_withheld(&mut message, &course.label, course.state);
        Ok(vec![PromptMessage::new_text(Role::User, message)])
    }

    #[prompt(name = "catch_up", description = text::PROMPT_CATCH_UP)]
    async fn catch_up(
        &self,
        Parameters(args): Parameters<CatchUpArgs>,
    ) -> Result<Vec<PromptMessage>, ErrorData> {
        let today = (self.clock)().today;
        let since = match args
            .since
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(text) => NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| {
                ErrorData::invalid_params("since must be a date like 2026-09-01", None)
            })?,
            None => today - TimeDelta::days(i64::from(views::RECENT_DAYS)),
        };
        let course = self.course_state(&args.course).await?;
        let since = since.format("%Y-%m-%d").to_string();
        let mut message = match course.out_of_session {
            _ if course.folder_not_found => text::folder_not_found_prompt(&course.label),
            Some(why) => text::catch_up_not_in_session(&course.label, why),
            None => text::catch_up(&course.label, &course.reference, &since, today),
        };
        append_withheld(&mut message, &course.label, course.state);
        Ok(vec![PromptMessage::new_text(Role::User, message)])
    }

    #[prompt(name = "course_calendar", description = text::PROMPT_COURSE_CALENDAR)]
    async fn course_calendar(
        &self,
        Parameters(args): Parameters<CourseCalendarArgs>,
    ) -> Result<Vec<PromptMessage>, ErrorData> {
        let course = self.course_state(&args.course).await?;
        let message = if course.state.is_readable() {
            text::course_calendar(&course.label, &course.reference)
        } else {
            text::course_calendar_withheld(
                &course.label,
                course.state == AiMaterialsState::TurnedOff,
            )
        };
        Ok(vec![PromptMessage::new_text(Role::User, message)])
    }

    #[prompt(name = "study_plan", description = text::PROMPT_STUDY_PLAN)]
    async fn study_plan(
        &self,
        Parameters(args): Parameters<StudyPlanArgs>,
    ) -> Result<Vec<PromptMessage>, ErrorData> {
        let days = parse_number(args.days.as_deref(), "days")?
            .unwrap_or(14)
            .clamp(1, MAX_PLAN_DAYS);
        let hours = parse_number(args.hours_per_week.as_deref(), "hours_per_week")?;
        let in_session = self.courses_in_session().await;
        Ok(vec![PromptMessage::new_text(
            Role::User,
            text::study_plan(
                days,
                hours,
                in_session
                    .as_ref()
                    .map(|(courses, left_out)| (courses.as_slice(), *left_out)),
                (self.clock)().today,
            ),
        )])
    }
}

#[tool_handler(router = self.tool_router)]
#[prompt_handler(router = self.prompt_router)]
impl ServerHandler for PageLampServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        )
        .with_server_info(
            Implementation::new(brand::MCP_SERVER_KEY, env!("CARGO_PKG_VERSION"))
                .with_title(brand::PRODUCT_NAME)
                .with_description(brand::TAGLINE)
                .with_website_url(brand::HOMEPAGE),
        )
        .with_instructions(text::instructions())
    }

    /// The router's dispatch plus a debug log line: tool name, time, ok/error and output size.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.tool_calls.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let name = clip(&request.name);
        let response = self
            .tool_router
            .call(ToolCallContext::new(self, request, context))
            .await;
        if tracing::enabled!(target: LOG_TARGET, tracing::Level::DEBUG) {
            let outcome = match &response {
                Ok(CallToolResponse::Complete(result)) if result.is_error == Some(true) => "error",
                Ok(_) => "ok",
                Err(_) => "protocol error",
            };
            let bytes = match &response {
                Ok(CallToolResponse::Complete(result)) => {
                    serde_json::to_vec(result).map_or(0, |json| json.len())
                }
                _ => 0,
            };
            tracing::debug!(
                target: LOG_TARGET,
                "tool {name:?}: {outcome}, {} ms, {bytes} bytes",
                started.elapsed().as_millis()
            );
        }
        response
    }
}

impl PageLampServer {
    /// A server over the database at `db_path` (which may not exist yet).
    pub fn new(db_path: PathBuf) -> Self {
        PageLampServer {
            db_path: Arc::new(db_path),
            tool_router: Self::tool_router(),
            prompt_router: Self::prompt_router(),
            tool_calls: Arc::new(AtomicU64::new(0)),
            clock: Arc::new(AsOf::now_local),
        }
    }

    /// The same server on another clock than this computer's (tests: a student in another time
    /// zone, at a fixed moment).
    pub fn with_clock(mut self, clock: impl Fn() -> AsOf + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// Run `f` on a fresh read-only connection on the blocking pool. Errors become a
    /// ready-to-return tool error result.
    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> pagelamp_core::Result<T> + Send + 'static,
    ) -> Result<T, CallToolResult> {
        let db = Arc::clone(&self.db_path);
        match tokio::task::spawn_blocking(move || f(&Store::open_read_only(&db)?)).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(core_error(err)),
            Err(join) => Err(error_result(format!("internal error: {join}"))),
        }
    }

    /// Display label and AI-materials state of a course, for prompts. Before the first sync
    /// the prompt still works (the tools will explain the missing data).
    /// The codes of the courses in session (lifecycle `is_active`) and how many visible courses
    /// are left out; `None` before the first sync.
    async fn courses_in_session(&self) -> Option<(Vec<String>, usize)> {
        let at = (self.clock)();
        let db = Arc::clone(&self.db_path);
        tokio::task::spawn_blocking(move || {
            let store = Store::open_read_only(&db).ok()?;
            let courses = views::list_courses(&store, false, at).ok()?;
            let total = courses.len();
            let in_session: Vec<String> = courses
                .into_iter()
                .filter(|summary| is_active(&summary.lifecycle, at.today))
                .map(|summary| summary.course.code.unwrap_or(summary.course.name))
                .collect();
            let left_out = total - in_session.len();
            Some((in_session, left_out))
        })
        .await
        .ok()
        .flatten()
    }

    async fn course_state(&self, course: &str) -> Result<PromptCourse, ErrorData> {
        let at = (self.clock)();
        let db = Arc::clone(&self.db_path);
        let query = course.to_string();
        let found = tokio::task::spawn_blocking(move || {
            let store = Store::open_read_only(&db)?;
            let course = store.resolve_course(&query)?;
            // What the prompt tells the AI to pass to the tools: the code when it names only
            // this course, else the id (both resolve; the display name may not).
            let reference = match &course.code {
                Some(code) if store.resolve_course(code).is_ok_and(|c| c.id == course.id) => {
                    code.clone()
                }
                _ => course.id.clone(),
            };
            // Where the course is (calendar design §8.1): the week-based prompts use its
            // default week and leave out a course that isn't in session.
            let summary = views::list_courses(&store, false, at)?
                .into_iter()
                .find(|summary| summary.course.id == course.id);
            let (out_of_session, default_week) = match &summary {
                Some(summary) if is_active(&summary.lifecycle, at.today) => {
                    (None, summary.timeline.default_week)
                }
                Some(summary) => (
                    text::not_in_session(summary.lifecycle.state).or(Some("isn't in session")),
                    None,
                ),
                None => (None, None),
            };
            Ok::<_, pagelamp_core::Error>(PromptCourse {
                label: course.display_name(),
                reference,
                state: course.ai_materials(),
                folder_not_found: course.folder_not_found(),
                known: summary.is_some(),
                out_of_session,
                default_week,
            })
        })
        .await
        .map_err(|err| ErrorData::internal_error(err.to_string(), None))?;
        match found {
            Ok(course) => Ok(course),
            Err(
                pagelamp_core::Error::NotInitialised(_) | pagelamp_core::Error::SchemaTooOld { .. },
            ) => Ok(PromptCourse {
                label: course.to_string(),
                reference: course.to_string(),
                state: AiMaterialsState::Readable,
                folder_not_found: false,
                known: false,
                out_of_session: None,
                default_week: None,
            }),
            // Fixed texts: rmcp logs error responses, and neither the query nor the course
            // list belongs in a log.
            Err(pagelamp_core::Error::NotFound(_)) => Err(ErrorData::invalid_params(
                "No course matches that name. Call list_courses for the course codes.",
                None,
            )),
            Err(pagelamp_core::Error::Ambiguous { .. }) => Err(ErrorData::invalid_params(
                "That name matches several courses. Use a course code from list_courses.",
                None,
            )),
            Err(_) => Err(ErrorData::internal_error(
                "Could not read the course list.",
                None,
            )),
        }
    }
}

// ----- helpers --------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::clip;
    use pagelamp_core::store::Store;

    /// The server cleans the text an earlier version stored when it starts: once, and never
    /// creating a database.
    #[tokio::test]
    async fn the_stored_text_is_cleaned_when_the_server_starts() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("pagelamp.db");
        super::clean_stored_text(&db).await;
        assert!(!db.exists(), "no database is created");

        let syllabus = |db: &std::path::Path| -> String {
            Store::open_read_only(db)
                .unwrap()
                .conn()
                .query_row("SELECT syllabus_text FROM courses", [], |row| row.get(0))
                .unwrap()
        };
        Store::open(&db)
            .unwrap()
            .conn()
            .execute_batch(
                "INSERT INTO sources (id, kind, label) VALUES ('canvas:demo', 'canvas', 'Demo');
                 INSERT INTO courses (id, source_id, external_id, code, name, syllabus_text, updated_at)
                 VALUES ('canvas:demo/course/1', 'canvas:demo', '1', 'DEMO101', 'Intro',
                         'Outline: https://lms.example.edu/files/9/download?verifier=Ab12Cd34Zz',
                         '2026-09-20T00:00:00Z');",
            )
            .unwrap();
        super::clean_stored_text(&db).await;
        assert_eq!(
            syllabus(&db),
            "Outline: https://lms.example.edu/files/9/download"
        );
        let store = Store::open(&db).unwrap();
        assert_eq!(
            store.scrubbed_text_version().unwrap(),
            pagelamp_core::scrub::VERSION
        );
        // Recorded: a later start reads the record and writes nothing.
        store
            .conn()
            .execute(
                "UPDATE courses SET syllabus_text = 'https://lms.example.edu/files/9/download?verifier=Later'",
                [],
            )
            .unwrap();
        drop(store);
        super::clean_stored_text(&db).await;
        assert!(syllabus(&db).contains("verifier=Later"));
    }

    #[test]
    fn client_text_is_redacted_flattened_and_clipped() {
        assert_eq!(
            clip("demo\u{202E}\tBearer\txyzSECRET\u{2028}next\nline"),
            "demo Bearer <redacted> next line"
        );
        assert_eq!(clip(&"x".repeat(100)).chars().count(), 64);
    }
}

/// A course as a prompt names it.
struct PromptCourse {
    /// For the prose ("DEMO101 — Intro to Demo Studies").
    label: String,
    /// For tool arguments: a code or id that resolves to this course.
    reference: String,
    state: AiMaterialsState,
    /// Its folder can't be found: it has no materials and no week now, whatever its dates say.
    folder_not_found: bool,
    /// Its lifecycle is known (there is a database and the course is listed).
    known: bool,
    /// Why it is out of the week-based prompts (ended, inactive, not started), if it is.
    out_of_session: Option<&'static str>,
    /// Its default week (`CourseTimeline::default_week`) when in session.
    default_week: Option<u32>,
}

/// A core error as a tool error the model can explain to the student.
fn core_error(err: pagelamp_core::Error) -> CallToolResult {
    use pagelamp_core::Error as E;
    match err {
        E::NotInitialised(_) => error_result(text::not_initialised()),
        E::SchemaTooOld { .. } => error_result(text::needs_database_update()),
        E::NotFound(what) => error_result(format!("Not found: {what}")),
        E::Invalid(what) => error_result(format!("Invalid input: {what}")),
        err @ E::Ambiguous { .. } => error_result(err.to_string()),
        err @ E::SchemaTooNew { .. } => error_result(err.to_string()),
        other => {
            tracing::error!(target: LOG_TARGET, "tool failed: {other}");
            error_result(format!("Internal error: {other}"))
        }
    }
}

fn append_withheld(message: &mut String, label: &str, state: AiMaterialsState) {
    if !state.is_readable() {
        message.push_str("\n\n");
        message.push_str(&text::prompt_withheld(
            label,
            state == AiMaterialsState::TurnedOff,
        ));
    }
}

/// Parse an optional numeric prompt argument ("" = absent).
fn parse_number(value: Option<&str>, name: &str) -> Result<Option<u32>, ErrorData> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(text) => text
            .parse()
            .map(Some)
            .map_err(|_| ErrorData::invalid_params(format!("{name} must be a whole number"), None)),
    }
}

/// Withheld explanation for overview-style results.
fn withheld_note(state: AiMaterialsState) -> Option<String> {
    (!state.is_readable()).then(|| text::withheld(state == AiMaterialsState::TurnedOff))
}

/// For a course whose folder is missing: why it has no materials and no week.
fn folder_not_found(course: &Course) -> Option<String> {
    course.folder_not_found().then(text::folder_not_found)
}

/// URLs worth giving the AI app: LMS links yes, `file://` paths no (they reveal local paths,
/// e.g. the student's user name, and the AI app can't open them anyway).
fn public_url(url: Option<&str>) -> Option<&str> {
    url.filter(|u| !u.trim_start().to_ascii_lowercase().starts_with("file:"))
}

fn kind_name(kind: MaterialKind) -> &'static str {
    kind.as_str()
}

// ----- compact output shapes ------------------------------------------------------------------
// Tool results use these instead of the full view types: fewer tokens, and nothing private
// (source configs, local paths) reaches the AI provider. Times are text from `stamp`, never a
// `Timestamp`, which would be written in UTC.

/// `instant` as the tools give it: on the student's clock, with its offset from UTC
/// ("2026-09-29T23:59:00-04:00"). `now` in the same results says what today is (`text::now`).
fn stamp(instant: Timestamp, at: AsOf) -> String {
    at.local(instant)
        .to_rfc3339_opts(SecondsFormat::Secs, false)
}

#[derive(Serialize)]
struct CourseList {
    now: String,
    courses: Vec<CourseLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

#[derive(Serialize)]
struct CourseLine {
    id: String,
    code: Option<String>,
    name: String,
    /// Null for a course whose lifecycle is ended, inactive or upcoming (an upcoming course
    /// keeps the week the student's own term dates give).
    current_week: Option<u32>,
    week_confidence: Confidence,
    phase: CoursePhase,
    /// Ended courses stay listed (a finished course is useful for reviewing a prerequisite).
    lifecycle: LifecycleState,
    /// Present for a course whose folder isn't there right now.
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_not_found: Option<String>,
    outside_term: bool,
    ai_policy: AiPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_policy_note: Option<String>,
    ai_materials: AiMaterialsState,
    materials: u32,
    readable_materials: u32,
    next_deadline: Option<DeadlineInfo>,
    source: String,
    /// The last full sync of the course's source (modules, materials and their text).
    last_synced_at: Option<String>,
    /// When its deadlines and announcements were last read, when that is later.
    #[serde(skip_serializing_if = "Option::is_none")]
    deadlines_synced_at: Option<String>,
    /// Present for a course whose modules and materials haven't been read yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    structure_pending: Option<String>,
}

/// `deadlines` when it says more than `materials` (it is later).
fn later(deadlines: Option<Timestamp>, materials: Option<Timestamp>) -> Option<Timestamp> {
    deadlines.filter(|at| materials.is_none_or(|full| *at > full))
}

impl CourseLine {
    fn new(summary: &views::CourseSummary, at: AsOf) -> Self {
        CourseLine {
            id: summary.course.id.clone(),
            code: summary.course.code.clone(),
            name: summary.course.name.clone(),
            current_week: summary.timeline.current_week,
            week_confidence: summary.timeline.confidence,
            phase: summary.timeline.phase,
            lifecycle: summary.lifecycle.state,
            folder_not_found: folder_not_found(&summary.course),
            outside_term: summary.timeline.outside_term,
            ai_policy: summary.course.ai_policy,
            ai_policy_note: summary.course.ai_policy_note.clone(),
            ai_materials: summary.ai_materials,
            materials: summary.counts.materials,
            readable_materials: summary.counts.indexed_materials,
            next_deadline: summary
                .next_deadline
                .as_ref()
                .map(|d| DeadlineInfo::new(d, at)),
            source: summary.source_label.clone(),
            last_synced_at: summary.last_synced_at.map(|t| stamp(t, at)),
            deadlines_synced_at: later(summary.deadlines_synced_at, summary.last_synced_at)
                .map(|t| stamp(t, at)),
            structure_pending: summary.structure_pending.then(text::structure_pending),
        }
    }
}

#[derive(Serialize)]
struct CourseInfo {
    id: String,
    code: Option<String>,
    name: String,
    /// The dates that count the course's weeks: the first class and the end of exams (or the
    /// last class), or null. An LMS term that isn't used (e.g. an enrollment window) never
    /// shows here (calendar design §7.13, CAL-18).
    term_start: Option<NaiveDate>,
    term_end: Option<NaiveDate>,
    /// Where those dates come from (`none` when no dates are known).
    term_dates_source: TermAnchorSource,
    /// Where `term_end` comes from, when that is another source (the LMS gives no end of exams;
    /// the school calendar does).
    #[serde(skip_serializing_if = "Option::is_none")]
    term_end_source: Option<TermAnchorSource>,
    url: Option<String>,
    ai_policy: AiPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_policy_note: Option<String>,
}

impl CourseInfo {
    fn new(course: &pagelamp_core::model::Course, timeline: &CourseTimeline) -> Self {
        let term = &timeline.term;
        let first = term.teaching.first();
        let last_class = term.teaching.last().and_then(|segment| segment.last_class);
        let term_end = term.exams_end.or(last_class);
        let end_source = timeline
            .exams_end_source()
            .unwrap_or_else(|| timeline.last_class_source());
        CourseInfo {
            id: course.id.clone(),
            code: course.code.clone(),
            name: course.name.clone(),
            term_start: first.map(|segment| segment.first_class),
            term_end,
            term_dates_source: term.anchor,
            term_end_source: term_end
                .map(|_| end_source)
                .filter(|source| *source != term.anchor),
            url: public_url(course.url.as_deref()).map(str::to_string),
            ai_policy: course.ai_policy,
            ai_policy_note: course.ai_policy_note.clone(),
        }
    }
}

/// Where the course is. Structure only: dates, enums and numbers, never break labels, week
/// topics or quotes (calendar design §7.11, rule 8).
#[derive(Serialize)]
struct TimelineInfo {
    current_week: Option<u32>,
    confidence: Confidence,
    outside_term: bool,
    phase: CoursePhase,
    /// The week to use by default (e.g. the week before a break); null in the exam period.
    #[serde(skip_serializing_if = "Option::is_none")]
    default_week: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    break_after_week: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    teaching: Vec<SegmentInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    breaks: Vec<BreakInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exams_end: Option<NaiveDate>,
    anchor: TermAnchorSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor_origin: Option<CalendarOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_label: Option<LabelInfo>,
    calendar_status: CalendarStatus,
    /// Reasons for the week (may quote module/material titles — course data).
    evidence: Vec<String>,
}

impl TimelineInfo {
    fn new(timeline: CourseTimeline, at: AsOf) -> Self {
        let term = timeline.term;
        TimelineInfo {
            current_week: timeline.current_week,
            confidence: timeline.confidence,
            outside_term: timeline.outside_term,
            phase: timeline.phase,
            default_week: timeline.default_week,
            break_after_week: timeline.break_after_week,
            teaching: term
                .teaching
                .iter()
                .map(|segment| SegmentInfo {
                    first_class: segment.first_class,
                    last_class: segment.last_class,
                    first_week: segment.first_week_number,
                })
                .collect(),
            breaks: term
                .breaks
                .iter()
                .map(|b| BreakInfo {
                    kind: b.kind,
                    start: b.span.start,
                    end: b.span.end,
                    numbered: b.numbered,
                })
                .collect(),
            exams_end: term.exams_end,
            anchor: term.anchor,
            anchor_origin: term.anchor_origin,
            ai_label: term.ai_label.map(|label| LabelInfo::new(label, at)),
            calendar_status: timeline.calendar,
            evidence: timeline.evidence,
        }
    }
}

/// Which model wrote something, and when (`AiLabel`), with the time on the student's clock.
#[derive(Serialize)]
struct LabelInfo {
    backend_label: String,
    model: String,
    created_at: String,
    on_device: bool,
}

impl LabelInfo {
    fn new(label: AiLabel, at: AsOf) -> Self {
        LabelInfo {
            backend_label: label.backend_label,
            model: label.model,
            created_at: stamp(label.created_at, at),
            on_device: label.on_device,
        }
    }
}

#[derive(Serialize)]
struct SegmentInfo {
    first_class: NaiveDate,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_class: Option<NaiveDate>,
    first_week: u32,
}

/// A break as structure: its kind and dates; never its label (material text).
#[derive(Serialize)]
struct BreakInfo {
    kind: BreakKind,
    start: NaiveDate,
    end: NaiveDate,
    numbered: bool,
}

#[derive(Serialize)]
struct ModuleInfo {
    id: String,
    name: String,
    week: Option<u32>,
}

#[derive(Serialize)]
struct MaterialInfo {
    id: String,
    title: String,
    kind: MaterialKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    week: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    module: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// Parts of text available to read_material (0 = no text).
    parts: u32,
    text: TextStatus,
    /// Why a file that isn't downloaded can't be downloaded on request (too_large, locked).
    #[serde(skip_serializing_if = "Option::is_none")]
    download_blocked: Option<DownloadBlock>,
    /// Why there is no text, when the last sync noted it (`list_materials` gives it).
    #[serde(skip_serializing_if = "Option::is_none")]
    not_read: Option<CoverageReason>,
}

impl MaterialInfo {
    fn new(view: &MaterialView, at: AsOf) -> Self {
        MaterialInfo {
            id: view.id.clone(),
            title: view.title.clone(),
            kind: view.kind,
            week: view.week_hint,
            module: view.module_name.clone(),
            published_at: view.published_at.map(|t| stamp(t, at)),
            url: public_url(view.url.as_deref()).map(str::to_string),
            parts: view.chunk_count,
            text: view.text_status,
            download_blocked: view.download_blocked,
            not_read: None,
        }
    }
}

#[derive(Serialize)]
struct DeadlineInfo {
    title: String,
    kind: EventKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    due_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    starts_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ends_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    course: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// Done, and who says so: "student" or "canvas" (not why Canvas does).
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<&'static str>,
}

impl DeadlineInfo {
    fn new(deadline: &Deadline, at: AsOf) -> Self {
        let event = &deadline.event;
        DeadlineInfo {
            title: event.title.clone(),
            kind: event.kind,
            due_at: event.due_at.map(|t| stamp(t, at)),
            starts_at: event.starts_at.map(|t| stamp(t, at)),
            ends_at: event.ends_at.map(|t| stamp(t, at)),
            course: deadline
                .course_code
                .clone()
                .or_else(|| deadline.course_name.clone()),
            url: event.url.clone(),
            done: deadline.done.map(|mark| match mark.by {
                DoneBy::Student => "student",
                DoneBy::Submitted | DoneBy::Excused | DoneBy::MarkedComplete => "canvas",
            }),
        }
    }
}

#[derive(Serialize)]
struct AnnouncementInfo {
    id: String,
    title: String,
    posted_at: Option<String>,
}

#[derive(Serialize)]
struct Overview {
    now: String,
    guidance: String,
    data_as_of: String,
    /// Present for a course whose modules and materials haven't been read yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    structure_pending: Option<String>,
    course: CourseInfo,
    ai_materials: AiMaterialsState,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    lifecycle: LifecycleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_not_found: Option<String>,
    timeline: TimelineInfo,
    current_modules: Vec<ModuleInfo>,
    recent_materials: Vec<MaterialInfo>,
    upcoming_deadlines: Vec<DeadlineInfo>,
    recent_announcements: Vec<AnnouncementInfo>,
    source: String,
    last_synced_at: Option<String>,
    /// For a Canvas course a full sync has read: its Home page, its syllabus and what PageLamp
    /// did not read. Structure only (given when the text is withheld too).
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    coverage: Option<CoverageInfo>,
}

/// What `course_overview` says about what PageLamp read of a course (`CoverageView`).
#[derive(Serialize)]
struct CoverageInfo {
    /// What the course's Home shows in Canvas.
    home_shows: CourseHomeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    home: Option<MaterialRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    syllabus: Option<MaterialRef>,
    /// Announcements PageLamp has of the course (get_announcements reads them).
    announcements_synced: u32,
    not_readable: Vec<NotReadableInfo>,
    /// How many more there are than `not_readable` lists.
    #[serde(skip_serializing_if = "is_zero")]
    not_readable_more: u32,
}

#[derive(Serialize)]
struct NotReadableInfo {
    area: CoverageArea,
    reason: CoverageReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// How many items the entry stands for, when more than one.
    #[serde(skip_serializing_if = "is_one")]
    count: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

impl From<CoverageView> for CoverageInfo {
    fn from(view: CoverageView) -> Self {
        CoverageInfo {
            home_shows: view.home_kind,
            home: view.home,
            syllabus: view.syllabus,
            announcements_synced: view.announcements_synced,
            not_readable: view
                .not_readable
                .into_iter()
                .map(|entry| NotReadableInfo {
                    area: entry.area,
                    reason: entry.reason,
                    title: entry.title,
                    url: public_url(entry.url.as_deref()).map(str::to_string),
                    count: entry.count,
                })
                .collect(),
            not_readable_more: view.not_readable_more,
        }
    }
}

/// `list_materials`: one page of a course's materials.
#[derive(Serialize)]
struct MaterialPage {
    now: String,
    data_as_of: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    structure_pending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_not_found: Option<String>,
    course: String,
    ai_materials: AiMaterialsState,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    /// Which materials these are, and how to get the next ones. (Absent, like `total`, for a
    /// course whose materials haven't been read yet, or whose folder is missing.)
    #[serde(skip_serializing_if = "Option::is_none")]
    shown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u32>,
    /// Present when the student could download some files here in the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    not_downloaded: Option<String>,
    materials: Vec<MaterialInfo>,
}

#[derive(Serialize)]
struct Week {
    now: String,
    guidance: String,
    data_as_of: String,
    /// Present for a course whose modules and materials haven't been read yet: an empty week
    /// then means "not read", not "nothing there".
    #[serde(skip_serializing_if = "Option::is_none")]
    structure_pending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_not_found: Option<String>,
    course: CourseInfo,
    ai_materials: AiMaterialsState,
    phase: CoursePhase,
    week: Option<u32>,
    requested_week: Option<u32>,
    available_weeks: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    modules: Vec<ModuleInfo>,
    materials: Vec<MaterialInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<String>,
}

#[derive(Serialize)]
struct DeadlineList {
    now: String,
    deadlines: Vec<DeadlineInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<String>,
}

#[derive(Serialize)]
struct SavedPlan {
    saved: bool,
    id: i64,
    created_at: String,
    items: usize,
}

/// `get_study_plan`: a stored plan (`StoredStudyPlan`) with its time on the student's clock.
#[derive(Serialize)]
struct PlanInfo {
    id: i64,
    created_at: String,
    plan: StudyPlan,
    origin: PlanOrigin,
    generation_id: Option<String>,
    ai_label: Option<LabelInfo>,
}

#[derive(Serialize)]
struct SyncInfo {
    now: String,
    sources: Vec<SourceInfo>,
    counts: StoreCounts,
    last_synced_at: Option<String>,
    stale: bool,
    /// How often PageLamp syncs by itself while its app is open ("off": only when the student
    /// starts a sync). Read-only here: nothing an MCP client does changes it or starts a sync.
    auto_sync: AutoSync,
    /// When an automatic sync last ended with every source it could sync synced.
    last_automatic_sync_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

/// How fresh one source's data is: what only the student can fix first.
fn freshness(status: &views::SourceStatus) -> text::Freshness {
    let source = &status.source;
    if auto_sync::needs_the_student(source) {
        text::Freshness::NeedsStudent
    } else if source.last_synced_at.is_none() {
        text::Freshness::NeverSynced
    } else if source.last_error.is_some() {
        text::Freshness::Failed
    } else if status.stale && !status.deadlines_stale {
        text::Freshness::MaterialsOld
    } else if status.stale {
        text::Freshness::Old
    } else {
        text::Freshness::Fresh
    }
}

/// What to tell the student when some data isn't fresh (the worst source decides).
fn sync_hint(status: &views::SyncStatus) -> Option<String> {
    let worst = status
        .sources
        .iter()
        .map(freshness)
        .min()
        .unwrap_or(text::Freshness::Fresh);
    text::freshness_hint(worst, status.auto_sync != AutoSync::Off)
}

/// What the "data as of" line of the read tools says about `course`: the two clocks of its
/// source, and whether the course still waits for its first full sync.
fn data_as_of(store: &Store, course: &Course, at: AsOf) -> pagelamp_core::Result<text::DataAsOf> {
    let light = auto_sync::light_sync(store)?;
    let structure_pending = light.structure_pending.contains(&course.id);
    let Some(source) = store.get_source(&course.source_id)? else {
        return Ok(text::DataAsOf {
            structure_pending,
            ..text::DataAsOf::default()
        });
    };
    // (A time after now tells nothing: the clock was set forward when it was recorded. Each of
    // the two clocks is checked before the newer is taken.)
    Ok(text::DataAsOf {
        materials: auto_sync::known(source.last_synced_at, at.now),
        deadlines: light.deadlines_synced_at_by(&source, at.now),
        structure_pending,
    })
}

#[derive(Serialize)]
struct SourceInfo {
    id: String,
    label: String,
    kind: SourceKind,
    last_synced_at: Option<String>,
    last_error: Option<String>,
    last_error_kind: Option<SourceErrorKind>,
    stale: bool,
    /// fresh / old / never_synced / failed / needs_student (only the student can fix it).
    state: text::Freshness,
    /// When deadlines and announcements were last read, when that is later than the last
    /// full sync (`last_synced_at`).
    #[serde(skip_serializing_if = "Option::is_none")]
    deadlines_synced_at: Option<String>,
    /// A calendar feed last read by an older version of PageLamp: a sync reads its entries anew.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    read_with_older_version: bool,
}
