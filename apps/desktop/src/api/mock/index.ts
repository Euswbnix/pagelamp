// In-memory implementation of PageLampApi for `pnpm dev:mock` and tests.
//
// It behaves like the real facade where the UI can tell the difference: validation errors use
// the same AppError kinds, sync streams SyncEvents over time, and settings persist for the
// session. Pick a state to look at with `?scenario=` in the URL, e.g.
//   http://localhost:1420/?scenario=expired#/sources
// Scenarios: demo (default) · empty · expired · error · busy · crashed · auto-sync-due ·
// light-synced · canvas-old · canvas-hidden-lists; updates (M0.4):
// update-available · upgrader · upgrader-from-01 · upgrader-from-alpha1 · updated · deb;
// worker-blocked (M0.5); AI setup (M1): ai-key · ai-local · ai-unpriced · ai-budget ·
// ai-disclosure-changed · ai-errors · ai-keychain-locked; the ChatGPT plan (M2), offered only in
// these: codex-not-installed · codex-signed-out · codex-plus ·
// codex-edu · codex-api-key · codex-outdated-pin · codex-outdated-app · codex-free · codex-cap
// (elsewhere the plan isn't offered, as in every build until OpenAI confirms in writing);
// course weeks and lifecycle (M0.10): uoft-fall · phases · all-past (see courseScenarios.ts);
// reminders (M3): reminders-due · reminders-no-tray · reminders-from-image (see reminders.ts).
// weekly note: weekly-note-monday (opted in, an API key, Monday) · weekly-note-cut-off (PageLamp was
// closed while it wrote that Monday's note; see weeklyNote.ts).
// keychain-asks: macOS asks before PageLamp may read the calendar's address and the API key.
//
// Secrets passed to this mock (tokens, feed URLs) are validated and then dropped — never stored,
// never logged.

import { calendarToInput } from "@/lib/calendarInput";
import { listenForStudentInput } from "@/lib/studentInput";
import { type BackendRef, type EstimateRequest, sameBackend } from "../ai";
import type { AvailableUpdate, PageLampApi } from "../client";
import { ApiError } from "../errors";
import {
  type ApplyDatesReport,
  type AppStatus,
  type AutoSync,
  aiMaterialsState,
  type CourseDatesInput,
  type CourseSummary,
  type CourseSyncSummary,
  type CourseTimeline,
  type CoverageView,
  type Deadline,
  type DoneMark,
  type EventKind,
  type ExamAhead,
  type MaterialView,
  type NotReadable,
  type ReplacedDates,
  type SourceKind,
  type SourceRecord,
  type SourceSyncResult,
  type SyncDue,
  type SyncEvent,
  type SyncPrefs,
  type SyncRequest,
  type SyncSummary,
  type UpdateChannel,
  type UpdateCheckRecord,
} from "../types";
import { createMockActivity } from "./activity";
import { createMockAi, type MockGatedRun } from "./ai";
import {
  addDays,
  datesProblem,
  defaultKeepUntil,
  ev,
  isoOf,
  orFinalExam,
  withCourseDates,
  withoutStudentDates,
  withStudentDates,
} from "./calendar";
import { calendarExportOf } from "./calendarExport";
import { buildCalendarScenarioDb } from "./courseScenarios";
import { byExamOrder, examOf } from "./exams";
import { createExplainMock } from "./explain";
import {
  buildMockDb,
  diagnosticReport,
  MOCK_APP_VERSION,
  MOCK_BINARY_PATH,
  MOCK_PREVIOUS_VERSION,
  MOCK_UPDATE_VERSION,
  type MockCourse,
  type MockDb,
  type MockScenario,
  mcpClientConfigs,
  plainCoverage,
} from "./fixtures";
import { createPlanMock } from "./plan";
import { createProposalsMock } from "./proposals";
import { createRemindersMock } from "./reminders";
import { createLifecycleMock, DOWNLOAD_BYTES, downloadedFiles } from "./removal";
import { sessionKey } from "./sessions";
import { createWeeklyNoteMock, dayOf, isDeadline, noteDays } from "./weeklyNote";
import { whatsNewSince } from "./whatsNew";

export { MOCK_SCENARIOS, type MockScenario } from "./fixtures";

/** A page event that stands in for the shell's "startup:check" (tests dispatch it). */
export const MOCK_STARTUP_CHECK_EVENT = "pagelamp:startup-check";

export interface MockOptions {
  scenario?: MockScenario;
  /** Simulated latency of every call in ms (0 in tests). */
  latencyMs?: number;
  /** Delay between streamed sync events in ms. */
  syncStepMs?: number;
  /** The window was started without being shown (a start at login). */
  startedHidden?: boolean;
  /** This page load is a reload: the process had loaded the page before. */
  reloaded?: boolean;
  /** Fixed clock for deterministic tests. */
  now?: () => Date;
}

const DAY = 24 * 60 * 60 * 1000;
/** The kinds a student can tick done (the facade's `EventKind::is_deadline`). */
const DONE_KINDS: EventKind[] = ["assignment_due", "quiz_due", "exam", "planner_item"];
/** startup_tasks lists at most this many offers and suggestions (the facade's STARTUP_LIST_MAX). */
const STARTUP_LIST_MAX = 20;

/** What a course's dates are made of in the mock (`datesRecord`). */
interface CourseDatesRecord {
  timeline: MockCourse["timeline"];
  lifecycle: MockCourse["lifecycle"];
  term: Pick<MockCourse["course"], "term_start" | "term_end" | "term_source">;
}

/** Names one copy by what its report says of it (`replacedRecords`). */
function copyKey(r: ReplacedDates): string {
  const { given } = r;
  return JSON.stringify([
    [r.course_id, r.start, r.end, r.legacy, r.copied_from, r.calendar_id],
    [given?.from, given?.start, given?.end, given?.calendar_id],
  ]);
}

/** The facade's refusal of a copy from a calendar that counts no weeks (session.rs). */
const COPY_REFUSED =
  "This course's calendar has no first day of classes, so it can't be copied: set its dates first.";

function sleep(ms: number): Promise<void> {
  return ms > 0 ? new Promise((resolve) => setTimeout(resolve, ms)) : Promise.resolve();
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

function whenOf(d: Deadline): number | null {
  const iso = d.due_at ?? d.starts_at;
  return iso ? Date.parse(iso) : null;
}

function parseHttpUrl(value: string, allowWebcal = false): URL | null {
  try {
    const url = new URL(value.trim());
    const ok =
      url.protocol === "https:" ||
      url.protocol === "http:" ||
      (allowWebcal && url.protocol === "webcal:");
    return ok ? url : null;
  } catch {
    return null;
  }
}

/**
 * Mirrors the backend's normalize_base_url (pagelamp-canvas), in the same order: a pasted token
 * ("7~AbC…") or a single word ("canvas", "7", "canvas.") is refused before anything else, then a
 * page link (path, query or fragment), then anything but https (http only for localhost). The
 * messages never repeat the input; at most the host.
 */
function canvasAddress(input: string): URL {
  const trimmed = input.trim();
  const invalid = () =>
    new ApiError(
      "invalid",
      "That is not a Canvas address. Enter just the address, like https://lms.example.edu",
    );
  if (trimmed.includes("~")) throw invalid();
  const withScheme = trimmed.includes("://") ? trimmed : `https://${trimmed}`;
  // The host as typed, before the URL parser turns "7" into 0.0.0.7: after "://", up to the
  // first / ? #, without user info, without a port (unless IPv6), without a trailing dot.
  let typed = withScheme.slice(withScheme.indexOf("://") + 3).split(/[/?#]/)[0] ?? "";
  typed = typed.split("@").pop() ?? "";
  if (!typed.startsWith("[")) typed = typed.split(":")[0] ?? "";
  typed = typed.replace(/\.+$/, "");
  if (!typed.includes(".") && !typed.startsWith("[") && typed !== "localhost") throw invalid();
  let url: URL;
  try {
    url = new URL(withScheme);
  } catch {
    throw invalid();
  }
  const host = url.hostname;
  if (!host || (!host.includes(".") && !host.includes(":") && host !== "localhost")) {
    throw invalid();
  }
  if (url.username || url.password) throw invalid();
  if ((url.pathname !== "/" && url.pathname !== "") || url.search || url.hash) {
    throw new ApiError(
      "invalid",
      `That is a link to a page, not a Canvas address. Enter just the address, like https://${url.host}`,
    );
  }
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(host);
  if (!(url.protocol === "https:" || (url.protocol === "http:" && local))) throw invalid();
  return url;
}

/** The browser tab losing focus stands in for the desktop window's. */
function onWindowBlur(onBlur: () => void): () => void {
  const handler = () => onBlur();
  window.addEventListener("blur", handler);
  return () => window.removeEventListener("blur", handler);
}

export function createMockApi(options: MockOptions = {}): PageLampApi {
  // The mock stands for one page load: it "loaded" when it was made.
  const loadedAt = Date.now();
  const loadedSteady = Math.floor(performance.now());
  const scenario = options.scenario ?? "demo";
  const latency = options.latencyMs ?? 250;
  const syncStep = options.syncStepMs ?? 350;
  const now = options.now ?? (() => new Date());
  const db: MockDb = buildCalendarScenarioDb(now(), scenario) ?? buildMockDb(now(), scenario);
  let syncing = false;
  const activity = createMockActivity(now);
  /** Set by cancelSync: the running sync stops at its next step. */
  let cancelRequested = false;
  let nextId = 1;

  // Updates (M0.4). A fresh install ("empty") hasn't seen the update-check disclosure yet; an
  // upgrader hasn't seen "What's new"; some scenarios have never checked. 0.1 never recorded its
  // version, so upgraders from it have none.
  const upgradedFrom =
    scenario === "upgrader"
      ? MOCK_PREVIOUS_VERSION
      : scenario === "upgrader-from-alpha1"
        ? "0.3.0-alpha.1"
        : null;
  const offersUpdate = scenario === "update-available" || scenario === "deb";
  const updates = {
    prefs: { auto_check: true, channel: null as UpdateChannel | null },
    disclosureSeen: scenario !== "empty",
    whatsNewSeen:
      scenario !== "upgrader" &&
      scenario !== "upgrader-from-01" &&
      scenario !== "upgrader-from-alpha1",
    lastCheck: (offersUpdate || scenario === "upgrader" || scenario === "upgrader-from-01"
      ? null
      : {
          at: new Date(now().getTime() - 2 * 60 * 60 * 1000).toISOString(),
          channel: "beta",
          outcome: { kind: "up_to_date" },
        }) as UpdateCheckRecord | null,
  };
  // Automatic sync: the facade's rule, as far as the UI can tell the difference. Due when the
  // setting is on, What's new is dismissed, no sync runs, and a source that can be tried was last
  // synced an interval or more ago, and no wait after an attempt that didn't end well (here: one
  // the student stopped; the sources that fail in this mock are left out of automatic runs).
  //
  // Two clocks. With the student at the app (`attended`) the run is a full sync, due by the last
  // full sync. From the timer (`unattended`) Canvas is read lightly (deadlines and announcements
  // only; folders and feeds in full), due by the later of the full sync and the last light read.
  const autoSync = {
    mode: (scenario === "light-synced" || scenario === "canvas-old"
      ? "off"
      : "twice_daily") as AutoSync,
    /** No automatic sync before this time (ms). */
    retryAt: 0,
  };
  /** Sources an automatic run tries: not the ones only the student can fix. */
  function triedAutomatically(): SourceRecord[] {
    return db.sources.filter(
      (s) => s.last_error_kind !== "auth_expired_or_revoked" && s.last_error_kind !== "not_found",
    );
  }
  function syncDue(): SyncDue {
    const mode = autoSync.mode;
    const tried = triedAutomatically();
    const may =
      mode !== "off" &&
      updates.whatsNewSeen &&
      !syncing &&
      !db.externalSyncRunning &&
      tried.length > 0 &&
      now().getTime() >= autoSync.retryAt;
    return {
      attended: may && dueSources("attended").length > 0,
      unattended: may && dueSources("unattended").length > 0,
    };
  }
  /** The sources a run with this trigger would sync: the ones its own clock calls old. */
  function dueSources(trigger: "attended" | "unattended"): SourceRecord[] {
    const cutoff = now().getTime() - (autoSync.mode === "daily" ? DAY : DAY / 2);
    const old = (at: string | null | undefined) => !at || Date.parse(at) <= cutoff;
    return triedAutomatically().filter((s) =>
      old(
        trigger === "attended"
          ? s.last_synced_at
          : (db.deadlinesSyncedAt[s.id] ?? s.last_synced_at),
      ),
    );
  }

  /** An automatic run and a source whose secret the keychain asks about: it isn't read. */
  function leftOut(source: SourceRecord, onEvent: (event: SyncEvent) => void): SourceSyncResult {
    const at = now().toISOString();
    const error = `The keychain asks before PageLamp may read '${source.label}'.`;
    const failed = { ok: false, error, error_kind: "network" } as const;
    onEvent({ type: "source_started", source_id: source.id, label: source.label });
    onEvent({ type: "source_finished", source_id: source.id, ...failed });
    return {
      source_id: source.id,
      label: source.label,
      kind: source.kind,
      ...failed,
      started_at: at,
      finished_at: at,
      courses: 0,
      modules: 0,
      materials: 0,
      files_downloaded: 0,
      files_indexed: 0,
      events: 0,
      warnings: [],
      course_summaries: [],
      requests: null,
    };
  }

  /** What the timer's run does to Canvas: its deadlines and announcements, nothing per course. */
  function lightSync(source: SourceRecord, onEvent: (event: SyncEvent) => void): SourceSyncResult {
    const startedAt = now().toISOString();
    onEvent({ type: "source_started", source_id: source.id, label: source.label });
    db.deadlinesSyncedAt[source.id] = now().toISOString();
    onEvent({ type: "source_finished", source_id: source.id, ok: true });
    const courses = db.courses.filter((c) => c.course.source_id === source.id);
    return {
      source_id: source.id,
      label: source.label,
      kind: source.kind,
      ok: true,
      error: null,
      error_kind: null,
      started_at: startedAt,
      finished_at: now().toISOString(),
      courses: courses.length,
      modules: 0,
      materials: 0,
      files_downloaded: 0,
      files_indexed: 0,
      events: courses.reduce((n, c) => n + c.deadlines.length, 0),
      warnings: [],
      // Like the facade: each course is there, and nothing of what a full sync reads is counted.
      course_summaries: courses.map((c) => ({
        course: c.course.code ?? c.course.name,
        modules: 0,
        pages: 0,
        files: 0,
        events: 0,
        warnings: 0,
        linked_pages: 0,
        linked_files: 0,
        not_read: 0,
        pages_hidden: false,
        files_hidden: false,
      })),
    };
  }

  /**
   * The reasons that count in a summary's `not_read`: what went wrong or what the student can
   * act on, not what PageLamp never reads by rule.
   */
  const GAPS: ReadonlySet<NotReadable["reason"]> = new Set([
    "would_mark_viewed",
    "failed_this_sync",
    "capped",
    "locked",
    "no_longer_in_canvas",
  ]);

  /** One course's line in a full sync's summary; its record is rewritten by that sync. */
  function courseSummary(c: MockCourse): CourseSyncSummary {
    const counts = {
      course: c.course.code ?? c.course.name,
      modules: c.modules.length,
      pages: c.materials.filter((m) => m.kind === "page").length,
      files: c.materials.filter((m) => m.kind === "file").length,
      events: c.deadlines.length,
      warnings: 0,
    };
    // Like the facade: a full sync writes the course's record, also when there was none (the
    // first one after the update).
    c.coverage ??= plainCoverage(c, now());
    c.coverage.writtenAt = now().toISOString();
    return {
      ...counts,
      linked_pages: c.coverage.linkedPages,
      linked_files: c.coverage.linkedFiles,
      not_read: c.coverage.notRead.filter((n) => GAPS.has(n.reason)).length,
      pages_hidden: c.coverage.pagesList === "hidden",
      files_hidden: c.coverage.filesList === "hidden",
    };
  }

  /** `CourseOverview.coverage`: the record, with the files that aren't downloaded counted now. */
  function coverageView(c: MockCourse): CoverageView | null {
    const record = c.coverage;
    if (!record) return null;
    const files = c.materials.filter(
      (m) => m.kind === "file" && m.text_status === "not_downloaded",
    );
    const group = (reason: NotReadable["reason"], count: number): NotReadable[] =>
      count > 0 ? [{ area: "files", reason, title: null, url: null, count }] : [];
    const all = [
      ...group("needs_download", files.filter((m) => !m.download_blocked).length),
      ...group("too_large", files.filter((m) => m.download_blocked === "too_large").length),
      ...group("locked", files.filter((m) => m.download_blocked === "locked").length),
      ...record.notRead,
    ];
    const shown = all.slice(0, 20);
    const home = c.materials.find((m) => m.id === record.homeId);
    return {
      home_kind: record.homeKind,
      home_state: record.homeState,
      home: home ? { id: home.id, title: home.title } : null,
      syllabus: null,
      pages_list: record.pagesList,
      files_list: record.filesList,
      not_readable: shown,
      not_readable_more: all.length - shown.length,
      announcements_synced: c.announcements.length,
      counts: {
        pages: c.materials.filter((m) => m.kind === "page").length,
        linked_pages: record.linkedPages,
        files: c.materials.filter((m) => m.kind === "file").length,
        linked_files: record.linkedFiles,
        capped: record.notRead.filter((n) => n.reason === "capped").length,
        off_site_links: 0,
      },
      written_at: record.writtenAt,
    };
  }

  function effectiveChannel(): UpdateChannel {
    return updates.prefs.channel ?? (MOCK_APP_VERSION.includes("-") ? "beta" : "stable");
  }
  function mockUpdate(): AvailableUpdate {
    const releasePage = `https://github.com/Euswbnix/pagelamp/releases/tag/v${MOCK_UPDATE_VERSION}`;
    return {
      version: MOCK_UPDATE_VERSION,
      date: new Date(now().getTime() - DAY).toISOString(),
      notes:
        "- Every course shows its week and phase.\n- Finished courses move to a “Past” group.\n- Fixes for syncing large course folders.",
      release_page: releasePage,
      download_url: scenario === "deb" ? releasePage : null,
    };
  }

  async function respond<T>(value: T | (() => T), extraLatency = 0): Promise<T> {
    await sleep(latency + extraLatency);
    const result = typeof value === "function" ? (value as () => T)() : value;
    return clone(result);
  }

  function findCourse(courseId: string): MockCourse {
    const found = db.courses.find((c) => c.course.id === courseId);
    if (!found) throw new ApiError("not_found", `No course with id ${courseId}`);
    return found;
  }

  function findSource(sourceId: string): SourceRecord {
    const found = db.sources.find((s) => s.id === sourceId);
    if (!found) throw new ApiError("not_found", `No source with id ${sourceId}`);
    return found;
  }

  /** The folders of downloads that a source's courses have. */
  function downloadFolders(source: SourceRecord) {
    if (source.kind !== "canvas") return [];
    return db.courses
      .filter((c) => c.course.source_id === source.id)
      .concat(courseLifecycle.removedWithFiles(source.id))
      .map((c) => ({
        name: `${c.course.code ?? "course"}-${c.course.id.split("/").pop()}`,
        files: downloadedFiles(c).length,
      }))
      .filter((folder) => folder.files > 0);
  }

  function sourceLabel(sourceId: string) {
    return db.sources.find((s) => s.id === sourceId)?.label ?? sourceId;
  }

  function sourceSyncedAt(sourceId: string) {
    return db.sources.find((s) => s.id === sourceId)?.last_synced_at ?? null;
  }

  /** When the source's deadlines were last read: a light read since, else its full sync. */
  function deadlinesSyncedAt(sourceId: string) {
    return db.deadlinesSyncedAt[sourceId] ?? sourceSyncedAt(sourceId);
  }

  /** What the course's site said of a deadline before the student's first tick (`done_in_source`). */
  const doneInSource = new Map<string, DoneMark | null>();

  function deadlinesWithin(courses: MockCourse[], daysAhead: number, daysBack: number) {
    const t = now().getTime();
    return courses
      .flatMap((c) => c.deadlines)
      .filter((d) => {
        const w = whenOf(d);
        return w !== null && w >= t - daysBack * DAY && w <= t + daysAhead * DAY;
      })
      .sort((a, b) => (whenOf(a) ?? 0) - (whenOf(b) ?? 0));
  }

  /**
   * The deadlines a weekly note is about: from now to the end of the 7th day after today (the
   * facade's note_context).
   */
  function noteDeadlines(courses: MockCourse[]) {
    const { to } = noteDays(now());
    return deadlinesWithin(courses, 9, 0).filter((d) => isDeadline(d) && !d.done && dayOf(d) <= to);
  }

  /** The exams ahead within `withinDays` days, as the facade's exams_ahead gives them. */
  function examsWithin(withinDays: number): ExamAhead[] {
    const today = isoOf(now());
    return db.courses
      .filter((c) => !c.course.hidden)
      .filter((c) => !["ended", "inactive"].includes(lifecycleOf(c).state))
      .map((c) => {
        const accepted = courseProposals.acceptedOf(c.course.id);
        return examOf(c.course, accepted, copiedCalendars.has(c.course.id), today);
      })
      .filter((row): row is ExamAhead => row !== null && row.days_left <= withinDays)
      .sort(byExamOrder);
  }

  /** Every week with a module or material, plus the current week, ascending (like Rust). */
  function availableWeeks(c: MockCourse): number[] {
    const weeks = new Set<number>();
    for (const m of [...c.modules, ...c.materials]) if (m.week_hint) weeks.add(m.week_hint);
    const timeline = timelineOf(c);
    if (timeline.current_week) weeks.add(timeline.current_week);
    if (timeline.default_week) weeks.add(timeline.default_week);
    return [...weeks].sort((a, b) => a - b);
  }

  /** The lifecycle with "I'm still taking this" applied, as the facade computes it per read. */
  // Lifecycle, removal suggestions and removal (removal.ts). lifecycleOf applies "I'm still
  // taking this" and snoozes, as the facade computes them per read.
  const courseLifecycle = createLifecycleMock({ db, scenario, now, respond, findCourse });
  const lifecycleOf = courseLifecycle.lifecycleOf;

  /** Ended, Inactive and Upcoming courses leave the week-based views (the facade's D43 rule). */
  function inWeekViews(c: MockCourse): boolean {
    const state = lifecycleOf(c).state;
    return state !== "ended" && state !== "inactive" && state !== "upcoming";
  }
  /**
   * The timeline every view shows, as the facade computes it: a course that is over, inactive
   * or not started has no current week, default week or current modules.
   */
  function timelineOf(c: MockCourse): CourseTimeline {
    // Whether the course counts its weeks from a calendar in force (a copied one too), as the
    // facade says it.
    const timeline = {
      ...c.timeline,
      term: {
        ...c.timeline.term,
        own_calendar: hasCalendar(c),
        copied_calendar: copiedCalendars.has(c.course.id),
      },
    };
    if (inWeekViews(c)) return timeline;
    return {
      ...timeline,
      current_week: null,
      default_week: null,
      current_module_ids: [],
      confidence: "low",
    };
  }
  /** Which course a course's dates were copied from ("also use these dates in"), by id. */
  const copiedFrom = new Map<string, string>();

  /**
   * Courses whose dates the student saved with the dates form v2 or accepted, by id (before the
   * proposals mock: its scenario accepts one).
   */
  const ownCalendars = new Set<string>();

  /**
   * The courses a study plan covers (the facade's plan scope): without a list, every visible,
   * active course; with one, the named courses that aren't hidden (a course that has ended is
   * still planned; an unknown one isn't found). None: blocked with no_course_to_plan.
   */
  function planCourses(wanted: readonly string[]): MockCourse[] {
    if (wanted.length === 0) {
      return db.courses.filter((c) => !c.course.hidden && lifecycleOf(c).is_active);
    }
    const named = wanted.map(findCourse).filter((c) => !c.course.hidden);
    return named.filter((c, i) => named.findIndex((o) => o.course.id === c.course.id) === i);
  }

  /**
   * The weekly note has nothing to write about (the facade's writable_note_context): no visible
   * active course, no deadline on the days it covers, and no plan item of the last 7 days or today
   * (a hidden or removed course's left out; one of a course the mock doesn't know counts).
   */
  function noteHasNothingToWrite(): boolean {
    const visible = db.courses.filter((c) => !c.course.hidden);
    const today = isoOf(now());
    const weekAgo = addDays(today, -7);
    const leftOut = new Set([
      ...db.courses.filter((c) => c.course.hidden).map((c) => c.course.id),
      ...courseLifecycle.removedIds(),
    ]);
    const planItems = (db.studyPlan?.plan.items ?? []).filter(
      (item) =>
        item.date >= weekAgo &&
        item.date <= today &&
        !(item.course_id != null && leftOut.has(item.course_id)),
    );
    return (
      !visible.some((c) => lifecycleOf(c).is_active) &&
      noteDeadlines(visible).length === 0 &&
      planItems.length === 0
    );
  }
  /**
   * The AI gate of one run, as in the facade: the AI mock's estimate (its blocks; the student may
   * override a reached budget), then who the feature's model runs on. `ai` is created below;
   * this is only called later.
   */
  async function aiGate(request: EstimateRequest, overrideBudget: boolean): Promise<MockGatedRun> {
    const status = await ai.aiStatus();
    const choice = status.features.find((f) => f.feature === request.feature)?.choice;
    const backend = choice
      ? status.backends.find((b) => sameBackend(b.backend, choice.backend))
      : undefined;
    if (!choice || !backend) {
      throw new ApiError("blocked", "No model chosen.", { blocked: "no_model_chosen" });
    }
    // Where the run goes, decided first by the model (a server here that can't be asked fails
    // the run here), as the facade's runs do; then its blocks.
    const onDevice = await ai.modelRunsHere(choice, true);
    const estimate = await ai.estimateGeneration(request);
    const block = estimate.would_block ?? null;
    if (block && !(block === "budget_reached" && overrideBudget)) {
      throw new ApiError("blocked", "The AI gate stopped this run.", { blocked: block });
    }
    // The "ai-errors" endpoint fails every request it gets.
    const failure =
      scenario === "ai-errors"
        ? new ApiError("model", "The provider is limiting requests.", {
            model_error: "rate_limited",
          })
        : null;
    const priced = backend.kind === "api_key" && estimate.price_known;
    return {
      backend: choice.backend,
      backend_label: backend.label,
      model: choice.model,
      on_device: onDevice,
      priced,
      failure,
    };
  }

  /** Whether the backend is still set up (a provider can be removed while a run goes on). */
  const backendExists = async (backend: BackendRef) =>
    (await ai.aiStatus()).backends.some((b) => sameBackend(b.backend, backend));

  // Reminders, their settings, the tray and the login item (reminders.ts).
  const { dueNow: dueReminders, ...remindersApi } = createRemindersMock({
    scenario,
    now,
    respond,
    courses: () => db.courses,
  });

  // Study plans written by PageLamp (plan.ts).
  const studyPlans = createPlanMock({
    db,
    now,
    respond,
    step: () => sleep(syncStep),
    activity,
    gate: (courses, horizonDays, note, overrideBudget) =>
      aiGate({ feature: "study_plan", courses, horizon_days: horizonDays, note }, overrideBudget),
    backendExists,
    planCourses,
  });

  // Weekly explanations (explain.ts).
  const explanations = createExplainMock({
    now,
    respond,
    step: () => sleep(syncStep),
    activity,
    gate: (courseId, week, include, overrideBudget) =>
      aiGate({ feature: "weekly_explanation", course: courseId, week, include }, overrideBudget),
    backendExists,
    courses: () => db.courses,
    findCourse,
  });

  // The AI weekly note and "Prepare it on Monday" (weeklyNote.ts).
  const weeklyNotes = createWeeklyNoteMock({
    scenario,
    now,
    respond,
    step: () => sleep(syncStep),
    activity,
    courses: () => db.courses,
    lifecycleOf: (c) => lifecycleOf(c),
    deadlines: noteDeadlines,
    plannedToday: () => {
      const today = (db.studyPlan?.plan.items ?? []).filter((i) => i.date === isoOf(now()));
      return db.courses.filter(
        (c) => !c.course.hidden && today.some((i) => i.course_id === c.course.id),
      );
    },
    nothingToWrite: noteHasNothingToWrite,
    gate: (overrideBudget) => aiGate({ feature: "weekly_note" }, overrideBudget),
    backendExists,
    noteBackend: async () => {
      const status = await ai.aiStatus();
      const choice = status.features.find((f) => f.feature === "weekly_note")?.choice;
      if (!choice) return null;
      return status.backends.find((b) => sameBackend(b.backend, choice.backend))?.kind ?? null;
    },
    keyAsks: async () => {
      const status = await ai.aiStatus();
      return status.backends.some((b) => b.problems.includes("keychain_asks"));
    },
  });

  /**
   * The calendars in force that were copied from another course, by course id, as the id the
   * copy's Undo names one with (`calendar_id`). Not the course's own until it is saved there:
   * another copy, or plain dates, take its place.
   */
  const copiedCalendars = new Map<string, number>();
  /** What each copy replaced, as it was (`copyKey` of its report): what its Undo puts back. */
  const replacedRecords = new Map<string, CourseDatesRecord>();
  let nextCalendarId = 1;

  // Calendar proposals, candidates and syllabus reading (proposals.ts).
  const courseProposals = createProposalsMock({
    db,
    scenario,
    now,
    activity,
    respond,
    findCourse,
    hasCalendar,
    step: () => sleep(syncStep),
    // The AI mock's routing (created below; called later).
    readingBlock: (courseId) => readingBlock(courseId),
    readingModel: async () => {
      const status = await ai.aiStatus();
      const choice = status.features.find((f) => f.feature === "course_calendar")?.choice;
      const backend = choice
        ? status.backends.find((b) => sameBackend(b.backend, choice.backend))
        : undefined;
      if (!choice || !backend) {
        throw new ApiError("blocked", "No model chosen.", { blocked: "no_model_chosen" });
      }
      // Where the run goes, decided first (a server that can't be asked fails the run here),
      // as the facade's reading does; then its blocks (readingGate).
      const onDevice = await ai.modelRunsHere(choice, true);
      // The "ai-errors" endpoint fails every request it gets, a reading's too.
      const failure =
        scenario === "ai-errors"
          ? new ApiError("model", "The provider is limiting requests.", {
              model_error: "rate_limited",
            })
          : null;
      // Asked of a server on this computer: Ollama (the facade asks its list where a model runs).
      const ref = choice.backend;
      const provider =
        ref.kind === "provider"
          ? status.providers.find((p) => p.provider_id === ref.provider_id)
          : undefined;
      const asksServer = provider?.preset === "ollama" && provider.on_device;
      return { backend_label: backend.label, on_device: onDevice, failure, choice, asksServer };
    },
    // The AI mock's estimate for the model the reading started with, as in the facade.
    readingGate: async (courseId, choice, overrideBudget) => {
      const estimate = await estimateFor(
        { feature: "course_calendar", courses: [courseId] },
        choice,
      );
      const block = estimate.would_block ?? null;
      if (block && !(block === "budget_reached" && overrideBudget)) {
        throw new ApiError("blocked", "The AI gate stopped this run.", { blocked: block });
      }
    },
    backendExists,
    applyCalendar: (c, input, origin, aiLabel, doubted) => {
      // Accepted: the course's own calendar, and its dates no longer the copied ones.
      ownCalendars.add(c.course.id);
      copiedCalendars.delete(c.course.id);
      copiedFrom.delete(c.course.id);
      const next = withCourseDates(c.timeline, input, isoOf(now()));
      // What accepting doesn't change, like the facade: the notes' week comes from the
      // materials, the last activity from the course's activity.
      c.timeline = {
        ...next.timeline,
        notes_week: c.timeline.notes_week,
        term: { ...next.timeline.term, anchor_origin: origin, ai_label: aiLabel },
      };
      c.lifecycle = { ...next.lifecycle, last_activity: c.lifecycle.last_activity };
      c.course.term_start = input.first_class ?? c.course.term_start;
      c.course.term_source = "user";
      if (doubted) markInDoubt(c);
    },
  });

  function summary(c: MockCourse): CourseSummary {
    // Like the facade: what is done isn't counted, nor is it the next one.
    const upcoming = deadlinesWithin([c], 21, 0).filter((d) => d.kind !== "class_event" && !d.done);
    const aiMaterials = aiMaterialsState(c.course);
    return {
      course: c.course,
      timeline: timelineOf(c),
      lifecycle: lifecycleOf(c),
      ai_materials: aiMaterials,
      counts: {
        modules: c.modules.length,
        materials: c.materials.length,
        // Like the facade: "readable by your AI app" is 0 unless the AI may read materials.
        indexed_materials: aiMaterials === "readable" ? c.materials.filter(hasText).length : 0,
        upcoming_deadlines: upcoming.length,
      },
      next_deadline: upcoming[0] ?? null,
      source_label: sourceLabel(c.course.source_id),
      last_synced_at: sourceSyncedAt(c.course.source_id),
      deadlines_synced_at: deadlinesSyncedAt(c.course.source_id),
      structure_pending: c.structurePending ?? false,
    };
  }

  function status(): AppStatus {
    const visible = db.courses.filter((c) => !c.course.hidden);
    const materials = db.courses.flatMap((c) => c.materials);
    const indexed = materials.filter(hasText);
    const synced = db.sources
      .map((s) => s.last_synced_at)
      .filter((v): v is string => !!v)
      .sort();
    return {
      version: MOCK_APP_VERSION,
      data_dir: db.dataDir,
      db_path: `${db.dataDir}/pagelamp.db`,
      // The mock's syncs are all full ones.
      deadlines_synced_at: { ...db.deadlinesSyncedAt },
      sources: db.sources,
      counts: {
        courses: visible.length,
        hidden_courses: db.courses.length - visible.length,
        modules: db.courses.reduce((n, c) => n + c.modules.length, 0),
        materials: materials.length,
        indexed_materials: indexed.length,
        chunks: indexed.reduce((n, m) => n + m.chunk_count, 0),
        events: db.courses.reduce((n, c) => n + c.deadlines.length, 0),
        study_plans: db.studyPlan ? 1 : 0,
        removed_courses: courseLifecycle.removedCount(),
      },
      last_synced_at: synced.at(-1) ?? null,
      sync_in_progress: syncing || db.externalSyncRunning,
      auto_sync: autoSync.mode,
      // The mock's backup always goes when asked.
      backup_deletion_failed: false,
      // The mock's feeds are read by this version.
      read_with_older_version: [],
      waits_for_keychain: db.sources.map((s) => s.id).filter((id) => db.keychainAsks?.has(id)),
    };
  }

  function addSource(kind: SourceKind, id: string, label: string, config: Record<string, unknown>) {
    if (db.sources.some((s) => s.id === id)) {
      throw new ApiError("invalid", `${label} is already added`);
    }
    const record: SourceRecord = {
      id,
      kind,
      label,
      config,
      last_synced_at: null,
      last_error: null,
      last_error_kind: null,
    };
    db.sources.push(record);
    return record;
  }

  // Shared by add_canvas_source and update_source_secret: what a real Canvas would say.
  function validateCanvasToken(token: string) {
    const t = token.trim();
    if (t.length < 8)
      throw new ApiError("invalid", "That doesn't look like a Canvas access token.");
    if (/expired|revoked|bad/i.test(t)) {
      throw new ApiError(
        "auth",
        "Canvas rejected this token. It may have expired or been revoked.",
      );
    }
  }

  function validateFeedUrl(feedUrl: string) {
    const url = parseHttpUrl(feedUrl, true);
    if (!url) throw new ApiError("invalid", "Paste the full calendar feed address (https://…).");
    if (url.pathname.includes("404")) {
      throw new ApiError("not_found", "The calendar feed address returned 404 Not Found.");
    }
    if (url.hostname.includes("offline")) {
      throw new ApiError("network", `Couldn't reach ${url.hostname}.`);
    }
  }

  // First-run demo: in the "empty" scenario the first folder/Canvas source to sync "finds" the
  // demo courses, so onboarding → courses can be walked through end to end.
  function seedCoursesOnFirstSync(source: SourceRecord) {
    if (scenario !== "empty" || source.kind === "ical" || db.courses.length > 0) return;
    db.courses = buildMockDb(now(), "demo").courses.map((c) => ({
      ...c,
      course: { ...c.course, source_id: source.id },
      // A folder's files are on this computer: none of them is "not downloaded".
      materials:
        source.kind === "folder"
          ? c.materials.map((m) =>
              m.text_status === "not_downloaded"
                ? { ...m, text_status: "unsupported" as const, download_blocked: null }
                : m,
            )
          : c.materials,
    }));
  }

  /** A sync or a download, listed in activity() while it runs. */
  function runSync(
    sourceIds: string[],
    onEvent: (event: SyncEvent) => void,
    work: { kind: "sync" | "download"; source_id?: string } = { kind: "sync" },
    // A run of one course ("Download this course's files") reads only that course.
    onlyCourse: MockCourse | null = null,
  ): Promise<SourceSyncResult[]> {
    return activity.during(work.kind, { source_id: work.source_id }, () =>
      syncSources(sourceIds, onEvent, onlyCourse),
    );
  }

  async function syncSources(
    sourceIds: string[],
    onEvent: (event: SyncEvent) => void,
    // A run of one course ("Download this course's files") reads only that course: the source's
    // own "last synced" stays where it was, and only that course has a line and warnings.
    onlyCourse: MockCourse | null = null,
  ): Promise<SourceSyncResult[]> {
    const wholeSource = onlyCourse === null;
    if (syncing || db.externalSyncRunning) {
      await sleep(latency);
      throw new ApiError("busy", "Another PageLamp process is already syncing.");
    }
    syncing = true;
    cancelRequested = false;
    const results: SourceSyncResult[] = [];
    try {
      for (const sourceId of sourceIds) {
        const source = findSource(sourceId);
        const startedAt = now().toISOString();
        onEvent({ type: "source_started", source_id: source.id, label: source.label });
        seedCoursesOnFirstSync(source);
        const courses = onlyCourse
          ? [onlyCourse]
          : db.courses.filter((c) => c.course.source_id === source.id);
        const total = Math.max(courses.length, 1) * 3;
        const warnings: string[] = [];
        for (let step = 1; step <= total; step++) {
          await sleep(syncStep);
          if (cancelRequested) {
            // Like the facade: the source isn't recorded as failed.
            const stopped = "The sync was stopped.";
            onEvent({
              type: "source_finished",
              source_id: source.id,
              ok: false,
              error: stopped,
              error_kind: null,
            });
            throw new ApiError("cancelled", stopped);
          }
          onEvent({
            type: "progress",
            source_id: source.id,
            ...stepOf(source, courses[Math.floor((step - 1) / 3)]?.course.code),
            current: step,
            total,
          });
          if (source.kind === "folder" && step === 2) {
            const w = "Skipped 'Week 3 lecture recording.mp4' — video files can't be read.";
            warnings.push(w);
            onEvent({ type: "warning", source_id: source.id, message: w });
          }
        }

        // Failure scenarios stay failed until fixed (token replaced, folder re-added).
        const failure =
          source.last_error_kind === "auth_expired_or_revoked" ||
          source.last_error_kind === "not_found"
            ? { error: source.last_error ?? "Sync failed", kind: source.last_error_kind }
            : null;
        if (failure) {
          onEvent({
            type: "source_finished",
            source_id: source.id,
            ok: false,
            error: failure.error,
            error_kind: failure.kind,
          });
        } else {
          // The student answered the keychain's question for this sync.
          db.keychainAsks?.delete(source.id);
          if (wholeSource) {
            source.last_synced_at = now().toISOString();
            source.last_error = null;
            source.last_error_kind = null;
            // A full sync reads everything: one clock again, and no course is left unread.
            delete db.deadlinesSyncedAt[source.id];
            for (const c of courses) c.structurePending = false;
          }
          onEvent({ type: "source_finished", source_id: source.id, ok: true });
        }
        results.push({
          source_id: source.id,
          label: source.label,
          kind: source.kind,
          ok: !failure,
          error: failure?.error ?? null,
          error_kind: failure?.kind ?? null,
          started_at: startedAt,
          finished_at: now().toISOString(),
          courses: courses.length,
          modules: courses.reduce((n, c) => n + c.modules.length, 0),
          materials: courses.reduce((n, c) => n + c.materials.length, 0),
          files_downloaded: failure ? 0 : 2,
          files_indexed: failure ? 0 : 2,
          events: courses.reduce((n, c) => n + c.deadlines.length, 0),
          warnings,
          // Per-course details come from Canvas only.
          course_summaries: source.kind === "canvas" && !failure ? courses.map(courseSummary) : [],
        });
      }
    } finally {
      syncing = false;
    }
    return results;
  }

  const { estimateFor, readingBlock, ...ai } = createMockAi({
    scenario,
    now,
    activity,
    // The extra delay imitates slow network calls in the demo; tests (latency 0) skip it, so a
    // loaded machine can't push them past their timeouts.
    delay: (extra = 0) => sleep(latency > 0 ? latency + extra : 0),
    stepMs: syncStep,
    courses: () => db.courses,
    findCourse,
    noteHasNothingToWrite,
    planCourses,
    forgetAiRecords: () =>
      courseProposals.forgetAi() +
      explanations.forget() +
      weeklyNotes.forget() +
      studyPlans.forget(),
    cancelReadings: () => courseProposals.cancelAll(),
    stopCourseRuns,
    codexRuns: () =>
      courseProposals.codexReads() ||
      explanations.codexRuns() ||
      weeklyNotes.codexRuns() ||
      studyPlans.codexRuns(),
    hasReadableOutline: (courseId) => courseProposals.hasReadableOutline(courseId),
  });

  /** A course's AI settings changed: its readings and explanations stop (see each mock). */
  function stopCourseRuns(courseId: string, cloudOnly: boolean) {
    courseProposals.stopCourse(courseId, cloudOnly);
    explanations.stopCourse(courseId, cloudOnly);
  }

  /** A material with a local file on this computer (and, to open it, a document type). */
  function localDocument(materialId: string, open: boolean): boolean {
    const m = db.courses.flatMap((c) => c.materials).find((x) => x.id === materialId);
    if (!m || (m.kind !== "file" && m.kind !== "syllabus")) return false;
    if (m.text_status === "not_downloaded") return false;
    return !open || m.text_status !== "unsupported";
  }

  /**
   * The course counts its weeks from a calendar in force, like the facade's: one saved with the
   * dates form v2, one accepted here, one the scenario starts with (accepted, fresh or stale),
   * or one copied from another course.
   */
  function hasCalendar(c: MockCourse): boolean {
    const status = c.timeline.calendar;
    return (
      ownCalendars.has(c.course.id) ||
      copiedCalendars.has(c.course.id) ||
      status === "accepted" ||
      status === "accepted_stale"
    );
  }

  /** That calendar is the course's own, not a copied one: a copy leaves the course alone. */
  function hasOwnCalendar(c: MockCourse): boolean {
    return hasCalendar(c) && !copiedCalendars.has(c.course.id);
  }

  /**
   * The student's term dates for a course, as set_course_term writes them: with a calendar of
   * its own only the dates change (the calendar still counts the weeks, like the facade); else
   * the timeline follows them, in place of a copied calendar too.
   */
  function setTermDates(c: MockCourse, start: string | null, end: string | null) {
    if (!hasOwnCalendar(c)) {
      copiedCalendars.delete(c.course.id);
      setStudentTerm(c, start, end);
      return;
    }
    c.timeline = {
      ...c.timeline,
      term: {
        ...c.timeline.term,
        student_start: start,
        student_end: end,
        student_dates_confirmed: true,
      },
    };
  }

  /** Puts `dates` in force as the course's calendar (the dates form v2, and a copy). */
  function setCalendar(c: MockCourse, dates: CourseDatesInput) {
    const next = withCourseDates(c.timeline, dates, isoOf(now()));
    c.course.term_start = dates.first_class ?? c.synced.termStart;
    c.course.term_end =
      dates.exams_end ?? dates.second_segment?.last_class ?? dates.last_class ?? c.synced.termEnd;
    c.course.term_source = "user";
    // What saving dates doesn't change, like the facade (and applyCalendar): the notes' week
    // comes from the materials, the last activity from the course's activity.
    c.timeline = { ...next.timeline, notes_week: c.timeline.notes_week };
    c.lifecycle = { ...next.lifecycle, last_activity: c.lifecycle.last_activity };
  }

  /**
   * What a copy gives the other courses of the calendar in force, like the facade: its parts
   * with their week numbers, its breaks and its exams. Never a break's name: it can be that
   * course's material text, whoever saved the calendar last.
   */
  function copiedDates(c: MockCourse): CourseDatesInput {
    const { teaching, breaks, exams_end } = c.timeline.term;
    return calendarToInput({
      segments: teaching,
      breaks: breaks.map((b) => ({ ...b, label: "" })),
      exam_period: exams_end ? { start: exams_end, end: exams_end } : null,
      final_exam_on: null,
      weeks: [],
    });
  }

  /**
   * PageLamp doubts the calendar in force (its materials disagree, don't show all of it, or
   * changed since), so it counts weeks at Medium, and a copy of it does too: like the facade.
   */
  function inDoubt(c: MockCourse): boolean {
    return hasCalendar(c) && c.timeline.term.anchor_confidence !== "high";
  }

  /** The calendar just put in force here counts weeks at Medium, until it is saved here. */
  function markInDoubt(c: MockCourse) {
    const { timeline } = c;
    c.timeline = {
      ...timeline,
      term: { ...timeline.term, anchor_confidence: "medium" },
      confidence: timeline.confidence === "high" ? "medium" : timeline.confidence,
      phase_confidence: timeline.phase_confidence === "high" ? "medium" : timeline.phase_confidence,
    };
  }

  /** Whether the course still holds what a copy gave it: an Undo touches it only then. */
  function holdsCopy(c: MockCourse, given: ReplacedDates["given"]): boolean {
    const id = c.course.id;
    if (!given) return false;
    if (given.calendar_id != null) return copiedCalendars.get(id) === given.calendar_id;
    const own = ownDates(c);
    return (
      !hasCalendar(c) &&
      copiedFrom.get(id) === given.from &&
      own.start === (given.start ?? null) &&
      own.end === (given.end ?? null)
    );
  }

  /** A course's dates as they are, to put back exactly. */
  function datesRecord(c: MockCourse): CourseDatesRecord {
    const { term_start, term_end, term_source } = c.course;
    return {
      timeline: c.timeline,
      lifecycle: c.lifecycle,
      term: { term_start, term_end, term_source },
    };
  }

  /** The course's dates came from `fromId`: remembered, and said in its evidence. */
  function markCopied(c: MockCourse, fromId: string) {
    copiedFrom.set(c.course.id, fromId);
    const from = db.courses.find((o) => o.course.id === fromId);
    c.timeline = {
      ...c.timeline,
      evidence_items: [
        from
          ? ev("dates_copied_from", { course: from.course.code ?? from.course.name })
          : ev("dates_copied_from"),
        ...c.timeline.evidence_items.filter((item) => item.code !== "dates_copied_from"),
      ],
    };
  }

  /** The student's dates for a course, as the dates form saves them (null, null: clear them). */
  function setStudentTerm(c: MockCourse, start: string | null, end: string | null) {
    if (start === null && end === null) {
      clearStudentDates(c);
      return;
    }
    // From what the source reported: nothing of the dates (or the copied calendar) these replace.
    clearStudentDates(c);
    // COALESCE(user, synced), per field; the student's end is the last day of classes.
    c.course.term_start = start ?? c.synced.termStart;
    c.course.term_end = end ?? c.synced.termEnd;
    c.course.term_source = "user";
    const next = withStudentDates(c.timeline, start, end, isoOf(now()));
    c.timeline = next.timeline;
    c.lifecycle = next.lifecycle;
  }

  /** The dates set here start in a later week than week 1: they are for this course alone. */
  function startsLate(c: MockCourse): boolean {
    const [first] = c.timeline.term.teaching;
    const own = hasCalendar(c) || ownDates(c).start !== null;
    return own && (first?.first_week_number ?? 1) > 1;
  }

  /** The dates the student set in a course (also ones kept from version 0.1). */
  function ownDates(c: MockCourse): { start: string | null; end: string | null } {
    return {
      start: c.timeline.term.student_start ?? null,
      end: c.timeline.term.student_end ?? null,
    };
  }

  /** The student's dates cleared: back to what the source reported (like the facade). */
  function clearStudentDates(c: MockCourse) {
    c.course.term_start = c.synced.termStart;
    c.course.term_end = c.synced.termEnd;
    c.course.term_source = c.synced.termStart || c.synced.termEnd ? "synced" : "none";
    const synced = withoutStudentDates(c.synced.timeline, c.synced.lifecycle);
    c.timeline = synced.timeline;
    c.lifecycle = synced.lifecycle;
  }

  return {
    ...ai,
    ...courseLifecycle.api,
    ...courseProposals.api,
    // One Stop for every run: a syllabus reading, a study plan, an explanation or a note.
    cancelGeneration: async (generationId) => {
      studyPlans.cancel(generationId);
      explanations.cancel(generationId);
      weeklyNotes.cancel(generationId);
      await courseProposals.api.cancelGeneration(generationId);
    },
    writeWeeklyNote: weeklyNotes.writeWeeklyNote,
    weeklyNotes: weeklyNotes.weeklyNotes,
    deleteWeeklyNote: weeklyNotes.deleteWeeklyNote,
    weeklyNoteSettings: weeklyNotes.weeklyNoteSettings,
    setPrepareWeeklyNoteOnMonday: weeklyNotes.setPrepareWeeklyNoteOnMonday,
    explainWeek: explanations.explainWeek,
    explanationMaterials: explanations.explanationMaterials,
    savedExplanations: explanations.savedExplanations,
    deleteExplanation: explanations.deleteExplanation,
    aiOutputLanguage: explanations.aiOutputLanguage,
    setAiOutputLanguage: explanations.setAiOutputLanguage,
    generateStudyPlan: studyPlans.generateStudyPlan,
    planLimits: studyPlans.planLimits,
    acceptStudyPlan: studyPlans.acceptStudyPlan,
    setStudyPlanItemDone: studyPlans.setStudyPlanItemDone,
    ...remindersApi,

    downloadMaterialFiles: async (courseId, materialIds, onEvent) => {
      const c = findCourse(courseId);
      const source = findSource(c.course.source_id);
      if (source.kind !== "canvas") {
        await sleep(latency);
        throw new ApiError("invalid", "Only Canvas courses have files to download.");
      }
      const [result] = await runSync(
        [source.id],
        onEvent,
        { kind: "download", source_id: source.id },
        c,
      );
      if (!result) throw new ApiError("internal", "Sync produced no result");
      // Like the facade: a source that fails isn't an error of the call.
      if (!result.ok) return clone(result);
      let downloaded = 0;
      for (const m of c.materials) {
        if (!materialIds.includes(m.id) || m.text_status !== "not_downloaded") continue;
        m.text_status = "ok";
        m.chunk_count = 6;
        downloaded += 1;
      }
      return clone({ ...result, files_downloaded: downloaded, files_indexed: downloaded });
    },
    status: () => respond(status),
    activity: () =>
      respond(() => ({
        items: activity.items(),
        other_process_syncing: db.externalSyncRunning && !syncing,
      })),
    listSources: () => respond(() => db.sources),

    addCanvasSource: async (baseUrl, token) => {
      await sleep(latency + 500);
      const url = canvasAddress(baseUrl);
      if (url.hostname.includes("offline")) {
        throw new ApiError("network", `Couldn't reach ${url.hostname}.`);
      }
      validateCanvasToken(token);
      return clone(
        addSource("canvas", `canvas:${url.hostname}`, url.hostname, {
          base_url: url.origin,
          account_name: "Demo Student",
        }),
      );
    },

    addFolderSource: async (path, termStart, label) => {
      await sleep(latency);
      const p = path.trim();
      if (!p) throw new ApiError("invalid", "Choose a folder first.");
      if (p.includes("missing")) throw new ApiError("not_found", `Folder ${p} was not found.`);
      if (termStart && !/^\d{4}-\d{2}-\d{2}$/.test(termStart)) {
        throw new ApiError("invalid", "Term start must be a date like 2026-09-08.");
      }
      const name = label?.trim() || p.split("/").filter(Boolean).at(-1) || p;
      return clone(
        addSource("folder", `folder:mock-${nextId++}`, name, {
          path: p,
          ...(termStart ? { term_start: termStart } : {}),
        }),
      );
    },

    addIcalSource: async (feedUrl, label) => {
      await sleep(latency + 500);
      validateFeedUrl(feedUrl);
      return clone(
        addSource("ical", `ical:mock-${nextId++}`, label?.trim() || "Calendar feed", {}),
      );
    },

    updateSourceSecret: async (sourceId, secret) => {
      await sleep(latency + 500);
      const source = findSource(sourceId);
      if (source.kind === "canvas") validateCanvasToken(secret);
      else if (source.kind === "ical") validateFeedUrl(secret);
      else throw new ApiError("invalid", "Folder sources have no secret.");
      db.keychainAsks?.delete(sourceId);
      source.last_error = null;
      source.last_error_kind = null;
      return clone(source);
    },

    sourceRemovalPreview: async (sourceId) => {
      await sleep(latency);
      const folders = downloadFolders(findSource(sourceId));
      const files = folders.reduce((n, folder) => n + folder.files, 0);
      return {
        downloaded_files: files,
        downloaded_bytes: files * DOWNLOAD_BYTES,
        uncounted_folders: [],
        shared_folders: [],
        linked_folders: [],
      };
    },

    removeSource: async (sourceId) => {
      await sleep(latency);
      const folders = downloadFolders(findSource(sourceId));
      db.sources = db.sources.filter((s) => s.id !== sourceId);
      db.courses = db.courses.filter((c) => c.course.source_id !== sourceId);
      courseLifecycle.forgetSource(sourceId);
      return {
        folders: folders.map(({ name }) => ({ name, outcome: "in_trash" as const, path: null })),
        secret_left: false,
        backup_left: false,
      };
    },

    cancelSync: async () => {
      if (syncing) cancelRequested = true;
    },

    syncAll: async (req: SyncRequest, onEvent) => {
      const startedAt = now().toISOString();
      if (req.automatic) {
        // Not due any more (the student or another window got there first): nothing happens.
        if (!syncDue()[req.automatic]) {
          return { started_at: startedAt, finished_at: startedAt, ok: true, results: [] };
        }
        // The attempt counts before it runs: one that is stopped or refused waits an hour.
        autoSync.retryAt = now().getTime() + 60 * 60 * 1000;
        // Only the sources that are due. From the timer, Canvas is only read lightly;
        // everything else syncs in full.
        const asks = (s: SourceRecord) => db.keychainAsks?.has(s.id) ?? false;
        const due = dueSources(req.automatic).filter((s) => !asks(s));
        const light = req.automatic === "unattended" ? due.filter((s) => s.kind === "canvas") : [];
        const tried = [
          // Nobody is asked for a run they didn't start: such a source goes on waiting.
          ...dueSources(req.automatic)
            .filter(asks)
            .map((s) => leftOut(s, onEvent)),
          ...(await runSync(
            due.filter((s) => !light.includes(s)).map((s) => s.id),
            onEvent,
          )),
          ...light.map((s) => lightSync(s, onEvent)),
        ];
        if (tried.every((r) => r.ok)) autoSync.retryAt = 0;
        const summary: SyncSummary = {
          started_at: startedAt,
          finished_at: now().toISOString(),
          ok: tried.every((r) => r.ok),
          results: tried,
        };
        return clone(summary);
      }
      const results = await runSync(
        db.sources.map((s) => s.id),
        onEvent,
      );
      const out: SyncSummary = {
        started_at: startedAt,
        finished_at: now().toISOString(),
        ok: results.every((r) => r.ok),
        results,
      };
      return clone(out);
    },

    syncSource: async (sourceId, _req, onEvent) => {
      findSource(sourceId);
      const [result] = await runSync([sourceId], onEvent, { kind: "sync", source_id: sourceId });
      if (!result) throw new ApiError("internal", "Sync produced no result");
      return clone(result);
    },

    downloadCourseFiles: async (courseId, onEvent) => {
      const c = findCourse(courseId);
      const source = findSource(c.course.source_id);
      if (source.kind !== "canvas") {
        await sleep(latency);
        throw new ApiError(
          "invalid",
          "Only Canvas courses have files to download; folder courses are always indexed.",
        );
      }
      // Only this course is read: the source's own "last synced" stays where it was.
      const [result] = await runSync(
        [source.id],
        onEvent,
        { kind: "download", source_id: source.id },
        c,
      );
      if (!result) throw new ApiError("internal", "Sync produced no result");
      let downloaded = 0;
      const warnings = [...result.warnings];
      if (result.ok) {
        for (const m of c.materials) {
          if (m.kind !== "file" || m.text_status !== "not_downloaded") continue;
          if (m.download_blocked) {
            // Like the backend: skipped, and only explained in the run's warnings.
            warnings.push(
              m.download_blocked === "locked"
                ? `${c.course.code}: ${m.title} skipped (locked in Canvas)`
                : `${c.course.code}: ${m.title} skipped (larger than the download limit)`,
            );
            continue;
          }
          m.text_status = "ok";
          m.chunk_count = 6;
          downloaded += 1;
        }
      }
      return clone({
        ...result,
        files_downloaded: downloaded,
        files_indexed: downloaded,
        warnings,
      });
    },

    listCourses: () => respond(() => db.courses.map(summary)),

    courseOverview: (courseId) =>
      respond(() => {
        const c = findCourse(courseId);
        const t = now().getTime();
        const recent = (m: { published_at?: string | null }) =>
          !!m.published_at && Date.parse(m.published_at) >= t - 14 * DAY;
        const timeline = timelineOf(c);
        return {
          course: c.course,
          timeline,
          lifecycle: lifecycleOf(c),
          current_modules: c.modules.filter((m) => timeline.current_module_ids.includes(m.id)),
          recent_materials: c.materials
            .filter(recent)
            .sort((a, b) => Date.parse(b.published_at ?? "") - Date.parse(a.published_at ?? "")),
          upcoming_deadlines: deadlinesWithin([c], 21, 0),
          recent_announcements: c.announcements.filter(recent),
          source_label: sourceLabel(c.course.source_id),
          last_synced_at: sourceSyncedAt(c.course.source_id),
          deadlines_synced_at: deadlinesSyncedAt(c.course.source_id),
          structure_pending: c.structurePending ?? false,
          // Null until a full sync has recorded what it read (the facade's `coverage` contract).
          coverage: coverageView(c),
          ai_materials: aiMaterialsState(c.course),
          // Like the backend: what a course-wide download would fetch (all weeks).
          downloadable_files: c.materials.filter(
            (m) => m.kind === "file" && m.text_status === "not_downloaded" && !m.download_blocked,
          ).length,
        };
      }),

    weekMaterials: (courseId, week) =>
      respond(() => {
        const c = findCourse(courseId);
        const timeline = timelineOf(c);
        const shown = week ?? timeline.default_week ?? timeline.current_week ?? null;
        if (shown === null) {
          const t = now().getTime();
          return {
            course: c.course,
            week: null,
            requested_week: week ?? null,
            ai_materials: aiMaterialsState(c.course),
            available_weeks: availableWeeks(c),
            timeline,
            modules: [],
            materials: c.materials.filter(
              (m) => !!m.published_at && Date.parse(m.published_at) >= t - 14 * DAY,
            ),
            // A course outside the week views has no current week to be unknown.
            ...(inWeekViews(c)
              ? {
                  note: "Current week unknown — showing materials of the last 14 days.",
                  note_kind: "current_week_unknown" as const,
                }
              : {
                  note: "The course is over, inactive or hasn't started, so it has no current week; showing materials published in the last 14 days.",
                  note_kind: "outside_term" as const,
                }),
          };
        }
        return {
          course: c.course,
          week: shown,
          requested_week: week ?? null,
          ai_materials: aiMaterialsState(c.course),
          available_weeks: availableWeeks(c),
          timeline,
          modules: c.modules.filter((m) => m.week_hint === shown),
          materials: c.materials.filter((m) => m.week_hint === shown),
          ...(c.materials.some((m) => m.week_hint === shown)
            ? { note: null, note_kind: null }
            : {
                note: `No modules or materials for week ${shown}.`,
                note_kind: "no_materials_this_week" as const,
              }),
        };
      }),

    listDeadlines: (courseId, daysAhead, daysBack) =>
      respond(() => {
        const courses = courseId
          ? [findCourse(courseId)]
          : db.courses.filter((c) => !c.course.hidden);
        return deadlinesWithin(courses, daysAhead, daysBack);
      }),

    // Like the facade: a tick that says what the course's site says only follows the site again.
    // (A removed course is out of `db.courses`, so its deadlines are not found.)
    setDeadlineDone: (eventId, done) =>
      respond(() => {
        const deadline = db.courses.flatMap((c) => c.deadlines).find((d) => d.id === eventId);
        if (!deadline) throw new ApiError("not_found", `No deadline with id ${eventId}`);
        if (!DONE_KINDS.includes(deadline.kind)) {
          throw new ApiError(
            "invalid",
            `'${deadline.title}' is no deadline: only work that is due, an exam or a to-do can be marked done`,
          );
        }
        if (!doneInSource.has(eventId)) {
          const site = deadline.done && deadline.done.by !== "student" ? deadline.done : null;
          doneInSource.set(eventId, site);
        }
        const site = doneInSource.get(eventId) ?? null;
        deadline.done =
          done === (site !== null)
            ? site
            : done
              ? { by: "student", at: now().toISOString() }
              : null;
        return deadline;
      }),

    examsAhead: (withinDays) => respond(() => examsWithin(withinDays)),

    // As if the student chose a file in the save dialog. (The facade starts at the start of
    // today, the mock now.)
    exportCalendarIcs: (options) =>
      respond(() => {
        const visible = db.courses.filter((c) => !c.course.hidden);
        const today = isoOf(now());
        const leftOut = new Set([
          ...db.courses.filter((c) => c.course.hidden).map((c) => c.course.id),
          ...courseLifecycle.removedIds(),
        ]);
        const courseOf = (ref: string) =>
          db.courses.find((c) => c.course.id === ref || c.course.code === ref)?.course;
        const tasks = (db.studyPlan?.plan.items ?? [])
          .filter((item) => item.date >= today)
          .filter((item) => {
            const id = item.course_id == null ? null : (courseOf(item.course_id)?.id ?? null);
            return id === null || !leftOut.has(id);
          })
          .map((item) => ({
            item,
            code:
              item.course_id == null
                ? null
                : (courseOf(item.course_id)?.code ?? item.course_id.trim()) || null,
          }));
        return calendarExportOf(
          {
            deadlines: deadlinesWithin(visible, 3650, 0).filter((d) => DONE_KINDS.includes(d.kind)),
            feedSources: new Set(db.sources.filter((s) => s.kind === "ical").map((s) => s.id)),
            exams: examsWithin(Number.MAX_SAFE_INTEGER),
            tasks,
          },
          options,
        );
      }),

    search: (query, courseId, limit) =>
      respond(() => {
        const q = query.trim().toLowerCase();
        if (!q) return [];
        const courses = courseId ? [findCourse(courseId)] : db.courses;
        return courses
          .flatMap((c) =>
            c.materials
              .filter((m) => m.text_status === "ok" && m.title.toLowerCase().includes(q))
              .map((m, i) => ({
                material_id: m.id,
                material_title: m.title,
                course_id: c.course.id,
                course_code: c.course.code ?? null,
                chunk_ord: 0,
                locator: "p. 1",
                snippet: `…«${query.trim()}» appears in ${m.title}…`,
                url: m.url ?? null,
                week_hint: m.week_hint ?? null,
                score: -1 - i,
              })),
          )
          .slice(0, limit);
      }),

    latestStudyPlan: () => respond(() => db.studyPlan),

    setCoursePolicy: async (courseId, policy, note) => {
      await sleep(latency);
      const c = findCourse(courseId);
      c.course.ai_policy = policy;
      c.course.ai_policy_note = note?.trim() ? note.trim() : null;
      // Like the facade: "No AI" stops the course's readings, wherever they go.
      if (policy === "prohibited") stopCourseRuns(courseId, false);
    },

    setCourseTerm: async (courseId, start, end) => {
      await sleep(latency);
      const isDate = (v: string | null) => v === null || /^\d{4}-\d{2}-\d{2}$/.test(v);
      if (!isDate(start) || !isDate(end))
        throw new ApiError("invalid", "Use dates like 2026-09-08.");
      if (start && end && end < start) {
        throw new ApiError("invalid", "The term can't end before it starts.");
      }
      setTermDates(findCourse(courseId), start, end);
      // The student's own dates now: no longer the ones copied from another course.
      copiedFrom.delete(courseId);
    },

    sessionCourses: async (courseId) => {
      await sleep(latency);
      const c = findCourse(courseId);
      const key = sessionKey(c.course.code ?? null);
      // Like the facade: a calendar without a first day of classes counts no weeks to copy.
      const copy_refused = hasCalendar(c) && c.timeline.term.teaching.length === 0;
      const starts_late = startsLate(c);
      const copy_in_doubt = !copy_refused && inDoubt(c);
      const copy = { copy_refused, starts_late, copy_in_doubt };
      if (!key) return { session: null, campus: null, courses: [], ...copy };
      const courses = db.courses
        .filter((o) => o !== c && sessionKey(o.course.code ?? null)?.id === key.id)
        .map((o) => {
          const own = ownDates(o);
          return {
            course_id: o.course.id,
            name: o.course.name,
            code: o.course.code ?? null,
            hidden: o.course.hidden,
            own_dates: own.start !== null || own.end !== null,
            student_start: own.start,
            student_end: own.end,
            own_calendar: hasOwnCalendar(o),
            week_one_monday: o.timeline.term.week_one_monday ?? null,
            anchor: o.timeline.term.anchor,
          };
        });
      return { session: key.session, campus: key.campus, courses, ...copy };
    },

    applyCourseDatesTo: async (from, to) => {
      await sleep(latency);
      const source = findCourse(from);
      const key = sessionKey(source.course.code ?? null);
      // With a calendar in force, that calendar, whole; else the student's two dates.
      const calendar = hasCalendar(source) ? copiedDates(source) : null;
      if (calendar && !calendar.first_class) throw new ApiError("invalid", COPY_REFUSED);
      // A doubt about that calendar goes along.
      const doubtful = inDoubt(source);
      const dates = ownDates(source);
      // Dates from version 0.1 the student never confirmed aren't given on (like the facade);
      // a calendar accepted or saved is the student's own.
      const unconfirmed = !calendar && !source.timeline.term.student_dates_confirmed;
      const late = startsLate(source);
      const report: ApplyDatesReport = { applied: [], skipped: [], replaced: [] };
      // A course asked for twice is given the dates once.
      for (const courseId of [...new Set(to)]) {
        const target = db.courses.find((c) => c.course.id === courseId);
        const reason = !target
          ? "unknown_course"
          : target === source
            ? "from_course"
            : !key || sessionKey(target.course.code ?? null)?.id !== key.id
              ? "not_same_session"
              : !calendar && dates.start === null && dates.end === null
                ? "no_dates"
                : late
                  ? "starts_late"
                  : unconfirmed
                    ? "dates_not_confirmed"
                    : hasOwnCalendar(target)
                      ? "own_calendar"
                      : null;
        if (reason || !target) {
          report.skipped.push({ course_id: courseId, reason: reason ?? "unknown_course" });
          continue;
        }
        // They become that course's own dates, as if the student had typed them there. What it
        // had is kept for Undo, exactly (dates from version 0.1 stay unconfirmed, an earlier
        // copy's calendar comes back by its id), and so is what it got: an Undo is for that.
        const before = ownDates(target);
        const calendarId = calendar ? nextCalendarId++ : null;
        const entry: ReplacedDates = {
          course_id: courseId,
          start: before.start,
          end: before.end,
          legacy: !target.timeline.term.student_dates_confirmed,
          copied_from: copiedFrom.get(courseId) ?? null,
          calendar_id: copiedCalendars.get(courseId) ?? null,
          given: {
            from: source.course.id,
            start: calendar ? null : dates.start,
            end: calendar ? null : dates.end,
            calendar_id: calendarId,
          },
        };
        replacedRecords.set(copyKey(entry), datesRecord(target));
        report.replaced.push(entry);
        copiedCalendars.delete(courseId);
        if (calendar && calendarId !== null) {
          setCalendar(target, calendar);
          if (doubtful) markInDoubt(target);
          copiedCalendars.set(courseId, calendarId);
        } else setStudentTerm(target, dates.start, dates.end);
        markCopied(target, source.course.id);
        report.applied.push(courseId);
      }
      return report;
    },

    restoreCourseDates: async (replaced) => {
      await sleep(latency);
      // From what the apply reported, like the facade: only a course that still holds that very
      // copy is put back. One removed since, or whose dates changed since, is left alone, and so
      // is one whose earlier calendar is no longer kept.
      const restored: string[] = [];
      for (const r of replaced) {
        const c = db.courses.find((course) => course.course.id === r.course_id);
        if (!c || !holdsCopy(c, r.given)) continue;
        const calendarId = r.calendar_id ?? null;
        const record = replacedRecords.get(copyKey(r));
        if (calendarId !== null && !record) continue;
        replacedRecords.delete(copyKey(r));
        copiedCalendars.delete(r.course_id);
        if (calendarId !== null) copiedCalendars.set(r.course_id, calendarId);
        if (record) {
          c.timeline = record.timeline;
          c.lifecycle = record.lifecycle;
          Object.assign(c.course, record.term);
        } else {
          // No record of it: from the dates alone, as the facade's report has them.
          setStudentTerm(c, r.start ?? null, r.end ?? null);
          if (r.legacy && (r.start || r.end)) {
            // Dates kept from version 0.1, still for the student to check. Their anchor says so
            // only with a start: a last day alone is no anchor of its own (like the facade).
            const term = { ...c.timeline.term, student_dates_confirmed: false };
            if (r.start) term.anchor_origin = "legacy";
            c.timeline = { ...c.timeline, term };
          }
        }
        // An earlier copy's mark comes back with its dates.
        if (r.copied_from) markCopied(c, r.copied_from);
        else copiedFrom.delete(r.course_id);
        restored.push(r.course_id);
      }
      return restored;
    },

    setCourseHidden: async (courseId, hidden) => {
      await sleep(latency);
      findCourse(courseId).course.hidden = hidden;
      if (hidden) stopCourseRuns(courseId, false);
    },

    keepCourseCurrent: async (courseId, until) => {
      await sleep(latency);
      const c = findCourse(courseId);
      const today = isoOf(now());
      if (until !== null && (!/^\d{4}-\d{2}-\d{2}$/.test(until) || until < today)) {
        throw new ApiError("invalid", "Pick a date from today on.");
      }
      c.keptCurrentUntil = until ?? defaultKeepUntil(c.timeline, today);
    },

    clearKeepCourseCurrent: async (courseId) => {
      await sleep(latency);
      findCourse(courseId).keptCurrentUntil = null;
    },

    confirmCourseDates: async (courseId) => {
      await sleep(latency);
      const c = findCourse(courseId);
      const { term } = c.timeline;
      if (!term.student_dates_confirmed) {
        const origin = term.anchor_origin === "legacy" ? "user" : term.anchor_origin;
        c.timeline = {
          ...c.timeline,
          term: { ...term, student_dates_confirmed: true, anchor_origin: origin },
        };
      }
    },

    setCourseDates: async (courseId, dates) => {
      await sleep(latency);
      const c = findCourse(courseId);
      // Saved or cleared, the course's dates are its own, no longer the copied ones (like the
      // facade, with the write: dates refused below keep the mark).
      if (dates === null) {
        copiedFrom.delete(courseId);
        ownCalendars.delete(courseId);
        copiedCalendars.delete(courseId);
        clearStudentDates(c);
        courseProposals.saveOwn(c, null);
        return courseProposals.api.courseCalendar(courseId);
      }
      dates = orFinalExam(dates, c.timeline.term.final_exam_on);
      const problem = datesProblem(dates);
      if (problem) throw new ApiError("invalid", problem);
      copiedFrom.delete(courseId);
      copiedCalendars.delete(courseId);
      ownCalendars.add(courseId);
      setCalendar(c, dates);
      courseProposals.saveOwn(c, dates);
      return courseProposals.api.courseCalendar(courseId);
    },

    setCourseAiAccess: async (courseId, allowed) => {
      await sleep(latency);
      findCourse(courseId).course.ai_access = allowed;
      if (!allowed) stopCourseRuns(courseId, false);
    },

    mcpClientConfigs: () => respond(() => mcpClientConfigs(MOCK_BINARY_PATH)),

    updatePrefs: () => respond(() => ({ ...updates.prefs })),
    effectiveUpdateChannel: () => respond(effectiveChannel),
    setUpdatePrefs: (prefs) =>
      respond(() => {
        updates.prefs = { auto_check: prefs.auto_check, channel: prefs.channel ?? null };
      }),
    syncPrefs: (): Promise<SyncPrefs> => respond(() => ({ auto_sync: autoSync.mode })),
    setSyncPrefs: (prefs) =>
      respond(() => {
        autoSync.mode = prefs.auto_sync ?? "twice_daily";
      }),
    startupTasks: async () => {
      // Monday's note (weeklyNote.ts): asks who runs the note's model, so it's read first.
      const prepareWeeklyNote = await weeklyNotes.prepareNow();
      return respond(() => {
        const last = updates.lastCheck ? Date.parse(updates.lastCheck.at) : null;
        return {
          prepare_weekly_note: prepareWeeklyNote,
          whats_new: updates.whatsNewSeen ? null : whatsNewSince(upgradedFrom, MOCK_APP_VERSION),
          update_check_due:
            updates.prefs.auto_check &&
            updates.disclosureSeen &&
            updates.whatsNewSeen &&
            (last === null || last <= now().getTime() - DAY),
          // The facade's launch.updated_from, which also gives What's new its `since`.
          updated_from: upgradedFrom ?? (scenario === "updated" ? MOCK_PREVIOUS_VERSION : null),
          // What came due since the last launch (reminders-due); the purge: none in the mock yet.
          due_reminders: dueReminders(),
          purge_due: false,
          removed_files_waiting: 0,
          // The same offers as the Courses page's card, "Not now" applied (proposals.ts).
          calendar_offers: courseProposals.offersNow().slice(0, STARTUP_LIST_MAX),
          calendar_offers_total: courseProposals.offersNow().length,
          removal_suggestions: [],
          removal_suggestions_total: 0,
          sync_due: syncDue(),
        };
      });
    },
    acknowledgeWhatsNew: () =>
      respond(() => {
        updates.whatsNewSeen = true;
        updates.disclosureSeen = true;
      }),
    acknowledgeUpdateDisclosure: () =>
      respond(() => {
        updates.disclosureSeen = true;
      }),
    lastUpdateCheck: () => respond(() => updates.lastCheck),

    diagnosticReport: () => respond(() => diagnosticReport(status(), db.lastCrash, now())),
    doctor: () =>
      respond(() => {
        const s = status();
        const blocked = scenario === "worker-blocked";
        return {
          version: s.version,
          os: "macos",
          arch: "aarch64",
          data_dir: "~/Library/Application Support/dev.PageLamp.PageLamp",
          logs_dir: "~/Library/Application Support/dev.PageLamp.PageLamp/logs",
          schema_version: 3,
          database_error: null,
          keychain_available: true,
          keychain_error: null,
          sources: s.sources.map((source) => ({
            kind: source.kind,
            ok: !source.last_error_kind,
            last_synced_at: source.last_synced_at ?? null,
            last_error_kind: source.last_error_kind ?? null,
          })),
          courses: s.counts.courses,
          hidden_courses: s.counts.hidden_courses,
          materials: s.counts.materials,
          events: s.counts.events,
          mcp_clients: { claude_desktop: true, claude_code: false, codex: false },
          last_crash: db.lastCrash,
          extract_worker: blocked
            ? { status: "spawn_failed" as const, spawn_ms: null }
            : { status: "ok" as const, spawn_ms: 24 },
          unreadable_files: blocked
            ? [
                { kind: "spawn_failed" as const, count: 3 },
                { kind: "timed_out" as const, count: 1 },
              ]
            : [],
          enrollment_window_terms: 0,
          removals_waiting: 0,
        };
      }),
    lastCrash: () => respond(() => db.lastCrash),
    clearLastCrash: () =>
      respond(() => {
        db.lastCrash = null;
      }),

    pickFolder: () => respond("/Users/demo/Documents/Courses"),
    openExternal: async () => {
      // Mock mode never leaves the page: demo links point at *.demo.test.
    },
    revealDataDir: async () => {},
    // Like material_local_file: a downloaded document of a file material (never a page or link).
    openMaterial: async (materialId) => {
      await sleep(latency);
      return localDocument(materialId, true);
    },
    revealMaterial: async (materialId) => {
      await sleep(latency);
      return localDocument(materialId, false);
    },
    onStartupCheck: (onCheck) => {
      const handler = () => onCheck();
      window.addEventListener(MOCK_STARTUP_CHECK_EVENT, handler);
      return () => window.removeEventListener(MOCK_STARTUP_CHECK_EVENT, handler);
    },
    onWindowFocus: (onFocus) => {
      // The browser tab's focus stands in for the desktop window's.
      const handler = () => onFocus();
      window.addEventListener("focus", handler);
      return () => window.removeEventListener("focus", handler);
    },
    onWindowBlur,
    // A test can only dispatch events of its own, so those count here.
    onStudentInput: (onInput, onRelease) =>
      listenForStudentInput(onInput, false, onRelease, onWindowBlur),
    startedHidden: () => options.startedHidden ?? false,
    firstPageLoad: async () => !(options.reloaded ?? false),
    pageLoadedAt: () => loadedAt,
    pageLoadedSteady: () => loadedSteady,
    revealLogsDir: async () => {},
    updaterStatus: () =>
      respond(() => ({
        current_version: MOCK_APP_VERSION,
        install: scenario === "deb" ? ("download_only" as const) : ("in_app" as const),
        platform: scenario === "deb" ? ("linux" as const) : ("macos" as const),
      })),
    checkForUpdate: async () => {
      await sleep(latency + 300);
      const at = now().toISOString();
      const channel = effectiveChannel();
      // Stable has no release yet: every release so far is a test version, like this mock's.
      if (channel === "stable") {
        updates.lastCheck = { at, channel, outcome: { kind: "error", code: "manifest" } };
        throw new ApiError("not_found", "Could not fetch a valid release JSON from the remote");
      }
      if (offersUpdate) {
        updates.lastCheck = {
          at,
          channel,
          outcome: { kind: "available", version: MOCK_UPDATE_VERSION },
        };
        return clone(mockUpdate());
      }
      updates.lastCheck = { at, channel, outcome: { kind: "up_to_date" } };
      return null;
    },
    installUpdate: async (onEvent) => {
      await sleep(latency);
      if (scenario === "deb") {
        throw new ApiError("invalid", "This install updates by downloading the new package.");
      }
      if (!offersUpdate) throw new ApiError("not_found", "No update to install.");
      const total = 14_500_000;
      onEvent({ type: "download_started", total_bytes: total });
      for (const part of [0.25, 0.5, 0.75, 1]) {
        await sleep(syncStep);
        onEvent({
          type: "progress",
          downloaded_bytes: Math.round(total * part),
          total_bytes: total,
        });
      }
      onEvent({ type: "installing" });
      await sleep(syncStep);
      // The real app restarts here; mock mode stays on the "Restarting…" state.
      onEvent({ type: "restarting" });
    },
    logUiError: async () => {},
    logAutoSyncStart: async () => {},
  };
}

/** A step like the facade's: its stage, its course, and the English text for the CLI and logs. */
function stepOf(
  source: SourceRecord,
  courseCode: string | null | undefined,
): Pick<Extract<SyncEvent, { type: "progress" }>, "message" | "stage" | "course"> {
  const course = courseCode ?? source.label;
  switch (source.kind) {
    case "folder":
      return { stage: "indexing_files", course, message: `${course}: indexing files` };
    case "canvas":
      return { stage: "reading_course", course, message: `${course}: reading` };
    case "ical":
      return { stage: "downloading_feed", course: null, message: "Downloading the calendar feed" };
  }
}

/** Text to read, like the facade's count: indexed ("ok") and at least one chunk (not a scan). */
function hasText(m: MaterialView): boolean {
  return m.text_status === "ok" && m.chunk_count > 0;
}
