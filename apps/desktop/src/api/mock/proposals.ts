// Mock course calendar proposals (calendar design §7; F3): the calendar view with candidates,
// proposals from the scan, AI and the student's AI app, accepting (with edits), dismissing, the
// candidate picker and the syllabus-reading offers. A simplified stand-in for pagelamp-app's
// calendar module with its own state beside the mock database.

import { calendarToInput } from "@/lib/calendarInput";
import type { BackendRef, BlockReason, GenEvent, ModelChoice, ModelErrorKind } from "../ai";
import type { PageLampApi } from "../client";
import { ApiError } from "../errors";
import type {
  AcceptedCalendar,
  AiLabel,
  CalendarBatchEvent,
  CalendarCandidate,
  CalendarChange,
  CalendarOrigin,
  CalendarProposal,
  CalendarRunOutcome,
  CalendarStatus,
  CourseCalendar,
  CourseCalendarView,
  CourseDatesInput,
  MaterialView,
  ProposalPreview,
  ProposedDate,
  SyllabusOffer,
} from "../types";
import { aiMaterialsState } from "../types";
import type { MockActivity } from "./activity";
import {
  addDays,
  datesProblem,
  daysBetween,
  isoOf,
  mondayFrom,
  mondayOf,
  orFinalExam,
  withCourseDates,
} from "./calendar";
import {
  isSharingScenario,
  type MockCourse,
  type MockDb,
  type MockScenario,
  material,
} from "./fixtures";
import { notKept } from "./notKept";

type ProposalsApi = Pick<
  PageLampApi,
  | "courseCalendar"
  | "setCalendarSources"
  | "scanCourseCalendar"
  | "acceptCalendarProposal"
  | "saveProposalDates"
  | "previewCalendarProposal"
  | "acceptPassingProposals"
  | "dismissCalendarProposal"
  | "syllabusReadingOffers"
  | "snoozeCalendarOffers"
  | "readCourseCalendar"
  | "readCourseCalendars"
  | "cancelGeneration"
>;

/** The model an AI reading runs with, and where that is. */
export interface MockAiRun {
  backend_label: string;
  on_device: boolean;
  /** The provider fails the request once the run started (e.g. the "ai-errors" endpoint). */
  failure: ApiError | null;
  /** The model chosen when it started; another choice meanwhile is the next reading's. */
  choice: ModelChoice;
  /**
   * Where the model runs was asked of a server on this computer (Ollama): the one wait before
   * Started that a stop can end, before anything was sent.
   */
  asksServer: boolean;
}

interface CourseState {
  accepted: AcceptedCalendar | null;
  proposals: CalendarProposal[];
  /** The student's add (true) or remove (false) per material. */
  choices: Map<string, boolean>;
}

const CANDIDATE_TITLE: [RegExp, CalendarCandidate["reason"]][] = [
  [/syllabus|outline|教学大纲/i, "title_outline"],
  [/schedule|calendar|important dates|课程安排|日程/i, "title_schedule"],
  [/course information|info sheet/i, "title_info"],
];

/** The core's scores, for the reasons this mock gives: the order the candidates take places in. */
const SCORES: Partial<Record<CalendarCandidate["reason"], number>> = {
  syllabus: 100,
  title_outline: 80,
  title_schedule: 70,
  title_info: 50,
};
/** The core's MAX_CANDIDATES_WITH_TEXT. */
const PLACES = 4;

/** The facade's batch_failure: what every further course of a batch would meet too. */
const EVERY_COURSE: ReadonlySet<ModelErrorKind> = new Set<ModelErrorKind>([
  "not_signed_in",
  "auth_rejected",
  "key_needs_workspace",
  "billing_or_quota",
  "usage_limit",
  "rate_limited",
  "model_not_found",
  "network",
  "runtime_missing",
  "runtime_verify_failed",
  "runtime_outdated",
  "unsupported",
]);
/** A failure of the service, perhaps over one course's text: the batch ends at the second. */
const SERVICE: ReadonlySet<ModelErrorKind> = new Set<ModelErrorKind>(["overloaded", "timeout"]);

const newOutcome = (courseId: string): CalendarRunOutcome => ({
  course_id: courseId,
  proposal_id: null,
  passing: false,
  blocked: null,
  error: null,
  model_error: null,
  retry_after_secs: null,
  not_tried: false,
});

/**
 * The calendar the dates form's input stands for; `from`: the proposal the student answered, if
 * the dates are answers to one.
 */
function calendarOf(input: CourseDatesInput, from?: CourseCalendar): CourseCalendar {
  const first = input.first_class ?? "";
  const firstWeek = input.first_week_number ?? 1;
  const second = input.second_segment ?? null;
  const weeksBefore = input.last_class
    ? Math.floor(daysBetween(mondayOf(first), mondayOf(input.last_class)) / 7) + 1
    : 0;
  const last = second ? second.last_class : input.last_class;
  const exams = input.exams_end ?? null;
  return {
    segments: [
      { first_class: first, last_class: input.last_class ?? null, first_week_number: firstWeek },
      ...(second
        ? [
            {
              first_class: second.first_class,
              last_class: second.last_class ?? null,
              first_week_number:
                second.first_week_number ??
                (second.restart_numbering ? 1 : firstWeek + weeksBefore),
            },
          ]
        : []),
    ],
    breaks: input.breaks.map((b) => ({
      kind: b.kind,
      span: { start: b.start, end: b.end },
      numbered: b.numbered,
      label: b.label ?? "",
    })),
    exam_period:
      exams === null
        ? null
        : exams === from?.exam_period?.end
          ? from.exam_period
          : { start: last ? addDays(last, 1) : exams, end: exams },
    final_exam_on: input.final_exam_on ?? null,
    weeks: [],
  };
}

/** The core's same_dates, as far as the mock's proposals differ (one final exam is no other day). */
function sameDates(a: CourseCalendar, b: CourseCalendar): boolean {
  const key = (c: CourseCalendar) =>
    JSON.stringify([
      c.segments,
      c.breaks.map((x) => [x.span.start, x.span.end, x.numbered]).sort(),
      c.exam_period?.end ?? null,
    ]);
  const exams = [a.final_exam_on, b.final_exam_on];
  return key(a) === key(b) && (exams.includes(null) || exams[0] === exams[1]);
}

/** The core's changes(): `from` in force (null: none), then `to`, with today's week and phase. */
function changesOf(
  from: { calendar: CourseCalendar | null; week: number | null; phase: string },
  to: { calendar: CourseCalendar; week: number | null; phase: string },
): CalendarChange[] {
  const out: CalendarChange[] = [];
  const add = (code: CalendarChange["code"], params: Record<string, string | null | undefined>) =>
    out.push({
      code,
      params: Object.entries(params).flatMap(([key, value]) => (value ? [{ key, value }] : [])),
    });
  if (from.calendar === null) add("new_calendar", {});
  else {
    const now = from.calendar;
    const then = to.calendar;
    const moved = (
      code: CalendarChange["code"],
      was: string | null | undefined,
      will: string | null | undefined,
    ) => {
      if (will && was !== will) add(code, { from: was, to: will });
    };
    moved("first_class_moved", now.segments[0]?.first_class, then.segments[0]?.first_class);
    moved("last_class_moved", now.segments.at(-1)?.last_class, then.segments.at(-1)?.last_class);
    moved("exams_end_moved", now.exam_period?.end, then.exam_period?.end);
    if (now.exam_period && !then.exam_period)
      add("exams_removed", { start: now.exam_period.start, end: now.exam_period.end });
    if (now.final_exam_on) {
      if (then.final_exam_on) moved("final_exam_moved", now.final_exam_on, then.final_exam_on);
      else add("final_exam_removed", { from: now.final_exam_on });
    } else if (then.final_exam_on) add("final_exam_added", { to: then.final_exam_on });
    const onlyIn = (a: CourseCalendar, b: CourseCalendar) =>
      a.breaks.filter(
        (x) => !b.breaks.some((y) => y.span.start === x.span.start && y.span.end === x.span.end),
      );
    for (const b of onlyIn(then, now))
      add("break_added", { kind: b.kind, start: b.span.start, end: b.span.end });
    for (const b of onlyIn(now, then))
      add("break_removed", { kind: b.kind, start: b.span.start, end: b.span.end });
  }
  if (from.week !== to.week)
    add("week_today_changes", { from: from.week?.toString(), to: to.week?.toString() });
  if (from.phase !== to.phase) add("phase_changes", { from_phase: from.phase, to_phase: to.phase });
  return out;
}

export function createProposalsMock(deps: {
  db: MockDb;
  scenario: MockScenario;
  now: () => Date;
  /** Readings are listed as generations while they run (a batch as one). */
  activity: MockActivity;
  respond: <T>(value: T | (() => T), extraLatency?: number) => Promise<T>;
  findCourse: (courseId: string) => MockCourse;
  /** The course has a calendar in force, a saved or copied one too: no reading is offered. */
  hasCalendar: (c: MockCourse) => boolean;
  /** One step of a run (the mock's sync step; 0 in tests). */
  step: () => Promise<void>;
  /** What stops every reading of a course that could be read (the AI mock's). */
  readingBlock: (courseId: string) => BlockReason | null;
  /** The model chosen for syllabus reading now; an ApiError `blocked` without one. */
  readingModel: () => Promise<MockAiRun>;
  /**
   * The AI gate for one course and that model (the AI mock's estimate): an ApiError `blocked`
   * with the reason, or `not_found` once its provider is gone. The student may override a
   * reached budget.
   */
  readingGate: (courseId: string, choice: ModelChoice, overrideBudget: boolean) => Promise<void>;
  /** Whether the backend is still set up (a provider can be removed while a reading runs). */
  backendExists: (backend: BackendRef) => Promise<boolean>;
  /**
   * Put a calendar in force on the mock course (timeline, lifecycle, term dates); `doubted`: it
   * counts weeks at Medium.
   */
  applyCalendar: (
    c: MockCourse,
    input: CourseDatesInput,
    origin: CalendarOrigin,
    aiLabel: AiLabel | null,
    doubted: boolean,
  ) => void;
}) {
  const { db, now, respond, findCourse } = deps;
  const states = new Map<string, CourseState>();
  let nextId = 1;
  /** Generation and batch ids the student stopped (cancel_generation). */
  const cancelled = new Set<string>();
  /** The readings running now, by generation id, and the batches. */
  const running = new Map<string, { courseId: string; cloud: boolean; codex: boolean }>();
  const runningBatches = new Set<string>();
  /** Course id → the reading or batch that has it (the facade's claim_calendars). */
  const claimed = new Map<string, string>();
  const alreadyRead = () =>
    new ApiError(
      "busy",
      "This course's syllabus is being read already: wait for it, or stop it first.",
    );

  function stateOf(courseId: string): CourseState {
    let state = states.get(courseId);
    if (!state) {
      state = { accepted: null, proposals: [], choices: new Map() };
      states.set(courseId, state);
    }
    return state;
  }

  function reasonFor(m: MaterialView): CalendarCandidate["reason"] | null {
    if (m.kind === "syllabus") return "syllabus";
    if (m.kind === "external_link" || m.kind === "announcement") return null;
    return CANDIDATE_TITLE.find(([re]) => re.test(m.title))?.[1] ?? null;
  }

  /** Like the core's score_candidates and course_sources: the first readable ones are read. */
  function candidatesOf(c: MockCourse): CalendarCandidate[] {
    const state = stateOf(c.course.id);
    const list: CalendarCandidate[] = [];
    for (const m of c.materials) {
      const choice = state.choices.get(m.id);
      const reason = choice === true && !reasonFor(m) ? "student_added" : reasonFor(m);
      if (!reason) continue;
      const hasText = m.text_status === "ok" && m.chunk_count > 0;
      const scanned = m.text_status === "ok" && m.chunk_count === 0;
      const downloadable =
        m.kind === "file" && m.text_status === "not_downloaded" && !m.download_blocked;
      const excluded = choice === false;
      list.push({
        material_id: m.id,
        title: m.title,
        kind: m.kind,
        reason,
        included: hasText && !excluded,
        student_choice: choice ?? null,
        has_text: hasText,
        downloadable,
        left_out: excluded
          ? "excluded_by_student"
          : scanned
            ? "scanned"
            : hasText
              ? null
              : "no_text",
        url: m.url ?? null,
      });
    }
    const added = (x: CalendarCandidate) => Number(x.student_choice === true);
    const score = (x: CalendarCandidate) => SCORES[x.reason] ?? 0;
    list.sort(
      (a, b) =>
        added(b) - added(a) ||
        score(b) - score(a) ||
        a.title.localeCompare(b.title) ||
        a.material_id.localeCompare(b.material_id),
    );
    let places = 0;
    for (const x of list) {
      if (!x.included) continue;
      if (x.student_choice === true || places < PLACES) {
        places += 1;
      } else {
        x.included = false;
        x.left_out = "over_budget";
      }
    }
    return list.sort((a, b) => Number(b.included) - Number(a.included));
  }

  /** The course's own state (the facade's course_block). */
  function courseBlock(c: MockCourse): BlockReason | null {
    if (c.course.hidden) return "course_hidden";
    const materials = aiMaterialsState(c.course);
    if (materials === "withheld_by_policy") return "course_policy_prohibited";
    if (materials === "turned_off") return "course_ai_turned_off";
    return null;
  }

  function unreadable(candidates: CalendarCandidate[]): BlockReason | null {
    return candidates.some((x) => x.included) ? null : "no_readable_materials";
  }

  function blockedOf(c: MockCourse, candidates: CalendarCandidate[]): BlockReason | null {
    return courseBlock(c) ?? unreadable(candidates);
  }

  function statusOf(state: CourseState): CalendarStatus {
    if (state.accepted) return state.accepted.stale ? "accepted_stale" : "accepted";
    return state.proposals.length > 0 ? "proposed" : "none";
  }

  /** Keep CourseTimeline.calendar in step with this module's state. */
  function sync(c: MockCourse) {
    c.timeline = { ...c.timeline, calendar: statusOf(stateOf(c.course.id)) };
  }

  function view(c: MockCourse): CourseCalendarView {
    const state = stateOf(c.course.id);
    const candidates = candidatesOf(c);
    return {
      course_id: c.course.id,
      accepted: state.accepted,
      proposals: state.proposals.map((p) => {
        // What accepting it changes, as its preview says it (one outcome_of in the facade).
        const { calendar: _, ...after } = preview(p.id, null);
        return { ...p, ...after };
      }),
      status: statusOf(state),
      candidates,
      // In the facade's order (reading_block): what no model could read first.
      blocked: blockedOf(c, candidates) ?? deps.readingBlock(c.course.id),
      sources_unreadable: false,
    };
  }

  function findProposal(id: number): {
    c: MockCourse;
    state: CourseState;
    proposal: CalendarProposal;
  } {
    for (const c of db.courses) {
      const state = stateOf(c.course.id);
      const proposal = state.proposals.find((p) => p.id === id);
      if (proposal) return { c, state, proposal };
    }
    throw new ApiError("not_found", `No calendar proposal ${id}`);
  }

  /**
   * `own`: the dates come from the form the student saved, so what the materials don't show, or
   * don't say any more, is settled. Else words that are gone make the calendar stale, and in doubt.
   */
  function accept(id: number, edits: CourseDatesInput | null, own = false): CourseCalendarView {
    const { c, state, proposal } = findProposal(id);
    edits &&= orFinalExam(edits, proposal.calendar.final_exam_on);
    // Dates without a first day are taken all the same: tests need a calendar that has none.
    const problem = edits?.first_class ? datesProblem(edits) : null;
    if (problem) throw new ApiError("invalid", problem);
    const gone = proposal.lost_quotes_in ?? [];
    const lost = own ? [] : gone;
    const stale = lost.length > 0;
    const inDoubt = stale || (!own && (proposal.not_shown ?? []).length > 0);
    const calendar = edits ? calendarOf(edits, proposal.calendar) : proposal.calendar;
    deps.applyCalendar(
      c,
      edits ?? calendarToInput(proposal.calendar),
      proposal.origin,
      proposal.ai_label ?? null,
      inDoubt,
    );
    state.accepted = {
      id: proposal.id,
      origin: proposal.origin,
      calendar,
      dates: own && gone.length > 0 ? [] : proposal.dates,
      ai_label: proposal.ai_label ?? null,
      accepted_at: now().toISOString(),
      // In force as any other, and it says at once that the materials have changed.
      stale,
      stale_since: null,
      changed_materials: [],
      lost_quotes_in: lost,
      in_doubt: inDoubt,
    };
    // Another proposal with the same dates has nothing left to ask, unless it settles a doubt.
    const settles = (p: CalendarProposal) => stale || (p.passing && inDoubt);
    state.proposals = state.proposals.filter(
      (p) => p.id !== id && (settles(p) || !sameDates(p.calendar, calendar)),
    );
    sync(c);
    return view(c);
  }

  /**
   * The student saved the dates form (null: cleared it): those dates are in force, and a proposal
   * of the same ones has nothing left to ask (the facade's set_student_calendar).
   */
  function saveOwn(c: MockCourse, dates: CourseDatesInput | null) {
    const state = stateOf(c.course.id);
    if (dates === null) state.accepted = null;
    else {
      const calendar = calendarOf(dates);
      state.accepted = {
        id: nextId++,
        origin: "user",
        calendar,
        dates: [],
        ai_label: null,
        accepted_at: now().toISOString(),
        stale: false,
        stale_since: null,
        changed_materials: [],
        lost_quotes_in: [],
      };
      state.proposals = state.proposals.filter((p) => !sameDates(p.calendar, calendar));
    }
    sync(c);
  }

  /** What accepting it with these answers would put in force; nothing is stored. */
  function preview(id: number, edits: CourseDatesInput | null): ProposalPreview {
    const { c, state, proposal } = findProposal(id);
    edits &&= orFinalExam(edits, proposal.calendar.final_exam_on);
    const problem = edits && datesProblem(edits);
    if (problem) throw new ApiError("invalid", problem);
    const calendar = edits ? calendarOf(edits, proposal.calendar) : proposal.calendar;
    const then = withCourseDates(c.timeline, edits ?? calendarToInput(calendar), isoOf(now()));
    const { current_week, phase } = then.timeline;
    const week = current_week ?? null;
    return {
      calendar,
      resulting_week_today: week,
      resulting_phase: phase,
      changes: changesOf(
        {
          calendar: state.accepted?.calendar ?? null,
          week: c.timeline.current_week ?? null,
          phase: c.timeline.phase,
        },
        { calendar, week, phase },
      ),
    };
  }

  // ---- scenario "proposals" -------------------------------------------------------------------
  const today = isoOf(now());
  const on = (weeks: number, days = 0) => addDays(mondayFrom(now(), weeks), days);
  const quote = (
    materialId: string,
    title: string,
    text: string,
    locator: string | null = null,
  ) => ({
    material_id: materialId,
    title,
    locator,
    quote: text,
    url: null,
    derived: false,
  });

  /** A calendar starting the Tuesday of week 1 = 3 weeks ago: today is week 4. */
  function fallCalendar(): CourseCalendar {
    return {
      segments: [{ first_class: on(-3, 1), last_class: on(10, 1), first_week_number: 1 }],
      breaks: [
        {
          kind: "reading_week",
          span: { start: on(3), end: on(3, 4) },
          numbered: false,
          label: "Reading Week",
        },
      ],
      exam_period: { start: on(10, 3), end: on(12, 1) },
      final_exam_on: null,
      weeks: [],
    };
  }

  function proposal(
    c: MockCourse,
    origin: CalendarOrigin,
    outline: MaterialView,
    extra: Partial<CalendarProposal> = {},
  ): CalendarProposal {
    const calendar = fallCalendar();
    const title = outline.title;
    const dates: ProposedDate[] = [
      {
        kind: "first_class",
        segment: 0,
        date: calendar.segments[0]?.first_class ?? today,
        label: "First class",
        evidence: [quote(outline.id, title, `Classes begin Tuesday, ${fmt(on(-3, 1))}.`, "p. 1")],
        alternatives: [],
      },
      {
        kind: "break_span",
        segment: 0,
        break_kind: "reading_week",
        numbered: false,
        date: on(3),
        end: on(3, 4),
        label: "Reading Week",
        evidence: [
          quote(
            outline.id,
            title,
            `Reading Week (no classes): ${fmt(on(3))} to ${fmt(on(3, 4))}`,
            "p. 2",
          ),
        ],
        alternatives: [],
      },
      {
        kind: "last_class",
        segment: 0,
        date: on(10, 1),
        label: "Last class",
        evidence: [quote(outline.id, title, `Last lecture: ${fmt(on(10, 1))}`, "p. 2")],
        alternatives: [],
      },
      {
        kind: "exam_period",
        segment: 0,
        date: on(10, 3),
        end: on(12, 1),
        label: "Final exam period",
        evidence: [
          quote(
            outline.id,
            title,
            `Final exam period: ${fmt(on(10, 3))} – ${fmt(on(12, 1))}`,
            "p. 3",
          ),
        ],
        alternatives: [],
      },
    ];
    return {
      id: nextId++,
      course_id: c.course.id,
      origin,
      calendar,
      dates,
      conflicts: [],
      not_shown: [],
      dropped: [],
      low_quality: false,
      passing: true,
      ai_label: null,
      resulting_week_today: 4,
      resulting_phase: "teaching",
      changes: [],
      created_at: new Date(now().getTime() - 3_600_000).toISOString(),
      ...extra,
    };
  }

  if (deps.scenario === "proposals") {
    const byCode = (prefix: string) => db.courses.find((c) => c.course.code?.startsWith(prefix));
    const fitted = byCode("DEM332");
    const unlabelled = byCode("DEM240");
    const legacy = byCode("DEM205");
    const outdated = byCode("PHS170");
    const aiLabel: AiLabel = {
      backend_label: "Demo AI (API key)",
      model: "demo-model-1",
      created_at: new Date(now().getTime() - 3_600_000).toISOString(),
    };

    if (fitted) {
      const outline = addMaterial(fitted, "Course outline", "syllabus", 8);
      const schedule = addMaterial(fitted, "Lecture schedule", "page", 5);
      const base = proposal(fitted, "ai", outline, { ai_label: aiLabel });
      // The outline and the schedule page disagree about the first class (V9), and the exam
      // period starts before the last class in one of them (V7): the student chooses.
      const first = base.dates[0];
      if (first) {
        first.alternatives = [
          {
            date: on(-3, 3),
            label: "First lecture",
            evidence: [
              quote(schedule.id, schedule.title, `Week 1 – Thu ${fmt(on(-3, 3))}: Introduction`),
            ],
          },
        ];
      }
      base.conflicts = [
        {
          code: "inconsistent",
          kind: "exam_period",
          segment: 0,
          options: [
            {
              date: on(10, 3),
              end: on(12, 1),
              label: "Final exam period",
              evidence: [
                quote(
                  outline.id,
                  outline.title,
                  `Final exam period: ${fmt(on(10, 3))} – ${fmt(on(12, 1))}`,
                  "p. 3",
                ),
              ],
            },
            {
              date: on(9, 4),
              end: on(11, 4),
              label: "Exams",
              evidence: [
                quote(schedule.id, schedule.title, `Exams: ${fmt(on(9, 4))} – ${fmt(on(11, 4))}`),
              ],
            },
          ],
        },
      ];
      // What the outline doesn't show: nothing to choose, but worth comparing.
      base.not_shown = [
        {
          code: "week_after_break",
          segment: 0,
          date: on(3),
          end: on(3, 4),
          week: 7,
          evidence: [],
        },
        ...["No lecture on the day of the field trip.", "The lab is closed for one week."].map(
          (text) => ({
            code: "days_off" as const,
            segment: 0,
            evidence: [quote(outline.id, outline.title, text)],
          }),
        ),
      ];
      // An option from PageLamp's own evidence (the materials fit): no label, no quote.
      first?.alternatives.push({ date: on(-3), label: "", evidence: [] });
      base.passing = false;
      base.dropped = [
        { reason: "unsupported_quote", count: 2 },
        { reason: "date_not_in_quote", count: 1 },
      ];
      stateOf(fitted.course.id).proposals.push(base);
      sync(fitted);
    }

    if (unlabelled) {
      addMaterial(unlabelled, "Syllabus.pdf", "file", 0, "not_downloaded");
      const info = addMaterial(unlabelled, "Course information", "page", 3);
      const scan = proposal(unlabelled, "scan", info);
      stateOf(unlabelled.course.id).proposals.push(scan);
      sync(unlabelled);
    }

    if (legacy) {
      const outline = addMaterial(legacy, "Course outline (updated)", "syllabus", 6);
      const old = proposal(legacy, "ai", outline, { ai_label: aiLabel });
      // Accepted before: in force on the timeline, as accepting puts it; gone stale since (words
      // it quotes left the outline, and nothing stored says when), so
      // the facade trusts it at medium at most, and so the week and the phase it gives (no
      // module unlock of high confidence decides them here).
      deps.applyCalendar(legacy, calendarToInput(old.calendar), "ai", aiLabel, true);
      stateOf(legacy.course.id).accepted = {
        id: old.id,
        origin: "ai",
        calendar: old.calendar,
        dates: old.dates,
        ai_label: aiLabel,
        accepted_at: new Date(now().getTime() - 9 * 86_400_000).toISOString(),
        stale: true,
        stale_since: null,
        changed_materials: [outline.id],
        lost_quotes_in: [outline.title],
      };
      sync(legacy);
    }

    if (outdated) {
      // Read before the outline was changed: some of the words it quotes are gone, so it can't be
      // accepted with the ones that are shown in full, and the course is offered for reading again.
      const outline = addMaterial(outdated, "Course outline (revised)", "syllabus", 6);
      const old = proposal(outdated, "ai", outline, {
        ai_label: aiLabel,
        passing: false,
        lost_quotes_in: [outline.title],
      });
      stateOf(outdated.course.id).proposals.push(old);
      sync(outdated);
    }
  }

  if (isSharingScenario(deps.scenario)) {
    // Every current course has an outline and a schedule to read, and no dates from them yet.
    for (const c of db.courses) {
      if (c.lifecycle.group === "past") continue;
      addMaterial(c, "Course outline", "syllabus", 8);
      addMaterial(c, "Lecture schedule", "page", 5);
      // One course with more of them than a reading takes: leaving one out brings in the last.
      if (deps.scenario === "sharing-batch" && c.course.external_id.startsWith("DEM240")) {
        addMaterial(c, "Important dates", "page", 1);
        addMaterial(c, "Tutorial schedule", "page", 2);
        addMaterial(c, "Course information", "page", 3);
      }
    }
  }

  function addMaterial(
    c: MockCourse,
    title: string,
    kind: MaterialView["kind"],
    chunks: number,
    status: MaterialView["text_status"] = "ok",
  ): MaterialView {
    const m = material(c.course.id, title, kind, null, -20, now(), { chunks, status });
    c.materials.push(m);
    return m;
  }

  /**
   * One AI reading run, like the facade's read_course_calendar: its first stage, its gate,
   * then the run (Started, its stages), then a proposal from the first included candidate
   * (replacing an earlier AI proposal); Finished however it ends. Stops with `cancelled` between
   * stages when its id (or its batch's) was cancelled.
   */
  async function readOne(
    courseId: string,
    generationId: string,
    overrideBudget: boolean,
    onEvent: (event: GenEvent) => void,
    batchId: string | null = null,
  ): Promise<CalendarProposal> {
    try {
      const made = await readRun(courseId, generationId, overrideBudget, onEvent, batchId);
      onEvent({ type: "finished", ok: true });
      return made;
    } catch (error) {
      onEvent({ type: "finished", ok: false });
      throw error;
    }
  }

  async function readRun(
    courseId: string,
    generationId: string,
    overrideBudget: boolean,
    onEvent: (event: GenEvent) => void,
    batchId: string | null,
  ): Promise<CalendarProposal> {
    const c = findCourse(courseId);
    const stopped = () =>
      cancelled.has(generationId) || (batchId !== null && cancelled.has(batchId));
    const stop = () => new ApiError("cancelled", "The reading was stopped.");
    onEvent({ type: "stage", stage: "building_context" });
    // From here a change to the course's AI settings stops the reading (`stopCourse`). Not known
    // to send to the cloud until its gate has passed.
    running.set(generationId, { courseId, cloud: false, codex: false });
    const owner = claimed.get(courseId);
    if (batchId === null && owner === undefined) claimed.set(courseId, generationId);
    try {
      if (owner !== undefined && owner !== batchId) throw alreadyRead();
      const course = blockedOf(c, candidatesOf(c));
      if (course)
        throw new ApiError("blocked", "AI reading can't run for this course.", { blocked: course });
      const { failure, choice, asksServer, ...where } = await deps.readingModel();
      const run = { ...where, model: choice.model };
      const gate = () => deps.readingGate(courseId, choice, overrideBudget);
      if (asksServer) {
        // Asking the server here where the model runs: a stop then ends the reading before
        // anything was sent, and so does one before it has started (whatever the gate says of
        // it). Elsewhere it starts at once, like the facade.
        await deps.step();
        if (stopped()) throw stop();
        // The facade's gate comes once that is known: an answer other than "allowed" given
        // meanwhile doesn't stop the reading (`stopCourse`), it blocks it here.
        await gate().catch((error) => {
          throw stopped() ? stop() : error;
        });
        if (stopped()) throw stop();
      } else {
        await gate();
      }
      const codex = choice.backend.kind === "codex";
      running.set(generationId, { courseId, cloud: !run.on_device, codex });
      onEvent({ type: "started", generation_id: generationId, ...run });
      // Once it started, however it ends (like the facade's last step): a reading whose provider
      // went meanwhile keeps nothing; else the run's own end.
      const end = async (outcome: ApiError | null): Promise<void> => {
        if (!(await deps.backendExists(choice.backend))) {
          throw notKept("the syllabus was read");
        }
        if (outcome) throw outcome;
      };
      for (const stage of ["waiting_for_model", "validating"] as const) {
        onEvent({ type: "stage", stage });
        await deps.step();
        if (stopped()) await end(stop());
        if (stage === "waiting_for_model" && failure) await end(failure);
      }
      const source = candidatesOf(c).find((x) => x.included);
      const m = c.materials.find((x) => x.id === source?.material_id);
      if (!m) {
        await end(
          new ApiError("blocked", "No readable outline.", { blocked: "no_readable_materials" }),
        );
        throw stop();
      }
      onEvent({
        type: "usage",
        usage: { input_tokens: 14_200, cached_input_tokens: 0, output_tokens: 900 },
      });
      await end(null);
      const state = stateOf(courseId);
      const made = proposal(c, "ai", m, {
        ai_label: {
          backend_label: run.backend_label,
          on_device: run.on_device,
          model: run.model,
          created_at: now().toISOString(),
        },
        created_at: now().toISOString(),
      });
      state.proposals = [...state.proposals.filter((p) => p.origin !== "ai"), made];
      sync(c);
      return made;
    } finally {
      running.delete(generationId);
      if (claimed.get(courseId) === generationId) claimed.delete(courseId);
    }
  }

  const runs = {
    readCourseCalendar: (courseId, generationId, options, onEvent) =>
      deps.activity.during("generation", { generation_id: generationId }, () =>
        readOne(courseId, generationId, options.override_budget, onEvent),
      ),

    readCourseCalendars: (courseIds, batchId, options, onEvent) =>
      deps.activity.during("generation", { generation_id: batchId }, () =>
        readBatch(courseIds, batchId, options.override_budget, onEvent),
      ),

    cancelGeneration: (generationId) =>
      respond(() => {
        cancelled.add(generationId);
      }),
  } satisfies Pick<ProposalsApi, "readCourseCalendar" | "readCourseCalendars" | "cancelGeneration">;

  /**
   * A batch reading: one course after another until done or stopped by its own id. A course whose
   * own reading was stopped (its settings changed) is only one outcome, like in the facade; at a
   * failure that every course would meet, the rest isn't tried.
   */
  async function readBatch(
    courseIds: string[],
    batchId: string,
    overrideBudget: boolean,
    onEvent: (event: CalendarBatchEvent) => void,
  ): Promise<CalendarRunOutcome[]> {
    const outcomes: CalendarRunOutcome[] = [];
    const courses = [...new Set(courseIds)];
    runningBatches.add(batchId);
    // Read by another run as the batch starts: left to it, also when it ends before their turn.
    const taken = new Set(courses.filter((id) => claimed.has(id)));
    for (const id of courses) if (!taken.has(id)) claimed.set(id, batchId);
    let stumbled = false;
    try {
      for (const [index, courseId] of courses.entries()) {
        if (cancelled.has(batchId)) break;
        onEvent({ type: "course_started", course_id: courseId, index, total: courses.length });
        let outcome: CalendarRunOutcome;
        try {
          if (taken.has(courseId)) throw alreadyRead();
          const made = await readOne(
            courseId,
            `${batchId}/${courseId}`,
            overrideBudget,
            (event) => onEvent({ type: "gen", course_id: courseId, event }),
            batchId,
          );
          outcome = { ...newOutcome(courseId), proposal_id: made.id, passing: made.passing };
        } catch (error) {
          const e = error instanceof ApiError ? error : null;
          outcome = {
            ...newOutcome(courseId),
            blocked: e?.kind === "blocked" ? e.blocked : null,
            error: e?.kind === "blocked" ? null : (e?.kind ?? "internal"),
            model_error: e?.model_error ?? null,
            retry_after_secs: e?.retry_after_secs ?? null,
          };
        } finally {
          if (claimed.get(courseId) === batchId) claimed.delete(courseId);
        }
        outcomes.push(outcome);
        onEvent({ type: "course_finished", outcome });
        const failure = outcome.model_error;
        if (failure && EVERY_COURSE.has(failure)) break;
        if (failure && SERVICE.has(failure)) {
          if (stumbled) break;
          stumbled = true;
        } else if (failure || outcome.proposal_id != null) {
          stumbled = false;
        }
      }
    } finally {
      runningBatches.delete(batchId);
      for (const [id, owner] of claimed) if (owner === batchId) claimed.delete(id);
    }
    if (!cancelled.has(batchId)) {
      for (const id of courses.slice(outcomes.length)) {
        outcomes.push({ ...newOutcome(id), not_tried: true });
      }
    }
    return outcomes;
  }

  /** Every course the syllabus reading could be offered for (facade: all offers). */
  function allOffers(): SyllabusOffer[] {
    return db.courses
      .filter((c) => {
        const candidates = candidatesOf(c);
        const { proposals } = stateOf(c.course.id);
        return (
          c.lifecycle.group !== "past" &&
          !deps.hasCalendar(c) &&
          // The student's own dates, or an AI proposal that waits for them and still has its
          // words in the materials.
          !c.timeline.term.student_start &&
          !proposals.some((p) => p.origin === "ai" && !p.lost_quotes_in?.length) &&
          blockedOf(c, candidates) === null
        );
      })
      .map((c) => {
        const candidates = candidatesOf(c);
        return {
          course_id: c.course.id,
          reason_code: "no_calendar",
          candidates: candidates.length,
          has_text: candidates.some((x) => x.has_text),
        };
      });
  }

  /** "Not now" on the offers: 14 days for the courses offered then (like the banner). */
  let offersSnooze: { until: string; courses: string[] } | null = null;

  /**
   * The offers to show now: all of them while one isn't covered by an unexpired "Not now",
   * else none (the rule the facade applies for syllabus_reading_offers and startup_tasks).
   */
  function offersNow(): SyllabusOffer[] {
    const offers = allOffers();
    const snooze = offersSnooze;
    const quiet =
      snooze !== null &&
      snooze.until >= isoOf(now()) &&
      offers.every((o) => snooze.courses.includes(o.course_id));
    return quiet ? [] : offers;
  }

  /** "Remove all AI data" stops this app's readings first (the facade's cancel_all). */
  function cancelAll() {
    for (const id of running.keys()) cancelled.add(id);
    for (const id of runningBatches) cancelled.add(id);
  }

  /**
   * A course's AI settings changed: its readings stop (the facade's stop_course_runs).
   * `cloudOnly` (an answer other than "allowed"): only those that send to the cloud.
   */
  function stopCourse(courseId: string, cloudOnly: boolean) {
    for (const [id, r] of running) {
      if (r.courseId === courseId && (r.cloud || !cloudOnly)) cancelled.add(id);
    }
  }

  /** Whether Codex is running for a reading (it keeps its home locked meanwhile). */
  function codexReads(): boolean {
    return [...running.values()].some((r) => r.codex);
  }

  /**
   * "Remove all AI data", as the facade does it (also when a key stays): the AI calendars not
   * accepted go. Returns how many proposals went.
   */
  function forgetAi(): number {
    let removed = 0;
    for (const c of db.courses) {
      const state = stateOf(c.course.id);
      const kept = state.proposals.filter((p) => p.origin !== "ai");
      removed += state.proposals.length - kept.length;
      if (kept.length !== state.proposals.length) {
        state.proposals = kept;
        sync(c);
      }
    }
    return removed;
  }

  const api: Omit<ProposalsApi, keyof typeof runs> = {
    courseCalendar: (courseId) => respond(() => view(findCourse(courseId))),

    setCalendarSources: (courseId, include, exclude) =>
      respond(() => {
        const c = findCourse(courseId);
        const state = stateOf(courseId);
        for (const id of include) state.choices.set(id, true);
        const removed = exclude.some((id) => state.choices.get(id) !== false);
        for (const id of exclude) state.choices.set(id, false);
        // A running reading sends what was just removed (the facade's stop_calendar_readings).
        if (removed) stopCourse(courseId, false);
        return candidatesOf(c);
      }),

    scanCourseCalendar: (courseId) =>
      respond(() => {
        const c = findCourse(courseId);
        const state = stateOf(courseId);
        const source = candidatesOf(c).find((x) => x.included);
        if (!source || state.proposals.some((p) => p.origin === "scan")) return null;
        const m = c.materials.find((x) => x.id === source.material_id);
        if (!m) return null;
        const scan = proposal(c, "scan", m);
        state.proposals.push(scan);
        sync(c);
        return scan;
      }, 200),

    acceptCalendarProposal: (proposalId, edits) => respond(() => accept(proposalId, edits)),

    saveProposalDates: (proposalId, dates) => respond(() => accept(proposalId, dates, true)),

    previewCalendarProposal: (proposalId, edits) => respond(() => preview(proposalId, edits)),

    acceptPassingProposals: (proposalIds) =>
      respond(() =>
        proposalIds.map((id) => {
          const { proposal } = findProposal(id);
          if (!proposal.passing) {
            throw new ApiError(
              "invalid",
              "This proposal has to be compared with the outline first.",
            );
          }
          return accept(id, null);
        }),
      ),

    dismissCalendarProposal: (proposalId) =>
      respond(() => {
        const { c, state } = findProposal(proposalId);
        state.proposals = state.proposals.filter((p) => p.id !== proposalId);
        sync(c);
      }),

    syllabusReadingOffers: () => respond(offersNow),

    snoozeCalendarOffers: () =>
      respond(() => {
        offersSnooze = {
          until: addDays(isoOf(now()), 14),
          courses: allOffers().map((o) => o.course_id),
        };
      }),
  };

  return {
    api: { ...api, ...runs } satisfies ProposalsApi,
    offersNow,
    saveOwn,
    forgetAi,
    cancelAll,
    stopCourse,
    hasReadableOutline: (courseId: string) =>
      unreadable(candidatesOf(findCourse(courseId))) === null,
    codexReads,
    /** The course's calendar in force, if any. */
    acceptedOf: (courseId: string) => stateOf(courseId).accepted ?? null,
  };
}

/** "September 8" in English, as a syllabus would write it (quotes are the material's words). */
function fmt(iso: string): string {
  const [y, m, d] = iso.split("-").map(Number) as [number, number, number];
  return new Intl.DateTimeFormat("en", { month: "long", day: "numeric" }).format(
    new Date(y, m - 1, d),
  );
}
