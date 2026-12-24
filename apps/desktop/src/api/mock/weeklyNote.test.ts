import { describe, expect, it, vi } from "vitest";
import type { ApiError } from "../errors";
import { createMockApi } from ".";
import { isDeadline } from "./weeklyNote";

const MONDAY = new Date(2026, 8, 28, 10, 0); // Monday 2026-09-28
const TUESDAY = new Date(2026, 8, 29, 10, 0);
const fast = { latencyMs: 0, syncStepMs: 0 };
const openai = { kind: "provider", provider_id: "openai" } as const;
const REMOVE = {
  keep_downloaded_files: false,
  delete_pre_update_backup: false,
  purge_now: false,
};

/** OpenAI with a key, its disclosure read, chosen for the weekly note. */
async function withNoteModel(api: ReturnType<typeof createMockApi>) {
  await api.addModelProvider("openai", null, "sk-demo-key-7731");
  const version = (await api.aiStatus()).backends[0]?.disclosure.version ?? 0;
  await api.acknowledgeAiDisclosure(openai, version);
  await api.setFeatureModel("weekly_note", {
    backend: openai,
    model: "gpt-5.4-mini",
    effort: "lowest",
  });
}

describe("mock weekly note", () => {
  it("writes a note from structure with the run's events, keeps the last 5, deletes one", async () => {
    const api = createMockApi({ ...fast, scenario: "ai-key", now: () => TUESDAY });
    const types: string[] = [];
    const note = await api.writeWeeklyNote("n-1", {}, (e) => types.push(e.type));
    expect(types).toEqual(["stage", "context", "started", "stage", "usage", "stage", "finished"]);
    expect(note.automatic).toBe(false);
    expect(note).toMatchObject({ from: "2026-09-29", to: "2026-10-06" });
    expect(note.focus.length).toBeLessThanOrEqual(3);
    expect(note.meta.feature).toBe("weekly_note");
    // Structure only: no material text is read.
    expect(note.meta.context?.materials_included).toBe(0);
    for (let i = 2; i <= 6; i++) await api.writeWeeklyNote(`n-${i}`, {}, () => {});
    const kept = (await api.weeklyNotes()).map((n) => n.meta.generation_id);
    expect(kept).toEqual(["n-6", "n-5", "n-4", "n-3", "n-2"]);
    await api.deleteWeeklyNote("n-4");
    expect((await api.weeklyNotes()).map((n) => n.meta.generation_id)).not.toContain("n-4");
    await expect(api.deleteWeeklyNote("n-4")).rejects.toMatchObject({ kind: "not_found" });
  });

  it("covers the day it is written and the 7 after it, on every weekday", async () => {
    for (const [today, from, to] of [
      [MONDAY, "2026-09-28", "2026-10-05"],
      [new Date(2026, 9, 1, 23, 50), "2026-10-01", "2026-10-08"], // a Thursday
      [new Date(2026, 9, 3, 0, 10), "2026-10-03", "2026-10-10"], // a Saturday
      [new Date(2026, 9, 4, 10, 0), "2026-10-04", "2026-10-11"], // a Sunday
    ] as const) {
      const api = createMockApi({ ...fast, scenario: "ai-key", now: () => today });
      const note = await api.writeWeeklyNote("n-1", {}, () => {});
      expect(note).toMatchObject({ from, to });
      expect(note.text).not.toMatch(/this week|today|tomorrow/i);
    }
  });

  it("is about deadlines to the end of its last day, and no classes", async () => {
    for (const today of [28, 31, 33, 34]) {
      // Monday, Thursday, Saturday and Sunday; the last day's evening is over 7 × 24 hours away.
      // The courses are those of 6 days before, so that one is due on that evening.
      let now = new Date(2026, 8, today - 6, 9, 0);
      const api = createMockApi({ ...fast, scenario: "ai-key", now: () => now });
      now = new Date(2026, 8, today, 9, 0);
      // (Like the note: no classes, and nothing done.)
      const listed = (await api.listDeadlines(null, 9, 0)).filter(
        (d) => d.kind !== "class_event" && !d.done,
      );
      const last = new Date(2026, 8, today + 8).getTime();
      const due = listed.filter((d) => new Date(d.due_at ?? d.starts_at ?? 0).getTime() < last);
      expect(Date.parse(due.at(-1)?.due_at ?? "")).toBeGreaterThan(now.getTime() + 7 * 86_400_000);
      const note = await api.writeWeeklyNote("n-1", {}, () => {});
      expect(note.focus.map((f) => f.text)).toEqual(
        due.slice(0, 3).map((d) => `Get ahead on ${d.title} before it's due.`),
      );
      expect(note.text).toContain(`${due.length} deadlines`);
    }
  });

  it("counts as a deadline what the facade does (deadline_kind)", async () => {
    const api = createMockApi({ ...fast, now: () => MONDAY });
    const listed = await api.listDeadlines(null, 21, 0);
    const lecture = listed.find((d) => d.kind === "class_event");
    const due = listed.find((d) => d.kind === "assignment_due");
    if (!lecture || !due) throw new Error("no lecture or assignment");
    expect([lecture, due].map(isDeadline)).toEqual([false, true]);

    const entry = (uid: string, title: string, dueAt: string | null = "2026-09-29T23:59:00Z") => ({
      ...lecture,
      id: `ical:demo/event/${uid}`,
      source_id: "ical:demo",
      title,
      starts_at: null,
      due_at: dueAt,
    });
    const allDay = "2026-09-30T03:59:59Z";
    for (const [event, counts] of [
      [entry("event-assignment-1", "Essai 1", allDay), true],
      [entry("event-assignment-override-1", "Lab 3"), true],
      [entry("event-sub-assignment-1", "Lab 3"), true],
      [entry("1", "Field report"), true],
      [entry("1", "Midterm 1", allDay), true],
      [{ ...entry("1", "Midterm 1", null), starts_at: allDay }, true],
      [{ ...lecture, title: "Midterm 1" }, true],
      // An all-day entry, one that only begins then, a class, and entries of Canvas's calendar.
      [entry("1", "Open house", allDay), false],
      [{ ...entry("1", "Seminar 7", null), starts_at: allDay }, false],
      [entry("event-calendar-event-1", "Guest talk"), false],
      [
        {
          ...entry("1", "Lecture 8"),
          id: "canvas:lms.example.edu/planner/calendar_event/1",
          source_id: "canvas:lms.example.edu",
        },
        false,
      ],
      [{ ...entry("1", "Field report"), kind: "other" as const }, false],
    ] as const) {
      expect({ event, counts: isDeadline(event) }).toEqual({ event, counts });
    }

    // Without a course, what may be the student's own stays out.
    const own = { course_id: null, course_code: null, course_name: null };
    expect(isDeadline({ ...entry("event-assignment-1", "Lab 3"), ...own })).toBe(true);
    expect(isDeadline({ ...entry("1", "Midterm 1"), ...own })).toBe(true);
    expect(isDeadline({ ...entry("1", "Pick up the parcel"), ...own })).toBe(false);
    // Its kind can come from its description ("Payment due at the desk"): the title counts.
    const named = (title: string) => ({ ...entry("1", title), ...own, kind: due.kind });
    expect(["Dentist", "Lab 3 due"].map((title) => isDeadline(named(title)))).toEqual([
      false,
      true,
    ]);
    // Canvas says what the student keeps for themselves.
    const exam = { ...entry("event-calendar-event-1", "Eye exam"), kind: "exam" as const };
    const planned = {
      ...exam,
      id: "canvas:demo/planner/calendar_event/1",
      source_id: "canvas:demo",
    };
    expect([exam, planned].map(isDeadline)).toEqual([true, true]);
    expect([exam, planned].map((event) => isDeadline({ ...event, ...own }))).toEqual([
      false,
      false,
    ]);
    // Its feed says it in the address, also for one the student put a course's name behind.
    const inCalendar = (context: string) => ({
      ...exam,
      url: `https://lms.example.edu/calendar?include_contexts=${context}&month=10&year=2026`,
    });
    expect(["user_1", "course_101", "group_5"].map((c) => isDeadline(inCalendar(c)))).toEqual([
      false,
      true,
      true,
    ]);
    expect(isDeadline({ ...inCalendar("course_101"), ...own })).toBe(true);
    // A page with a to-do date counts in its course, the student's own note nowhere.
    const page = { ...due, kind: "planner_item" as const };
    expect([page, { ...page, ...own }].map(isDeadline)).toEqual([true, false]);
    const note = { ...page, id: "canvas:demo/planner/planner_note/1", source_id: "canvas:demo" };
    expect([note, { ...note, ...own }].map(isDeadline)).toEqual([false, false]);
  });

  it("blocks days with nothing to write about before the click, after no model chosen", async () => {
    // Only past courses: no active course, no deadline in the next 7 days, no plan item.
    const api = createMockApi({ ...fast, scenario: "all-past" });
    expect((await api.estimateGeneration({ feature: "weekly_note" })).would_block).toBe(
      "no_model_chosen",
    );
    await expect(api.writeWeeklyNote("n-0", {}, () => {})).rejects.toMatchObject({
      kind: "blocked",
      blocked: "no_model_chosen",
    } satisfies Partial<ApiError>);
    await withNoteModel(api);
    expect(await api.estimateGeneration({ feature: "weekly_note" })).toMatchObject({
      would_block: "nothing_to_write",
      micro_usd_upper: null,
      input_tokens: 0,
    });
    await expect(api.writeWeeklyNote("n-1", {}, () => {})).rejects.toMatchObject({
      kind: "blocked",
      blocked: "nothing_to_write",
    } satisfies Partial<ApiError>);
    expect(await api.weeklyNotes()).toEqual([]);
  });

  it("doesn't ask for Monday's note with nothing to write about, and keeps that Monday's try", async () => {
    const api = createMockApi({ ...fast, scenario: "all-past", now: () => MONDAY });
    await withNoteModel(api);
    await api.setPrepareWeeklyNoteOnMonday(true);
    expect((await api.startupTasks()).prepare_weekly_note).toBe(false);
    await expect(
      api.writeWeeklyNote("auto-1", { automatic: true }, () => {}),
    ).rejects.toMatchObject({ kind: "invalid" });
    // Later that Monday a course counts as current again: the note is due, its try unused.
    const [course] = await api.listCourses();
    if (!course) throw new Error("all-past has courses");
    await api.keepCourseCurrent(course.course.id, null);
    expect((await api.startupTasks()).prepare_weekly_note).toBe(true);
    const note = await api.writeWeeklyNote("auto-2", { automatic: true }, () => {});
    expect(note.automatic).toBe(true);
    expect((await api.startupTasks()).prepare_weekly_note).toBe(false);
  });

  it("lets Monday's note be prepared only with an API key or a model on this computer", async () => {
    const key = createMockApi({ ...fast, scenario: "ai-key" });
    expect(await key.weeklyNoteSettings()).toEqual({
      prepare_on_monday: false,
      prepare_on_monday_allowed: true,
      cut_off_on: null,
    });
    expect((await key.setPrepareWeeklyNoteOnMonday(true)).prepare_on_monday).toBe(true);
    const local = createMockApi({ ...fast, scenario: "ai-local" });
    expect((await local.weeklyNoteSettings()).prepare_on_monday_allowed).toBe(true);
    const plan = createMockApi({ ...fast, scenario: "codex-plus" });
    expect((await plan.weeklyNoteSettings()).prepare_on_monday_allowed).toBe(false);
    await expect(plan.setPrepareWeeklyNoteOnMonday(true)).rejects.toMatchObject({
      kind: "invalid",
    });
    // Turning it off always works.
    expect((await plan.setPrepareWeeklyNoteOnMonday(false)).prepare_on_monday).toBe(false);
  });

  it("asks for Monday's note once a Monday: the try counts as it starts", async () => {
    let clock = MONDAY;
    const api = createMockApi({ ...fast, scenario: "ai-key", now: () => clock });
    await api.setPrepareWeeklyNoteOnMonday(true);
    expect((await api.startupTasks()).prepare_weekly_note).toBe(true);
    const note = await api.writeWeeklyNote("auto-1", { automatic: true }, () => {});
    expect(note.automatic).toBe(true);
    expect((await api.startupTasks()).prepare_weekly_note).toBe(false);
    // A second automatic run isn't due any more.
    await expect(
      api.writeWeeklyNote("auto-2", { automatic: true }, () => {}),
    ).rejects.toMatchObject({ kind: "invalid" });
    clock = TUESDAY;
    expect((await api.startupTasks()).prepare_weekly_note).toBe(false);
    clock = new Date(2026, 9, 5, 9, 0); // the next Monday
    expect((await api.startupTasks()).prepare_weekly_note).toBe(true);
  });

  it("lists a note run in activity while it runs, so an install waits for it", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 20, scenario: "ai-key" });
    const run = api.writeWeeklyNote("n-1", {}, () => {});
    expect((await api.activity()).items).toMatchObject([
      { kind: "generation", generation_id: "n-1" },
    ]);
    await run;
    expect((await api.activity()).items).toEqual([]);
  });

  it("saves nothing once one of its courses was hidden or removed meanwhile", async () => {
    for (const leave of ["hide", "remove"] as const) {
      const api = createMockApi({
        ...fast,
        syncStepMs: 150,
        scenario: "ai-key",
        now: () => TUESDAY,
      });
      const course = "folder:demo-courses/course/DEMO101";
      const types: string[] = [];
      const run = api.writeWeeklyNote("n-1", {}, (e) => types.push(e.type));
      const ended = expect(run).rejects.toMatchObject({ kind: "cancelled" });
      await vi.waitFor(() => expect(types).toContain("started"), { interval: 1 });
      if (leave === "hide") await api.setCourseHidden(course, true);
      else await api.removeCourses([course], REMOVE);
      await ended;
      expect(await api.weeklyNotes()).toEqual([]);
    }
  });

  it("writes about a course that isn't active for its deadlines this week, and checks it too", async () => {
    const course = "folder:demo-courses/course/DEMO101";
    // It ended by its dates, but a problem set and a quiz are still due this week.
    const ended = async (options: { syncStepMs: number }) => {
      const api = createMockApi({ ...fast, ...options, scenario: "ai-key", now: () => TUESDAY });
      await api.setCourseDates(course, {
        first_class: "2026-01-12",
        last_class: "2026-04-10",
        exams_end: "2026-04-24",
        breaks: [],
      });
      const found = (await api.listCourses()).find((c) => c.course.id === course);
      expect(found?.lifecycle.is_active).toBe(false);
      return api;
    };
    const note = await (await ended({ syncStepMs: 0 })).writeWeeklyNote("n-1", {}, () => {});
    expect(note.meta.context?.courses).toContainEqual({
      course_id: course,
      state: "readable",
      text_included: false,
    });

    for (const leave of ["hide", "remove"] as const) {
      const api = await ended({ syncStepMs: 150 });
      const types: string[] = [];
      const run = api.writeWeeklyNote("n-2", {}, (e) => types.push(e.type));
      const stopped = expect(run).rejects.toMatchObject({ kind: "cancelled" });
      await vi.waitFor(() => expect(types).toContain("started"), { interval: 1 });
      if (leave === "hide") await api.setCourseHidden(course, true);
      else await api.removeCourses([course], REMOVE);
      await stopped;
      expect(await api.weeklyNotes()).toEqual([]);
    }
  });

  it("saves nothing once a course it has only a plan item of was hidden or removed", async () => {
    const course = "folder:demo-courses/course/DEMO101";
    for (const leave of ["stay", "hide", "remove"] as const) {
      let clock = TUESDAY;
      const api = createMockApi({
        ...fast,
        syncStepMs: 150,
        scenario: "ai-key",
        now: () => clock,
      });
      // Ended, its last deadline over, and planned for today all the same.
      clock = new Date(2026, 9, 13, 10, 0);
      await api.setCourseDates(course, {
        first_class: "2026-01-12",
        last_class: "2026-04-10",
        exams_end: "2026-04-24",
        breaks: [],
      });
      await api.generateStudyPlan({ courses: [course] }, "p-1", () => {});
      const { plan } = await api.acceptStudyPlan("p-1");
      expect(plan.items.some((i) => i.date === "2026-10-13" && i.course_id === course)).toBe(true);
      const types: string[] = [];
      const run = api
        .writeWeeklyNote("n-1", {}, (e) => types.push(e.type))
        .then(
          (note) => note.meta.context?.courses.map((c) => c.course_id),
          (e: ApiError) => e.kind,
        );
      await vi.waitFor(() => expect(types).toContain("started"), { interval: 1 });
      if (leave === "hide") await api.setCourseHidden(course, true);
      if (leave === "remove") await api.removeCourses([course], REMOVE);
      if (leave === "stay") expect(await run).not.toContain(course);
      else expect(await run).toBe("cancelled");
      expect(await api.weeklyNotes()).toHaveLength(leave === "stay" ? 1 : 0);
    }
  });

  it("stops a run with Stop, and saves nothing", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 20, scenario: "ai-key" });
    const run = api.writeWeeklyNote("n-1", {}, () => {}).catch((e) => e as ApiError);
    await api.cancelGeneration("n-1");
    expect(((await run) as ApiError).kind).toBe("cancelled");
    expect(await api.weeklyNotes()).toEqual([]);
  });
});
