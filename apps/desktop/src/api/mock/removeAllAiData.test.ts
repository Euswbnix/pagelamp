import { describe, expect, it } from "vitest";
import type { GenEvent } from "../ai";
import type { PageLampApi } from "../client";
import { createMockApi, type MockOptions } from ".";

const NOW = new Date(2026, 8, 29, 10, 0); // Tuesday 2026-09-29
const COURSE = "canvas:canvas.demo.test/course/205"; // "proposals": week 4 has one material
const FITTED = "canvas:canvas.demo.test/course/332";
const READABLE = "folder:demo-courses/course/DEMO101";
const UNLABELLED = "canvas:canvas.demo.test/course/240";

const options = { latencyMs: 0, syncStepMs: 0, now: () => NOW, scenario: "proposals" as const };

/** The mock with each course's materials allowed for a model in the cloud. */
async function allowedApi(o: MockOptions = options): Promise<PageLampApi> {
  const api = createMockApi(o);
  for (const { course } of await api.listCourses())
    await api.setCourseMaterialSharing(course.id, "allowed");
  return api;
}

describe("mock “Remove all AI data”, as the facade's store does it", () => {
  it("drops explanations, notes and plan drafts, and the AI settings they use", async () => {
    const baseline = (await (await allowedApi()).removeAllAiData()).generations_removed;
    const api = await allowedApi();
    await api.explainWeek(COURSE, 4, "ex-1", {}, () => {});
    await api.setAiOutputLanguage("course");
    await api.writeWeeklyNote("note-1", {}, () => {});
    await api.setPrepareWeeklyNoteOnMonday(true);
    await api.generateStudyPlan({}, "plan-1", () => {});
    await api.generateStudyPlan({}, "plan-2", () => {});
    const accepted = await api.acceptStudyPlan("plan-1");

    const report = await api.removeAllAiData();
    // The explanation, the note and both drafts, besides what the scenario's readings left.
    expect(report.generations_removed).toBe(baseline + 4);
    expect(await api.savedExplanations(COURSE, 4)).toEqual([]);
    expect(await api.aiOutputLanguage()).toBe("ui");
    expect(await api.weeklyNotes()).toEqual([]);
    expect((await api.weeklyNoteSettings()).prepare_on_monday).toBe(false);
    await expect(api.acceptStudyPlan("plan-2")).rejects.toMatchObject({ kind: "not_found" });
    // The plan in use stays, with its label, no longer linked to its draft.
    expect(await api.latestStudyPlan()).toEqual({ ...accepted, generation_id: null });
  });

  it("stops the runs going on, which then keep nothing", async () => {
    const api = await allowedApi({ ...options, syncStepMs: 20 });
    const started = new Set<string>();
    const note = (id: string) => (e: GenEvent) => {
      if (e.type === "started") started.add(id);
    };
    const explaining = api.explainWeek(COURSE, 4, "ex-1", {}, note("ex-1"));
    const writing = api.writeWeeklyNote("note-1", {}, note("note-1"));
    const planning = api.generateStudyPlan({}, "plan-1", note("plan-1"));
    // Once all three are past the gate (their model asked).
    await new Promise<void>((resolve) => {
      const check = () => (started.size === 3 ? resolve() : setTimeout(check, 1));
      check();
    });
    // Awaited one after another, a later one could fail before anything listened to it.
    const stopped = Promise.all(
      [explaining, writing, planning].map((run) =>
        expect(run).rejects.toMatchObject({ kind: "cancelled" }),
      ),
    );
    await api.removeAllAiData();
    await stopped;
    expect(await api.savedExplanations(COURSE, 4)).toEqual([]);
    expect(await api.weeklyNotes()).toEqual([]);
    await expect(api.acceptStudyPlan("plan-1")).rejects.toMatchObject({ kind: "not_found" });
  });

  it("is refused while Codex writes, whatever the feature: nothing stops, nothing goes", async () => {
    const runs = {
      explanation: (api: PageLampApi, on: (e: GenEvent) => void) =>
        api.explainWeek(READABLE, null, "run-1", {}, on),
      note: (api: PageLampApi, on: (e: GenEvent) => void) => api.writeWeeklyNote("run-1", {}, on),
      plan: (api: PageLampApi, on: (e: GenEvent) => void) => api.generateStudyPlan({}, "run-1", on),
    };
    for (const [kind, start] of Object.entries(runs)) {
      const api = await allowedApi({ ...options, syncStepMs: 20, scenario: "codex-plus" });
      let begun = () => {};
      const started = new Promise<void>((resolve) => {
        begun = resolve;
      });
      const run = start(api, (e) => {
        if (e.type === "started") begun();
      });
      await started;
      await expect(api.removeAllAiData(), kind).rejects.toMatchObject({
        kind: "busy",
        message: expect.stringMatching(/^Codex is in use/),
      });
      expect((await run).meta.generation_id).toBe("run-1");
      expect((await api.codexStatus()).login.state).toBe("chatgpt");
      await api.removeAllAiData();
      expect((await api.codexStatus()).login.state).toBe("signed_out");
    }
  });

  it("stops the calendar readings going on, a batch's next courses too", async () => {
    const proposals = async (api: PageLampApi) =>
      (await api.courseCalendar(UNLABELLED)).proposals.map((p) => p.origin);
    const slow = { ...options, syncStepMs: 20 };

    const one = await allowedApi(slow);
    let begun = () => {};
    let started = new Promise<void>((resolve) => {
      begun = resolve;
    });
    const reading = one.readCourseCalendar(UNLABELLED, "gen-1", { override_budget: false }, (e) => {
      if (e.type === "started") begun();
    });
    await started;
    await one.removeAllAiData();
    await expect(reading).rejects.toMatchObject({ kind: "cancelled" });
    expect(await proposals(one)).toEqual(["scan"]);

    const all = await allowedApi(slow);
    started = new Promise<void>((resolve) => {
      begun = resolve;
    });
    const batch = all.readCourseCalendars(
      [UNLABELLED, FITTED],
      "batch-1",
      { override_budget: false },
      (e) => {
        if (e.type === "gen" && e.event.type === "started") begun();
      },
    );
    await started;
    await all.removeAllAiData();
    expect(await batch).toEqual([
      {
        course_id: UNLABELLED,
        passing: false,
        blocked: null,
        error: "cancelled",
        model_error: null,
        not_tried: false,
        proposal_id: null,
        retry_after_secs: null,
      },
    ]);
    expect(await proposals(all)).toEqual(["scan"]);
  });
});

describe("mock: a provider removed while its run goes on", () => {
  it("keeps nothing the run brought back", async () => {
    // "ai-errors": the provider fails each run, which says nothing once it's gone.
    const cases = [
      { scenario: "proposals", course: COURSE, week: 4, read: true },
      { scenario: "ai-errors", course: READABLE, week: null, read: false },
    ] as const;
    for (const { scenario, course, week, read } of cases) {
      const api = await allowedApi({ ...options, syncStepMs: 20, scenario });
      const choice = (await api.aiStatus()).features.find((f) => f.choice)?.choice;
      if (choice?.backend.kind !== "provider") throw new Error("no provider");
      if (!read) await api.acknowledgeUnpricedModel(choice.backend, choice.model);
      const events = new Map<string, GenEvent[]>();
      let begun = () => {};
      const started = new Promise<void>((resolve) => {
        begun = resolve;
      });
      const on = (id: string) => (e: GenEvent) => {
        events.set(id, [...(events.get(id) ?? []), e]);
        if ([...events.keys()].filter((run) => types(run).includes("started")).length === 3)
          begun();
      };
      const types = (id: string) => (events.get(id) ?? []).map((e) => e.type);
      const runs = [
        api.explainWeek(course, week, "ex-1", {}, on("ex-1")),
        api.writeWeeklyNote("note-1", {}, on("note-1")),
        api.generateStudyPlan({}, "plan-1", on("plan-1")),
      ];
      const settled = Promise.allSettled(runs);
      await started;
      await api.removeModelProvider(choice.backend.provider_id);
      for (const result of await settled) {
        expect(result).toMatchObject({
          status: "rejected",
          reason: { kind: "cancelled", message: expect.stringMatching(/wasn't kept\.$/) },
        });
      }
      for (const id of ["ex-1", "note-1", "plan-1"]) {
        // With an answer: read to the end, not stopped.
        expect(types(id).includes("usage")).toBe(read);
        expect(events.get(id)?.at(-1)).toEqual({ type: "finished", ok: false });
      }
      expect(await api.savedExplanations(course, week)).toEqual([]);
      expect(await api.weeklyNotes()).toEqual([]);
      await expect(api.acceptStudyPlan("plan-1")).rejects.toMatchObject({ kind: "not_found" });
    }
  });

  it("says so too when a course was hidden meanwhile, as the facade's last step does", async () => {
    const runs = {
      note: (api: PageLampApi, on: (e: GenEvent) => void) => api.writeWeeklyNote("run-1", {}, on),
      plan: (api: PageLampApi, on: (e: GenEvent) => void) => api.generateStudyPlan({}, "run-1", on),
    };
    for (const [kind, start] of Object.entries(runs)) {
      const api = await allowedApi({ ...options, syncStepMs: 20 });
      const choice = (await api.aiStatus()).features.find((f) => f.choice)?.choice;
      if (choice?.backend.kind !== "provider") throw new Error("no provider");
      let begun = () => {};
      const started = new Promise<void>((resolve) => {
        begun = resolve;
      });
      const run = expect(
        start(api, (e) => {
          if (e.type === "started") begun();
        }),
        kind,
      ).rejects.toMatchObject({
        kind: "cancelled",
        message: expect.stringMatching(/wasn't kept\.$/),
      });
      await started;
      await api.setCourseHidden(COURSE, true);
      await api.removeModelProvider(choice.backend.provider_id);
      await run;
    }
  });
});
