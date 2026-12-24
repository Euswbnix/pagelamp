// The AI weekly note in the mock (beta.2; design §5.3), with the facade's rules: structure and plan
// progress only (no material text, so no course is blocked), on the day it is written and the 7
// after it; without an active course, a deadline on those days or a plan item it is blocked with
// nothing_to_write (the estimate says so first, after no model chosen); the run's events and Stop;
// the last 5 notes kept, newest first.
// "Prepare it on Monday" is allowed only for an API key or a model on this computer; an automatic
// run is refused unless it's due (a week with nothing to write about isn't), records its try as it
// starts, and never goes over the budget.

import type { BackendKind, BackendRef, GenEvent } from "../ai";
import type { PageLampApi } from "../client";
import { ApiError } from "../errors";
import { aiMaterialsState, type CourseLifecycle, type Deadline } from "../types";
import type { WeeklyNote, WeeklyNoteSettings } from "../weeklyNote";
import type { MockActivity } from "./activity";
import type { MockGatedRun } from "./ai";
import { addDays, isoOf } from "./calendar";
import { looksLikeAssessment } from "./explain";
import type { MockCourse, MockScenario } from "./fixtures";
import { notKept } from "./notKept";

type WeeklyNoteApi = Pick<
  PageLampApi,
  | "writeWeeklyNote"
  | "weeklyNotes"
  | "deleteWeeklyNote"
  | "weeklyNoteSettings"
  | "setPrepareWeeklyNoteOnMonday"
>;

const KEEP = 5;

/** The days a note written now covers, local time: that day and the 7 after it (note_days). */
export function noteDays(now: Date): { from: string; to: string } {
  const from = isoOf(now);
  return { from, to: addDays(from, 7) };
}

/** "Tuesday, 2026-09-29", as the note's data name a day. */
function namedDay(iso: string): string {
  const day = new Date(`${iso}T12:00:00`);
  return `${new Intl.DateTimeFormat("en", { weekday: "long" }).format(day)}, ${iso}`;
}

/** The local day a deadline is on. */
export function dayOf(deadline: Deadline): string {
  return isoOf(new Date(deadline.due_at ?? deadline.starts_at ?? 0));
}

/** The UID an event of a calendar feed has in its id (`<source>/event/<UID>`). */
function feedUid(event: Deadline): string | null {
  const prefix = `${event.source_id}/event/`;
  return event.source_id.startsWith("ical:") && event.id.startsWith(prefix)
    ? event.id.slice(prefix.length)
    : null;
}

/** Whether a title has a word for graded work (named_kind, looks_like_assessment). */
function namesGradedWork(title: string): boolean {
  const words =
    /\b(?:(?:quiz|quizzes|test|assignments?|homework|hw|problem sets?|submissions?|exams?|midterms?|finals?)\d*|due|submit)\b/i;
  return words.test(title) || looksLikeAssessment(title);
}

/**
 * Whether a note and a plan list an event among the deadlines (pagelamp-core's deadline_kind). A
 * class event can be one: Canvas's feed says in its UID that it is an assignment, its title looks
 * like graded work, or it is one moment of a day in another calendar (an all-day entry is stored at
 * the last second of its day). What no course is linked to counts when Canvas's UID or the title
 * says that it is graded work, and what Canvas says is the student's own never does: their planner
 * notes and the entries of their own calendar. Not taken over: titles that only say what a class or
 * a notice is about ("Midterm break"), and the text in brackets behind a title, which the API
 * doesn't give away.
 */
export function isDeadline(event: Deadline): boolean {
  const ofACourse = !!event.course_id;
  const uid = feedUid(event);
  const isAssignment = uid !== null && /^event-(sub-)?assignment-/.test(uid);
  const isPlanned = event.id.startsWith(`${event.source_id}/planner/calendar_event/`);
  const isInCanvasFeed = !!uid?.startsWith("event-calendar-event-");
  const isCanvasEntry = isInCanvasFeed || isPlanned;
  // In Canvas's feed an entry's address says whose calendar it is in.
  const owner = isInCanvasFeed
    ? /include_contexts=(user|course|group|account)_/.exec(event.url ?? "")
    : null;
  const isOwn =
    event.id.startsWith(`${event.source_id}/planner/planner_note/`) ||
    (owner ? owner[1] === "user" : isCanvasEntry && !ofACourse);
  if (isOwn) return false;
  if (!ofACourse && !isAssignment && !namesGradedWork(event.title)) return false;
  if (event.kind === "planner_item") return ofACourse;
  if (event.kind !== "class_event") return event.kind !== "other";
  if (isAssignment || looksLikeAssessment(event.title)) return true;
  const isMoment =
    uid !== null &&
    !isCanvasEntry &&
    !!event.due_at &&
    new Date(event.due_at).getUTCSeconds() !== 59;
  return ofACourse && isMoment;
}

export function createWeeklyNoteMock(deps: {
  scenario: MockScenario;
  now: () => Date;
  respond: <T>(value: T | (() => T), extraLatency?: number) => Promise<T>;
  step: () => Promise<void>;
  activity: MockActivity;
  courses: () => MockCourse[];
  lifecycleOf: (c: MockCourse) => CourseLifecycle;
  /** The courses' deadlines from now to the end of the note's last day, soonest first. */
  deadlines: (courses: MockCourse[]) => Deadline[];
  /** The courses of today's study plan items (the note lists the items' titles). */
  plannedToday: () => MockCourse[];
  /** There is nothing to write about (the facade's writable_note_context). */
  nothingToWrite: () => boolean;
  /** The AI gate for the note (the student may go over a reached budget, never automatically). */
  gate: (overrideBudget: boolean) => Promise<MockGatedRun>;
  /** Whether the run's backend is still set up (its provider can go while it runs). */
  backendExists: (backend: BackendRef) => Promise<boolean>;
  /** Who runs the note's model now (null: no model chosen). */
  noteBackend: () => Promise<BackendKind | null>;
  /** The keychain asks the student before it gives out the key of the note's model. */
  keyAsks: () => Promise<boolean>;
}): WeeklyNoteApi & {
  cancel: (generationId: string) => void;
  codexRuns: () => boolean;
  prepareNow: () => Promise<boolean>;
  forget: () => number;
} {
  const { now, respond } = deps;
  let notes: WeeklyNote[] = [];
  // On this Monday PageLamp was closed while the model wrote the note.
  const cutOff = deps.scenario === "weekly-note-cut-off";
  // macOS asks before PageLamp may read the API key: nobody is asked for an automatic note.
  const keyAsks = deps.scenario === "keychain-asks";
  let prepareOnMonday = cutOff || keyAsks || deps.scenario === "weekly-note-monday";
  /**
   * The day of the last automatic try. The facade takes the day as the first request goes out, or
   * at the run's end; a mock can't be closed in between, so here it is taken as the run starts.
   */
  let triedOn: string | null = cutOff ? isoOf(now()) : null;
  const cancelled = new Set<string>();
  /** The runs going on, by generation id: whether Codex writes it. */
  const running = new Map<string, boolean>();

  async function allowed(): Promise<boolean> {
    const kind = await deps.noteBackend();
    return kind === "api_key" || kind === "local";
  }

  /** It's Monday (the scenarios of Monday's note pretend so), in the mock's clock. */
  function isMonday(): boolean {
    return cutOff || keyAsks || deps.scenario === "weekly-note-monday" || now().getDay() === 1;
  }

  const writtenOn = (day: string) => notes.some((n) => isoOf(new Date(n.meta.created_at)) === day);

  /** What startup_tasks().prepare_weekly_note says. */
  async function prepareNow(): Promise<boolean> {
    const today = isoOf(now());
    return (
      prepareOnMonday &&
      isMonday() &&
      triedOn !== today &&
      !writtenOn(today) &&
      (await allowed()) &&
      // Last, like the facade: nothing to write about isn't due, so no try is recorded.
      !deps.nothingToWrite()
    );
  }

  async function write(
    generationId: string,
    automatic: boolean,
    overrideBudget: boolean,
    onEvent: (event: GenEvent) => void,
  ): Promise<WeeklyNote> {
    if (automatic) {
      if (!(await prepareNow())) {
        throw new ApiError("invalid", "The weekly note isn't due.");
      }
      if (keyAsks && (await deps.keyAsks())) {
        // Before anything is asked: the Monday stays free.
        throw new ApiError("blocked", "The keychain asks before PageLamp may read the API key.", {
          blocked: "keychain_asks",
        });
      }
      triedOn = isoOf(now());
    }
    const visible = deps.courses().filter((c) => !c.course.hidden);
    const active = visible.filter((c) => deps.lifecycleOf(c).is_active);
    const deadlines = deps.deadlines(visible);
    // The note's courses, like the facade's: a course that isn't active is in it with its
    // deadlines, when it has any on the days the note covers.
    const written = visible.filter((c) => active.includes(c) || deps.deadlines([c]).length > 0);
    // Hiding or removing a course stops the note also when only a plan item of it is in there.
    const named = [...written, ...deps.plannedToday()];
    // The gate refuses no model chosen, then nothing to write about (from the estimate, as the
    // facade does), then the rest. Automatic runs never go over the budget.
    const run = await deps.gate(automatic ? false : overrideBudget);
    running.set(generationId, run.backend.kind === "codex");
    const stop = () => {
      if (cancelled.has(generationId)) {
        onEvent({ type: "finished", ok: false });
        throw new ApiError("cancelled", "The weekly note was stopped.");
      }
    };
    // The facade's last store step: one of its courses removed since, its provider gone, or a
    // course hidden, and nothing is kept, however the run ends. A Stop or "Remove all AI data"
    // meanwhile counts too.
    const kept = async () => {
      const provider = await deps.backendExists(run.backend);
      const there = named.every((c) => deps.courses().includes(c));
      if (there && !provider) {
        onEvent({ type: "finished", ok: false });
        throw notKept("the weekly note was written");
      }
      if (!there || named.some((c) => c.course.hidden)) cancelled.add(generationId);
      stop();
    };
    onEvent({ type: "stage", stage: "building_context" });
    await deps.step();
    stop();
    const summary = {
      courses: written.map((c) => ({
        course_id: c.course.id,
        state: aiMaterialsState(c.course),
        text_included: false,
      })),
      left_out: [],
      materials_included: 0,
      materials_trimmed: 0,
    };
    onEvent({ type: "context", summary, input_tokens: 2_400 });
    // Who it runs on, nothing else of the gate's answer.
    const { backend_label, model, on_device } = run;
    onEvent({ type: "started", generation_id: generationId, backend_label, model, on_device });
    onEvent({ type: "stage", stage: "waiting_for_model" });
    await deps.step();
    stop();
    // The provider fails the request once it started (the "ai-errors" endpoint).
    if (run.failure) {
      await kept();
      onEvent({ type: "finished", ok: false });
      throw run.failure;
    }
    const usage = { input_tokens: 2_400, cached_input_tokens: 0, output_tokens: 420 };
    onEvent({ type: "usage", usage });
    onEvent({ type: "stage", stage: "validating" });
    await deps.step();
    await kept();
    onEvent({ type: "finished", ok: true });

    const byCourse = new Map(visible.map((c) => [c.course.id, c]));
    const focus = deadlines.slice(0, 3).map((d) => {
      const course = d.course_id ? byCourse.get(d.course_id) : undefined;
      return {
        course_id: course ? course.course.id : null,
        text: `Get ahead on ${d.title} before it's due.`,
      };
    });
    const { from, to } = noteDays(now());
    const days = `From ${namedDay(from)} to ${namedDay(to)}`;
    const [first] = deadlines;
    const note: WeeklyNote = {
      automatic,
      focus,
      graded_work_left_out: 0,
      meta: {
        backend_label: run.backend_label,
        model: run.model,
        on_device: run.on_device,
        created_at: now().toISOString(),
        generation_id: generationId,
        feature: "weekly_note",
        estimated: false,
        prompt_version: 1,
        usage,
        est_cost_micro_usd: run.on_device ? 0 : run.priced ? 600 : null,
        context: summary,
      },
      // Days by weekday and date, as the prompt asks: a note is read on later days too.
      text: first
        ? `${days}, ${deadlines.length} deadlines are ahead across your courses. ` +
          `The first is ${first.title} on ${namedDay(dayOf(first))}: ` +
          "start with it, and keep an hour for the readings."
        : `${days}, nothing is due in your courses. It's a good time to go over the last lectures.`,
      from,
      to,
    };
    notes = [note, ...notes].slice(0, KEEP);
    return note;
  }

  const settings = async (): Promise<WeeklyNoteSettings> => ({
    prepare_on_monday: prepareOnMonday,
    prepare_on_monday_allowed: await allowed(),
    cut_off_on: cutOff && triedOn === isoOf(now()) && !writtenOn(triedOn) ? triedOn : null,
  });

  return {
    writeWeeklyNote: async (generationId, options, onEvent) => {
      if (running.has(generationId)) throw new ApiError("busy", "This note is being written.");
      running.set(generationId, false);
      try {
        return await deps.activity.during("generation", { generation_id: generationId }, () =>
          write(
            generationId,
            options.automatic ?? false,
            options.override_budget ?? false,
            onEvent,
          ),
        );
      } finally {
        running.delete(generationId);
        cancelled.delete(generationId);
      }
    },
    // "Remove all AI data": the kept notes go, and so do the Monday setting and its last try
    // (AI settings, as in the facade). How many notes went.
    forget: () => {
      // Runs going on stop and keep nothing, as the facade's cancel_all.
      for (const id of running.keys()) cancelled.add(id);
      const removed = notes.length;
      notes = [];
      prepareOnMonday = false;
      triedOn = null;
      return removed;
    },
    weeklyNotes: () => respond(() => notes),
    deleteWeeklyNote: (generationId) =>
      respond(() => {
        const kept = notes.filter((n) => n.meta.generation_id !== generationId);
        if (kept.length === notes.length) {
          throw new ApiError("not_found", `There is no weekly note ${generationId}.`);
        }
        notes = kept;
      }),
    weeklyNoteSettings: async () => respond(await settings()),
    setPrepareWeeklyNoteOnMonday: async (on) => {
      if (on && !(await allowed())) {
        throw new ApiError(
          "invalid",
          "Preparing the note on Monday needs an API key or a model on this computer.",
        );
      }
      prepareOnMonday = on;
      return respond(await settings());
    },
    cancel: (generationId) => {
      if (running.has(generationId)) cancelled.add(generationId);
    },
    codexRuns: () => [...running.values()].some(Boolean),
    prepareNow,
  };
}
