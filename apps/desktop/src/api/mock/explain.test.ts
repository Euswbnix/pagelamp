import { describe, expect, it } from "vitest";
import type { GenEvent } from "../ai";
import type { PageLampApi } from "../client";
import type { MaterialView } from "../types";
import { createMockApi } from ".";
import { selectMaterials } from "./explain";

const fast = { latencyMs: 0, syncStepMs: 0, scenario: "proposals" as const };
const COURSE = "canvas:canvas.demo.test/course/205"; // week 4 has a readable material

/** Sets up the Ollama on this computer, its models here and in the cloud ("-cloud"). */
async function addOllama(api: PageLampApi) {
  const { provider_id } = await api.addModelProvider("ollama", null, null);
  const ollama = { kind: "provider", provider_id } as const;
  for (const here of [true, false]) {
    const [facts] = await api.modelDisclosure(ollama, here);
    await api.acknowledgeModelDisclosure(ollama, here, facts.version);
  }
  const use = (model: string) =>
    api.setFeatureModel("weekly_explanation", { backend: ollama, model, effort: "lowest" });
  return { ollama, use };
}

describe("mock weekly explanations", () => {
  it("explains a week with every paragraph cited, and keeps it", async () => {
    const api = createMockApi(fast);
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const types: string[] = [];
    const explanation = await api.explainWeek(COURSE, null, "ex-1", {}, (e) => types.push(e.type));
    expect(types).toEqual(["stage", "context", "started", "stage", "usage", "stage", "finished"]);
    expect(explanation.week).toBe(4);
    for (const section of explanation.sections) {
      for (const paragraph of section.paragraphs)
        expect(paragraph.citations.length).toBeGreaterThan(0);
    }
    expect(explanation.check_questions.length).toBeGreaterThan(0);
    expect((await api.savedExplanations(COURSE, 4)).map((e) => e.meta.generation_id)).toEqual([
      "ex-1",
    ]);
    await api.explainWeek(COURSE, 4, "ex-2", {}, () => {});
    expect((await api.savedExplanations(COURSE, null)).map((e) => e.meta.generation_id)).toEqual([
      "ex-2",
      "ex-1",
    ]);
  });

  it("is blocked with the course's reason, and stops when asked", async () => {
    const demo = createMockApi({ ...fast, scenario: "demo" });
    await expect(
      demo.explainWeek("folder:demo-courses/course/DEMO310", null, "g", {}, () => {}),
    ).rejects.toMatchObject({ kind: "blocked", blocked: "course_policy_prohibited" });

    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const running = api.explainWeek(COURSE, null, "ex-3", {}, () => {});
    await new Promise((resolve) => setTimeout(resolve, 5));
    await api.cancelGeneration("ex-3");
    await expect(running).rejects.toMatchObject({ kind: "cancelled" });
  });

  it("keeps the output language", async () => {
    const api = createMockApi(fast);
    expect(await api.aiOutputLanguage()).toBe("ui");
    await api.setAiOutputLanguage("course");
    expect(await api.aiOutputLanguage()).toBe("course");
  });
});

describe("mock weekly explanations: question (b), as for a reading", () => {
  /** Resolves once the run's events include `type`. */
  function once(events: GenEvent[], type: GenEvent["type"]) {
    return new Promise<void>((resolve) => {
      const check = () => (events.some((e) => e.type === type) ? resolve() : setTimeout(check, 1));
      check();
    });
  }

  it("explains a course with a cloud model only once it is answered “allowed”", async () => {
    const api = createMockApi(fast);
    for (const answer of [null, "not_sure", "not_allowed"] as const) {
      if (answer) await api.setCourseMaterialSharing(COURSE, answer);
      const events: GenEvent[] = [];
      const blocked = `material_sharing_${answer ?? "unanswered"}`;
      await expect(
        api.explainWeek(COURSE, 4, `ex-${answer}`, {}, (e) => events.push(e)),
      ).rejects.toMatchObject({ kind: "blocked", blocked });
      expect(events.map((e) => e.type)).not.toContain("started");
    }
    await api.setCourseMaterialSharing(COURSE, "allowed");
    await expect(api.explainWeek(COURSE, 4, "ex-yes", {}, () => {})).resolves.toMatchObject({
      week: 4,
    });
  });

  it.each(["not_sure", "not_allowed"] as const)(
    "stops one under way when the answer becomes %s, and keeps nothing of it",
    async (answer) => {
      const api = createMockApi({ ...fast, syncStepMs: 20 });
      await api.setCourseMaterialSharing(COURSE, "allowed");
      const events: GenEvent[] = [];
      const run = api.explainWeek(COURSE, 4, "ex-1", {}, (e) => events.push(e));
      const ended = expect(run).rejects.toMatchObject({ kind: "cancelled" });
      await once(events, "started");
      await api.setCourseMaterialSharing(COURSE, answer);
      await ended;
      expect(await api.savedExplanations(COURSE, 4)).toEqual([]);
    },
  );

  it("lets one by a model on this computer go on, whatever the answer becomes", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await (await addOllama(api)).use("qwen3.5:9b");
    const events: GenEvent[] = [];
    const run = api.explainWeek(COURSE, 4, "ex-1", {}, (e) => events.push(e));
    await once(events, "started");
    await api.setCourseMaterialSharing(COURSE, "not_allowed");
    await expect(run).resolves.toMatchObject({ week: 4 });
  });

  it("keeps nothing of a course removed meanwhile", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 150 });
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const events: GenEvent[] = [];
    const run = api.explainWeek(COURSE, 4, "ex-1", {}, (e) => events.push(e));
    const ended = expect(run).rejects.toMatchObject({ kind: "cancelled" });
    await once(events, "started");
    const { removed } = await api.removeCourses([COURSE], {
      keep_downloaded_files: false,
      delete_pre_update_backup: false,
      purge_now: false,
    });
    await ended;
    await api.restoreCourse(removed[0]?.removed_id ?? "");
    expect(await api.savedExplanations(COURSE, 4)).toEqual([]);
  });
});

describe("mock weekly explanations: what would be sent", () => {
  const DEMO101 = "folder:demo-courses/course/DEMO101"; // "ai-key": week 4 has a graded-looking one

  it("lists what an explanation reads, whatever is answered, and starts nothing", async () => {
    const api = createMockApi({ ...fast, scenario: "ai-key" });
    const titles = async (include: string[]) =>
      (await api.explanationMaterials(DEMO101, 4, include)).map((m) => m.title);
    const graded = (await api.weekMaterials(DEMO101, 4)).materials.find((m) =>
      m.title.startsWith("Assignment 4"),
    );
    if (!graded) throw new Error("week 4 has Assignment 4");
    for (const answer of ["unanswered", "not_sure", "not_allowed", "allowed"] as const) {
      await api.setCourseMaterialSharing(DEMO101, answer);
      for (const include of [[], [graded.id]]) {
        const listed = await titles(include);
        expect(listed.includes(graded.title)).toBe(include.length > 0);
        if (answer !== "allowed") continue;
        const written = await api.explainWeek(
          DEMO101,
          4,
          `e${include.length}`,
          { include },
          () => {},
        );
        expect(written.sections.map((s) => s.heading)).toEqual(listed);
      }
    }
    expect((await api.activity()).items).toEqual([]);
  });

  it("is blocked with the course's reason", async () => {
    const api = createMockApi({ ...fast, scenario: "ai-key" });
    for (const [course, week, blocked] of [
      ["folder:demo-courses/course/DEMO310", null, "course_policy_prohibited"],
      ["canvas:canvas.demo.test/course/99", null, "course_hidden"],
      ["canvas:canvas.demo.test/course/205", 4, "no_readable_materials"],
    ] as const) {
      await expect(api.explanationMaterials(course, week, [])).rejects.toMatchObject({
        kind: "blocked",
        blocked,
      });
    }
  });
});

describe("mock weekly explanations: priced as the facade bills them", () => {
  it("is free here, has no price in the cloud through a server here, is priced with a key", async () => {
    const api = createMockApi(fast);
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const cost = async (id: string) =>
      (await api.explainWeek(COURSE, 4, id, {}, () => {})).meta.est_cost_micro_usd;
    expect(await cost("key")).toBe(3_100);
    const { ollama, use } = await addOllama(api);
    await use("qwen3.5:9b");
    expect(await cost("here")).toBe(0);
    await use("gpt-oss:120b-cloud");
    await api.acknowledgeUnpricedModel(ollama, "gpt-oss:120b-cloud");
    expect(await cost("cloud")).toBeNull();
  });
});

describe("the mock's left-out list, in the facade's order", () => {
  const material = (id: string, title: string, text: "ok" | "not_downloaded") =>
    ({ id, title, text_status: text }) as MaterialView;

  it("says no text for a graded-looking material without text, include or not", () => {
    const week = [
      material("quiz", "Quiz 3", "not_downloaded"),
      material("ps", "Problem set 4", "ok"),
      material("slides", "Week 4 slides", "ok"),
    ];
    for (const include of [[], ["quiz"]]) {
      const { read, leftOut } = selectMaterials(week, include);
      expect(leftOut.find((m) => m.material_id === "quiz")?.reason).toBe("no_text");
      expect(read.map((m) => m.id)).not.toContain("quiz");
    }
    // The readable graded-looking one comes back with include.
    expect(selectMaterials(week, []).leftOut.find((m) => m.material_id === "ps")?.reason).toBe(
      "looks_like_assessment",
    );
    expect(selectMaterials(week, ["ps"]).read.map((m) => m.id)).toEqual(["ps", "slides"]);
  });
});
