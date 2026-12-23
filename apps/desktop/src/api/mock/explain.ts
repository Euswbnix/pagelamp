// Weekly explanations in the mock (M3; design §5.2): the course's rules first (a course that isn't
// readable is blocked with its reason), the AI gate (question (b) included: a cloud model reads a
// course only once it is answered "allowed"), the run's events (no text before the end),
// an explanation of the week's readable materials with every paragraph cited, and the last 5 kept
// per course and week, newest first. Like the facade: `week: null` explains the week it resolves
// to, else the materials of the last 14 days (weeks unknown); saved(null) is every week; what
// looks like graded work is left out unless included, and nothing brings back one over budget;
// explanationMaterials lists what a run would send, for the sharing question.

import { type BackendRef, type GenEvent, materialSharing } from "../ai";
import type { PageLampApi } from "../client";
import { ApiError } from "../errors";
import type { WeeklyExplanation } from "../explain";
import type { LeftOutMaterial, LeftOutReason } from "../plan";
import { aiMaterialsState, type MaterialView } from "../types";
import type { MockActivity } from "./activity";
import type { MockGatedRun } from "./ai";
import type { MockCourse } from "./fixtures";
import { notKept } from "./notKept";

type ExplainApi = Pick<
  PageLampApi,
  | "explainWeek"
  | "explanationMaterials"
  | "savedExplanations"
  | "deleteExplanation"
  | "aiOutputLanguage"
  | "setAiOutputLanguage"
>;

const KEEP = 5;
const DAY = 24 * 60 * 60 * 1000;

/** pagelamp-core's looks_like_assessment: an assessment word, and no study word. */
export const ASSESSMENT_WORDS = [
  "assignment",
  "homework",
  "hw",
  "problem set",
  "pset",
  "quiz",
  "exam",
  "midterm",
  "mid term",
  "test",
  "lab report",
];
export const STUDY_WORDS = [
  "review",
  "practice",
  "solution",
  "solutions",
  "notes",
  "lecture",
  "slides",
  "preparation",
];

export function looksLikeAssessment(title: string): boolean {
  const words = title
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter((w) => w !== "");
  const joined = ` ${words.join(" ")} `;
  const has = (phrase: string) =>
    joined.includes(` ${phrase} `) || (phrase === "hw" && words.some((w) => /^hw\d+$/.test(w)));
  return ASSESSMENT_WORDS.some(has) && !STUDY_WORDS.some(has);
}

/**
 * The one left-out reason `ExplainOptions.include` brings back (the facade's
 * `LeftOutReason::includable`): a material that looks like graded work, once the student says it
 * isn't. Materials over the length limit stay out whatever `include` says.
 */
export const INCLUDABLE_REASON: LeftOutReason = "looks_like_assessment";

/**
 * What an explanation reads and leaves out, in pagelamp-core's order (left_out): no readable
 * text first (whatever the title says), then what looks like graded work unless included;
 * the first two readable materials fit the budget and the rest are left out for it, which
 * `include` doesn't change.
 */
export function selectMaterials(
  materials: MaterialView[],
  include: string[],
): { read: MaterialView[]; leftOut: LeftOutMaterial[] } {
  const leftOut: LeftOutMaterial[] = [];
  const readable: MaterialView[] = [];
  for (const m of materials) {
    if (m.text_status !== "ok") {
      leftOut.push({ material_id: m.id, title: m.title, reason: "no_text", includable: false });
    } else if (looksLikeAssessment(m.title) && !include.includes(m.id)) {
      leftOut.push({
        material_id: m.id,
        title: m.title,
        reason: INCLUDABLE_REASON,
        includable: true,
      });
    } else {
      readable.push(m);
    }
  }
  // The first two, in the week's order, stand in for the facade's length budget. An included
  // material gets no priority there (every candidate gets a fair share), so here neither: it
  // can come back over the length limit like any other.
  const read = readable.slice(0, 2);
  for (const m of readable.slice(2)) {
    leftOut.push({ material_id: m.id, title: m.title, reason: "over_budget", includable: false });
  }
  return { read, leftOut };
}

/** A graded-looking material the student included: the only kind `include` lifts. */
function lifts(m: MaterialView, include: string[]): boolean {
  return include.includes(m.id) && looksLikeAssessment(m.title);
}

/**
 * The week an explanation reads, as pagelamp-core's week_materials picks it: `week`, else the
 * course's default week, else the last 14 days.
 */
export function explanationWeek(
  c: MockCourse,
  requestedWeek: number | null,
  now: Date,
): { week: number | null; materials: MaterialView[] } {
  const week = requestedWeek ?? c.timeline.default_week ?? null;
  if (week !== null) return { week, materials: c.materials.filter((m) => m.week_hint === week) };
  const until = now.getTime();
  const since = until - 14 * DAY;
  const materials = c.materials.filter((m) => {
    const at = m.published_at ? Date.parse(m.published_at) : Number.NaN;
    return at >= since && at <= until;
  });
  return { week, materials };
}

/**
 * What an explanation of that week sends of `include`: the graded-looking materials it lifts and
 * reads (pagelamp-core's week_context_including). The estimate prices these, as the run does;
 * an id that names nothing there adds nothing.
 */
export function liftedIncludes(
  c: MockCourse,
  requestedWeek: number | null,
  include: string[],
  now: Date,
): string[] {
  const { materials } = explanationWeek(c, requestedWeek, now);
  return liftedOf(selectMaterials(materials, include).read, include);
}

/** Whether an explanation of that week has nothing to read (pagelamp-core's no_readable_materials). */
export function nothingToExplain(
  c: MockCourse,
  requestedWeek: number | null,
  include: string[],
  now: Date,
): boolean {
  const { materials } = explanationWeek(c, requestedWeek, now);
  return selectMaterials(materials, include).read.length === 0;
}

function liftedOf(read: MaterialView[], include: string[]): string[] {
  return read.filter((m) => lifts(m, include)).map((m) => m.id);
}

export function createExplainMock(deps: {
  now: () => Date;
  respond: <T>(value: T | (() => T), extraLatency?: number) => Promise<T>;
  step: () => Promise<void>;
  activity: MockActivity;
  /** `include`: the materials the run sends although they look like assessments. */
  gate: (
    courseId: string,
    week: number | null,
    include: string[],
    overrideBudget: boolean,
  ) => Promise<MockGatedRun>;
  /** Whether the run's backend is still set up (its provider can go while it runs). */
  backendExists: (backend: BackendRef) => Promise<boolean>;
  /** The courses there are now, hidden ones too (one can be removed while a run goes on). */
  courses: () => MockCourse[];
  findCourse: (courseId: string) => MockCourse;
}): ExplainApi & {
  cancel: (generationId: string) => void;
  stopCourse: (courseId: string, cloudOnly: boolean) => void;
  codexRuns: () => boolean;
  forget: () => number;
} {
  const { now, respond } = deps;
  const saved = new Map<string, WeeklyExplanation[]>();
  const cancelled = new Set<string>();
  /** The runs, by generation id. Not known to send to the cloud until their gate has passed. */
  const running = new Map<string, { courseId: string; cloud: boolean; codex: boolean }>();
  let language: "ui" | "course" = "ui";

  const key = (courseId: string, week: number | null) => `${courseId}#${week ?? "recent"}`;

  /** What an explanation would read, or the block no model choice changes (the facade's order). */
  function weekToRead(courseId: string, requestedWeek: number | null, include: string[]) {
    const c = deps.findCourse(courseId);
    const state = aiMaterialsState(c.course);
    if (c.course.hidden) {
      throw new ApiError("blocked", "The course is hidden.", { blocked: "course_hidden" });
    }
    if (state === "withheld_by_policy") {
      throw new ApiError("blocked", "The course's AI policy withholds its materials.", {
        blocked: "course_policy_prohibited",
      });
    }
    if (state === "turned_off") {
      throw new ApiError("blocked", "AI access is off for this course.", {
        blocked: "course_ai_turned_off",
      });
    }
    const { week, materials } = explanationWeek(c, requestedWeek, now());
    const { read, leftOut } = selectMaterials(materials, include);
    if (read.length === 0) {
      throw new ApiError("blocked", "No readable materials this week.", {
        blocked: "no_readable_materials",
      });
    }
    return { c, state, week, read, leftOut };
  }

  async function write(
    courseId: string,
    requestedWeek: number | null,
    generationId: string,
    include: string[],
    overrideBudget: boolean,
    onEvent: (event: GenEvent) => void,
  ): Promise<WeeklyExplanation> {
    const { c, state, week, read, leftOut } = weekToRead(courseId, requestedWeek, include);
    // Priced with what the run sends, as the facade's run checks its own prompt.
    const run = await deps.gate(c.course.id, week, liftedOf(read, include), overrideBudget);
    running.set(generationId, {
      courseId: c.course.id,
      cloud: !run.on_device,
      codex: run.backend.kind === "codex",
    });
    function fail(error: ApiError): never {
      onEvent({ type: "finished", ok: false });
      throw error;
    }
    const stop = () => {
      if (cancelled.has(generationId))
        fail(new ApiError("cancelled", "The explanation was stopped."));
    };
    // The facade's last store step: a course that is gone, or closed to this model since, gets no
    // explanation, however the run ends; its provider gone, nothing it brought back is kept. A
    // Stop or "Remove all AI data" meanwhile counts too.
    const kept = async () => {
      const there = await deps.backendExists(run.backend);
      const course = deps.courses().find((o) => o.course.id === c.course.id)?.course;
      if (course && !there) fail(notKept("the week was explained"));
      const open =
        course &&
        !course.hidden &&
        aiMaterialsState(course) === "readable" &&
        (run.on_device || materialSharing(course) === "allowed");
      if (!open) cancelled.add(generationId);
      stop();
    };

    onEvent({ type: "stage", stage: "building_context" });
    await deps.step();
    stop();
    const summary = {
      courses: [{ course_id: c.course.id, state, text_included: true }],
      left_out: leftOut,
      materials_included: read.length,
      materials_trimmed: 0,
    };
    onEvent({ type: "context", summary, input_tokens: 6_400 * read.length });
    // Who it runs on, nothing else of the gate's answer.
    const { backend_label, model, on_device } = run;
    onEvent({ type: "started", generation_id: generationId, backend_label, model, on_device });
    onEvent({ type: "stage", stage: "waiting_for_model" });
    await deps.step();
    stop();
    // The provider fails the request once it started (the "ai-errors" endpoint).
    if (run.failure) {
      await kept();
      fail(run.failure);
    }
    const usage = {
      input_tokens: 6_400 * read.length,
      cached_input_tokens: 0,
      output_tokens: 1_100,
    };
    onEvent({ type: "usage", usage });
    onEvent({ type: "stage", stage: "validating" });
    await deps.step();
    await kept();
    onEvent({ type: "finished", ok: true });

    const explanation: WeeklyExplanation = {
      meta: {
        backend_label: run.backend_label,
        model: run.model,
        on_device: run.on_device,
        created_at: now().toISOString(),
        generation_id: generationId,
        feature: "weekly_explanation",
        estimated: false,
        prompt_version: 1,
        usage,
        est_cost_micro_usd: run.on_device ? 0 : run.priced ? 3_100 : null,
        context: summary,
      },
      course_id: c.course.id,
      week,
      sections: read.map((m, i) => ({
        heading: m.title,
        paragraphs: [
          {
            text: `The key idea of **${m.title}** is how this week's topic builds on the last one.`,
            citations: [cite(m, i + 1, "p. 2")],
          },
          {
            text: "Work through the example at the end before the next lecture.",
            citations: [cite(m, i + 1, "p. 5")],
          },
        ],
      })),
      check_questions: read.map((m) => `What is the main point of ${m.title}?`),
      left_out: leftOut,
      stale: false,
      dropped_citations: 0,
      dropped_paragraphs: 0,
      cite_ai_use: c.course.ai_policy === "allowed_with_citation",
    };
    const list = saved.get(key(c.course.id, week)) ?? [];
    saved.set(key(c.course.id, week), [explanation, ...list].slice(0, KEEP));
    return explanation;
  }

  return {
    explainWeek: async (courseId, week, generationId, options, onEvent) => {
      if (running.has(generationId))
        throw new ApiError("busy", "This explanation is being written.");
      running.set(generationId, { courseId, cloud: false, codex: false });
      try {
        return await deps.activity.during("generation", { generation_id: generationId }, () =>
          write(
            courseId,
            week,
            generationId,
            options.include ?? [],
            options.override_budget ?? false,
            onEvent,
          ),
        );
      } finally {
        running.delete(generationId);
        cancelled.delete(generationId);
      }
    },
    // Whatever was answered about sharing them: titles only, nothing is sent.
    explanationMaterials: (courseId, week, include) =>
      respond(() =>
        weekToRead(courseId, week, include).read.map((m) => ({
          material_id: m.id,
          title: m.title,
          url: m.url ?? null,
          in_part: false,
        })),
      ),
    savedExplanations: (courseId, week) =>
      respond(() => {
        const c = deps.findCourse(courseId);
        if (week !== null && week !== undefined) return saved.get(key(c.course.id, week)) ?? [];
        // Like the facade: every week, newest first.
        return [...saved.entries()]
          .filter(([k]) => k.startsWith(`${c.course.id}#`))
          .flatMap(([, list]) => list)
          .sort((a, b) => b.meta.created_at.localeCompare(a.meta.created_at));
      }),
    deleteExplanation: (generationId) =>
      respond(() => {
        for (const [k, list] of saved) {
          const kept = list.filter((e) => e.meta.generation_id !== generationId);
          if (kept.length < list.length) {
            saved.set(k, kept);
            return;
          }
        }
        throw new ApiError("not_found", `There is no explanation ${generationId}.`);
      }),
    aiOutputLanguage: () => respond(language),
    setAiOutputLanguage: (next) =>
      respond(() => {
        language = next;
      }),
    cancel: (generationId) => {
      if (running.has(generationId)) cancelled.add(generationId);
    },
    /**
     * A course's AI settings changed: its explanations stop (the facade's stop_course_runs).
     * `cloudOnly` (an answer other than "allowed"): only those that send to the cloud.
     */
    stopCourse: (courseId, cloudOnly) => {
      for (const [id, r] of running) {
        if (r.courseId === courseId && (r.cloud || !cloudOnly)) cancelled.add(id);
      }
    },
    codexRuns: () => [...running.values()].some((r) => r.codex),
    // "Remove all AI data": the kept explanations go, and the output language is the default
    // again (an AI setting, as in the facade). How many explanations went.
    forget: () => {
      // Runs going on stop and keep nothing, as the facade's cancel_all.
      for (const id of running.keys()) cancelled.add(id);
      let removed = 0;
      for (const list of saved.values()) removed += list.length;
      saved.clear();
      language = "ui";
      return removed;
    },
  };
}

function cite(material: MaterialView, n: number, locator: string) {
  return {
    handle: `M${n}`,
    material_id: material.id,
    title: material.title,
    locator,
    url: material.url ?? null,
  };
}
