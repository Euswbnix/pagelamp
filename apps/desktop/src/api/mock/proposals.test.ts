import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { calendarToInput } from "@/lib/calendarInput";
import type { GenEvent } from "../ai";
import type { CalendarRunOutcome } from "../types";
import { createMockApi } from ".";

const NOW = new Date(2026, 8, 28, 10, 0); // Monday 2026-09-28
const fast = { latencyMs: 0, syncStepMs: 0, now: () => NOW, scenario: "proposals" as const };
const FITTED = "canvas:canvas.demo.test/course/332";
const UNLABELLED = "canvas:canvas.demo.test/course/240";
const LEGACY = "canvas:canvas.demo.test/course/205";
const OUTDATED = "folder:demo-courses/course/PHS170";
const DEMO101 = "folder:demo-courses/course/DEMO101";

/** The student answered question (b) with "allowed" for these courses. */
async function allow(api: ReturnType<typeof createMockApi>, ...courses: string[]) {
  for (const id of courses) await api.setCourseMaterialSharing(id, "allowed");
}

describe("the mock's sharing scenarios", () => {
  it.each([
    ["sharing-unanswered", "material_sharing_unanswered"],
    ["sharing-not-sure", "material_sharing_not_sure"],
    ["sharing-not-allowed", "material_sharing_not_allowed"],
    ["sharing-allowed", null],
  ] as const)("%s holds every course for its answer, and reads none", async (scenario, reason) => {
    const api = createMockApi({ ...fast, scenario });
    const offers = (await api.syllabusReadingOffers()).map((o) => o.course_id);
    expect(offers).toEqual([FITTED, UNLABELLED]);
    const estimate = await api.estimateGeneration({ feature: "course_calendar", courses: offers });
    expect(estimate).toMatchObject({
      would_block: reason,
      courses: reason ? 0 : 2,
      held: reason ? offers.map((course_id) => ({ course_id, reason })) : [],
      awaiting_answer: reason === null || reason === "material_sharing_not_allowed" ? 0 : 2,
    });
    for (const id of offers) {
      const view = await api.courseCalendar(id);
      expect(view.blocked ?? null).toBe(reason);
      // What would be sent is listed before anything is answered.
      expect(view.candidates.filter((c) => c.included && c.has_text)).toHaveLength(2);
      const events: GenEvent[] = [];
      const run = api.readCourseCalendar(id, `run-${id}`, { override_budget: false }, (e) =>
        events.push(e),
      );
      if (reason) {
        await expect(run).rejects.toMatchObject({ blocked: reason });
        // It puts the text together, as the facade does, and sends none of it.
        expect(events.map((e) => e.type)).not.toContain("started");
      } else {
        await expect(run).resolves.toMatchObject({ course_id: id });
        expect(events.map((e) => e.type)).toContain("started");
      }
    }
  });

  it("reads the first four, the student's own first, like the core's score_candidates", async () => {
    const api = createMockApi({ ...fast, scenario: "sharing-batch" });
    const read = async () => {
      const { candidates } = await api.courseCalendar(UNLABELLED);
      return {
        in: candidates.filter((c) => c.included).map((c) => c.title),
        out: candidates.filter((c) => !c.included).map((c) => [c.title, c.left_out]),
        id: (title: string) => candidates.find((c) => c.title === title)?.material_id ?? "",
      };
    };
    const first = await read();
    expect(first.in).toEqual([
      "Course outline",
      "Important dates",
      "Lecture schedule",
      "Tutorial schedule",
    ]);
    expect(first.out).toEqual([["Course information", "over_budget"]]);
    // One left out gives its place to the next.
    await api.setCalendarSources(UNLABELLED, [], [first.id("Important dates")]);
    const second = await read();
    expect(second.in).toContain("Course information");
    expect(second.out).toEqual([["Important dates", "excluded_by_student"]]);
    // One ticked is read whatever its rank, and takes the place of the last.
    await api.setCalendarSources(UNLABELLED, [first.id("Important dates")], []);
    const third = await read();
    expect(third.in[0]).toBe("Important dates");
    expect(third.out).toEqual([["Course information", "over_budget"]]);
  });

  it("sharing-batch holds some courses and reads the rest", async () => {
    const api = createMockApi({ ...fast, scenario: "sharing-batch" });
    const offers = (await api.syllabusReadingOffers()).map((o) => o.course_id);
    expect(offers).toHaveLength(5);
    const estimate = await api.estimateGeneration({ feature: "course_calendar", courses: offers });
    expect(estimate).toMatchObject({ would_block: null, courses: 2, awaiting_answer: 2 });
    expect(estimate.held.map((h) => h.reason).sort()).toEqual([
      "material_sharing_not_allowed",
      "material_sharing_not_sure",
      "material_sharing_unanswered",
    ]);
  });
});

describe("mock calendar proposals", () => {
  it("shows an AI proposal with a conflict and alternatives, and the candidates", async () => {
    const api = createMockApi(fast);
    const view = await api.courseCalendar(FITTED);
    expect(view.status).toBe("proposed");
    const [proposal] = view.proposals;
    expect(proposal).toMatchObject({ origin: "ai", passing: false, resulting_week_today: 4 });
    expect(proposal?.conflicts[0]?.options).toHaveLength(2);
    // The schedule page's date, and PageLamp's own (no label, no quote).
    expect(proposal?.dates[0]?.alternatives).toHaveLength(2);
    expect(proposal?.conflicts).toHaveLength(1);
    expect(proposal?.not_shown?.map((w) => w.code)).toEqual([
      "week_after_break",
      "days_off",
      "days_off",
    ]);
    expect(view.candidates.map((c) => c.reason).sort()).toEqual(["syllabus", "title_schedule"]);
    // Listed before question (b) is answered: what would be sent is what the answer is about.
    expect(view.blocked).toBe("material_sharing_unanswered");
    await allow(api, FITTED);
    expect((await api.courseCalendar(FITTED)).blocked ?? null).toBeNull();
  });

  it("keeps the notes' week and the last activity when a calendar goes in force", async () => {
    const api = createMockApi(fast);
    // The stale calendar the scenario starts with, in force on its timeline.
    const legacy = await api.courseOverview(LEGACY);
    expect(legacy.timeline.term).toMatchObject({
      own_calendar: true,
      student_dates_confirmed: true,
      anchor_origin: "ai",
      anchor_confidence: "medium",
    });
    // Stale, so its week and phase are trusted at medium at most, like the facade.
    expect(legacy.timeline.confidence).toBe("medium");
    expect(legacy.timeline.phase_confidence).toBe("medium");
    expect(legacy.timeline.notes_week).toBe(4);
    expect(legacy.lifecycle.last_activity).toBeTruthy();
    // Accepting another: what the materials and the activity say stays.
    const before = await api.courseOverview(FITTED);
    const [proposal] = (await api.courseCalendar(FITTED)).proposals;
    if (!proposal) throw new Error("the scenario has a proposal for DEM332");
    await api.acceptCalendarProposal(proposal.id, null);
    const after = await api.courseOverview(FITTED);
    expect(after.timeline.notes_week).toBe(before.timeline.notes_week);
    expect(after.lifecycle.last_activity).toBe(before.lifecycle.last_activity);
    // Its outline doesn't show all of it: an estimate, until the dates are saved.
    expect(after.timeline.term.anchor_confidence).toBe("medium");
  });

  it("keeps the notes' week and the last activity when dates are saved with the form", async () => {
    const api = createMockApi(fast);
    const before = await api.courseOverview(LEGACY);
    expect(before.timeline.notes_week).toBe(4);
    await api.setCourseDates(LEGACY, {
      first_class: "2026-09-08",
      last_class: "2026-12-04",
      breaks: [],
    });
    const after = await api.courseOverview(LEGACY);
    expect(after.timeline.term.own_calendar).toBe(true);
    expect(after.timeline.notes_week).toBe(4);
    expect(after.lifecycle.last_activity).toBe(before.lifecycle.last_activity);
  });

  it("accepts with edits, which puts the calendar in force", async () => {
    const api = createMockApi(fast);
    const { proposals } = await api.courseCalendar(UNLABELLED);
    const scan = proposals[0];
    expect(scan?.origin).toBe("scan");
    const view = await api.acceptCalendarProposal(scan?.id ?? 0, null);
    expect(view.status).toBe("accepted");
    expect(view.proposals).toEqual([]);
    const { timeline } = await api.courseOverview(UNLABELLED);
    expect(timeline.current_week).toBe(4);
    expect(timeline.term.anchor).toBe("student_confirmed");
    expect(timeline.term.anchor_origin).toBe("scan");
    expect(timeline.calendar).toBe("accepted");
  });

  it("previews a proposal with the student's answers, and stores nothing", async () => {
    const api = createMockApi(fast);
    const [proposal] = (await api.courseCalendar(FITTED)).proposals;
    if (!proposal) throw new Error("the fitted course has a proposal");
    const { first_class, exams_end, ...rest } = calendarToInput(proposal.calendar);
    const later = proposal.conflicts[0]?.options[1];
    const asProposed = await api.previewCalendarProposal(proposal.id, null);
    expect(asProposed.calendar).toEqual(proposal.calendar);
    expect(asProposed.resulting_week_today).toBe(4);

    const edits = { ...rest, first_class, exams_end: later?.end };
    const preview = await api.previewCalendarProposal(proposal.id, edits);
    expect(preview.calendar.exam_period?.end).toBe(later?.end);
    expect(preview.calendar.segments).toEqual(proposal.calendar.segments);
    expect((await api.courseCalendar(FITTED)).accepted).toBeNull();
    const view = await api.acceptCalendarProposal(proposal.id, edits);
    expect(view.accepted?.calendar).toEqual(preview.calendar);
    await expect(api.previewCalendarProposal(proposal.id, null)).rejects.toMatchObject({
      kind: "not_found",
    });

    const overlap = proposal.calendar.breaks[0]?.span ?? { start: "", end: "" };
    const [scan] = (await api.courseCalendar(UNLABELLED)).proposals;
    const twice = { kind: "holiday" as const, numbered: false, ...overlap };
    await expect(
      api.previewCalendarProposal(scan?.id ?? 0, {
        ...calendarToInput(proposal.calendar),
        breaks: [twice, { ...twice, kind: "other" }],
      }),
    ).rejects.toMatchObject({ kind: "invalid", message: expect.stringContaining("two breaks") });
  });

  it("settles another proposal with the dates that were accepted", async () => {
    const api = createMockApi(fast);
    await allow(api, UNLABELLED);
    await api.readCourseCalendar(UNLABELLED, "gen-1", { override_budget: false }, () => {});
    const { proposals } = await api.courseCalendar(UNLABELLED);
    expect(proposals.map((p) => p.origin).sort()).toEqual(["ai", "scan"]);
    const view = await api.acceptCalendarProposal(proposals[0]?.id ?? 0, null);
    expect(view.proposals).toEqual([]);
  });

  it("settles a proposal with the dates saved in the form, and clears them again", async () => {
    const api = createMockApi(fast);
    const [proposal] = (await api.courseCalendar(UNLABELLED)).proposals;
    if (!proposal) throw new Error("the unlabelled course has a proposal");
    const dates = calendarToInput(proposal.calendar);
    const view = await api.setCourseDates(UNLABELLED, dates);
    expect(view.proposals).toEqual([]);
    expect(view.status).toBe("accepted");
    const { segments, breaks } = proposal.calendar;
    expect(view.accepted).toMatchObject({ origin: "user", calendar: { segments, breaks } });
    expect((await api.setCourseDates(UNLABELLED, null)).status).toBe("none");
    // Other dates leave it waiting.
    const other = createMockApi(fast);
    const later = { ...dates, exams_end: dates.last_class };
    expect((await other.setCourseDates(UNLABELLED, later)).proposals).toHaveLength(1);
  });

  it("says the same on the card as in the preview of a proposal", async () => {
    const api = createMockApi(fast);
    for (const id of [FITTED, UNLABELLED]) {
      for (const proposal of (await api.courseCalendar(id)).proposals) {
        const { calendar, ...after } = await api.previewCalendarProposal(proposal.id, null);
        expect(proposal).toMatchObject({ calendar, ...after });
      }
    }
  });

  it("leaves a course to the reading that had it when the batch began", async () => {
    const api = createMockApi(fast);
    await allow(api, FITTED);
    await allow(api, UNLABELLED);
    const single = { override_budget: false };
    const one = api.readCourseCalendar(UNLABELLED, "gen-1", single, () => {});
    let started: string[] = [];
    const batch = api.readCourseCalendars([FITTED, UNLABELLED], "batch", single, (event) => {
      if (event.type === "gen" && event.event.type === "started") {
        started = [...started, event.course_id];
      }
    });
    await one;
    const ends = (await batch).map((o) => [o.course_id, o.error]);
    expect(ends).toEqual([
      [FITTED, null],
      [UNLABELLED, "busy"],
    ]);
    expect(started).toEqual([FITTED]);
  });

  it("refuses a batch accept of a proposal with conflicts, and dismisses", async () => {
    const api = createMockApi(fast);
    const id = (await api.courseCalendar(FITTED)).proposals[0]?.id ?? 0;
    const error = await api.acceptPassingProposals([id]).catch((e) => e);
    expect(error.kind).toBe("invalid");
    await api.dismissCalendarProposal(id);
    expect((await api.courseCalendar(FITTED)).status).toBe("none");
  });

  it("marks a stale accepted calendar and offers only courses without one", async () => {
    const api = createMockApi(fast);
    const view = await api.courseCalendar(LEGACY);
    expect(view.status).toBe("accepted_stale");
    expect(view.accepted).toMatchObject({
      stale: true,
      // No date: nothing stored says when the words went.
      stale_since: null,
      lost_quotes_in: ["Course outline (updated)"],
    });
    // Not FITTED either: an AI proposal waits there. One whose words are gone doesn't count.
    const offered = async () => (await api.syllabusReadingOffers()).map((o) => o.course_id);
    expect(await offered()).toEqual([UNLABELLED, OUTDATED]);
    // Nor a course with the student's own dates.
    await api.setCourseDates(UNLABELLED, { first_class: "2026-09-08", breaks: [] });
    expect(await offered()).toEqual([OUTDATED]);
  });

  it("has a proposal whose words are gone: accepted on its card, not with those that pass", async () => {
    const api = createMockApi(fast);
    const [proposal] = (await api.courseCalendar(OUTDATED)).proposals;
    const lost = { lost_quotes_in: ["Course outline (revised)"] };
    expect(proposal).toMatchObject({ origin: "ai", passing: false, ...lost });
    const id = proposal?.id ?? 0;
    await expect(api.acceptPassingProposals([id])).rejects.toMatchObject({ kind: "invalid" });
    const scan = await api.scanCourseCalendar(OUTDATED);
    const { accepted, status, proposals } = await api.acceptCalendarProposal(id, null);
    expect(status).toBe("accepted_stale");
    expect(accepted).toMatchObject({ stale: true, in_doubt: true, ...lost });
    // The scan's has the same dates, with words that are still there: it can settle the doubt.
    expect(proposals.map((p) => p.id)).toEqual([scan?.id]);
    const { timeline } = await api.courseOverview(OUTDATED);
    expect(timeline.term.anchor_confidence).toBe("medium");
    // Dates saved in its form are the student's own: the words that are gone don't count.
    const other = createMockApi(fast);
    const dates = calendarToInput(proposal?.calendar ?? { segments: [], breaks: [], weeks: [] });
    const own = await other.saveProposalDates(id, dates);
    expect(own.accepted).toMatchObject({ stale: false, in_doubt: false, lost_quotes_in: [] });
  });

  it("hides the offers for 14 days after Not now, on the card and at startup", async () => {
    let clock = new Date(2026, 8, 28, 10, 0);
    const api = createMockApi({ ...fast, now: () => clock });
    expect((await api.syllabusReadingOffers()).length).toBeGreaterThan(0);
    await api.snoozeCalendarOffers();
    expect(await api.syllabusReadingOffers()).toEqual([]);
    expect((await api.startupTasks()).calendar_offers).toEqual([]);
    clock = new Date(2026, 9, 13, 10, 0); // 15 days later
    expect((await api.syllabusReadingOffers()).length).toBeGreaterThan(0);
    expect((await api.startupTasks()).calendar_offers_total).toBeGreaterThan(0);
  });

  it("downloads one outline file, and lets the student exclude a candidate", async () => {
    const api = createMockApi(fast);
    const outline = (await api.courseCalendar(UNLABELLED)).candidates.find((c) => c.downloadable);
    expect(outline?.title).toBe("Syllabus.pdf");
    await api.downloadMaterialFiles(UNLABELLED, [outline?.material_id ?? ""], () => {});
    let candidates = (await api.courseCalendar(UNLABELLED)).candidates;
    expect(candidates.find((c) => c.title === "Syllabus.pdf")).toMatchObject({
      has_text: true,
      included: true,
    });

    candidates = await api.setCalendarSources(UNLABELLED, [], [outline?.material_id ?? ""]);
    expect(candidates.find((c) => c.title === "Syllabus.pdf")).toMatchObject({
      included: false,
      left_out: "excluded_by_student",
    });
  });

  it("says why it can't read in the facade's order, the view and the estimate alike", async () => {
    const api = createMockApi(fast);
    const view = async () => (await api.courseCalendar(UNLABELLED)).blocked ?? null;
    const estimate = async (courses = [UNLABELLED]) =>
      (await api.estimateGeneration({ feature: "course_calendar", courses })).would_block ?? null;
    const { candidates } = await api.courseCalendar(UNLABELLED);
    const readable = candidates.filter((c) => c.included).map((c) => c.material_id);
    const says = async (reason: string | null) =>
      expect([await view(), await estimate()]).toEqual([reason, reason]);

    // A cloud model waits for question (b), answered "allowed": it comes before the model's own
    // note and price.
    const ollama = { kind: "provider", provider_id: "ollama" } as const;
    await api.addModelProvider("ollama", "http://127.0.0.1:11434", null);
    await api.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    await says("material_sharing_unanswered");
    await api.setCourseMaterialSharing(UNLABELLED, "not_sure");
    await says("material_sharing_not_sure");
    await api.setCourseMaterialSharing(UNLABELLED, "not_allowed");
    await says("material_sharing_not_allowed");
    await api.setCourseMaterialSharing(UNLABELLED, "allowed");
    await says("disclosure_not_acknowledged");
    const [note] = await api.modelDisclosure(ollama, false);
    await api.acknowledgeModelDisclosure(ollama, false, note.version);
    await says("price_unknown_not_acknowledged");
    await api.acknowledgeUnpricedModel(ollama, "gpt-oss:120b-cloud");
    await says(null);

    // What no model could read comes before all of them, with and without a model.
    await api.setCourseMaterialSharing(UNLABELLED, "unanswered");
    await api.setCalendarSources(UNLABELLED, [], readable);
    await says("no_readable_materials");
    await api.setCoursePolicy(UNLABELLED, "prohibited", null);
    await says("course_policy_prohibited");
    await api.setFeatureModel("course_calendar", null);
    await says("course_policy_prohibited");
    await api.setCoursePolicy(UNLABELLED, "unknown", null);
    await says("no_readable_materials");
    // Whether the answer matters depends on where the model runs: without one it isn't asked.
    await api.setCalendarSources(UNLABELLED, readable, []);
    await says("no_model_chosen");
  });

  it("estimates the courses a batch will read, and says which ones it leaves out", async () => {
    const api = createMockApi(fast);
    const estimate = (courses: string[]) =>
      api.estimateGeneration({ feature: "course_calendar", courses });
    await allow(api, FITTED);
    const one = await estimate([FITTED]);
    expect(one).toMatchObject({ would_block: null, courses: 1, held: [], awaiting_answer: 0 });
    // One that waits for an answer isn't counted: the numbers are the other's.
    const unanswered = { course_id: UNLABELLED, reason: "material_sharing_unanswered" };
    expect(await estimate([UNLABELLED, FITTED])).toEqual({
      ...one,
      held: [unanswered],
      awaiting_answer: 1,
    });
    await api.setCourseMaterialSharing(UNLABELLED, "not_allowed");
    expect(await estimate([UNLABELLED, FITTED])).toEqual({
      ...one,
      held: [{ course_id: UNLABELLED, reason: "material_sharing_not_allowed" }],
    });
    // None to read: one that only waits for an answer is the next step, so it is said first.
    await api.setCourseMaterialSharing(UNLABELLED, "not_sure");
    await api.setCoursePolicy(FITTED, "prohibited", null);
    expect(await estimate([FITTED, UNLABELLED])).toMatchObject({
      would_block: "material_sharing_not_sure",
      input_tokens: 0,
      courses: 0,
      held: [
        { course_id: FITTED, reason: "course_policy_prohibited" },
        { course_id: UNLABELLED, reason: "material_sharing_not_sure" },
      ],
      awaiting_answer: 1,
    });
    await expect(estimate([])).rejects.toMatchObject({ kind: "invalid" });
  });

  it("scans a course once", async () => {
    const api = createMockApi({ ...fast, scenario: "uoft-fall" });
    // No outline in plain uoft-fall: nothing to scan.
    expect(await api.scanCourseCalendar(FITTED)).toBeNull();
  });
});

describe("mock syllabus reading", () => {
  const options = { override_budget: false };
  /** An outcome of a batch in which nothing happened. */
  const NOTHING: Omit<CalendarRunOutcome, "course_id"> = {
    proposal_id: null,
    passing: false,
    blocked: null,
    error: null,
    model_error: null,
    retry_after_secs: null,
    not_tried: false,
  };
  /** Each event's type, a notice by its code. */
  const kinds = (events: GenEvent[]) => events.map((e) => (e.type === "notice" ? e.code : e.type));

  /** Resolves once the run's events include `type`. */
  function once(events: GenEvent[], type: GenEvent["type"]) {
    return new Promise<void>((resolve) => {
      const check = () => (events.some((e) => e.type === type) ? resolve() : setTimeout(check, 1));
      check();
    });
  }

  it.each(["unanswered", "not_sure", "not_allowed"] as const)(
    'sends nothing to the cloud of a course whose sharing is "%s"',
    async (answer) => {
      const api = createMockApi(fast);
      await api.setCourseMaterialSharing(UNLABELLED, answer);
      const events: GenEvent[] = [];
      await expect(
        api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e)),
      ).rejects.toMatchObject({ kind: "blocked", blocked: `material_sharing_${answer}` });
      // Held before it started.
      expect(kinds(events)).toEqual(["stage", "finished"]);
      // What it would send is listed all the same: the student decides by looking at it.
      const { candidates } = await api.courseCalendar(UNLABELLED);
      expect(candidates.some((c) => c.included)).toBe(true);

      await allow(api, UNLABELLED);
      const read = await api.readCourseCalendar(UNLABELLED, "gen-2", options, () => {});
      expect(read.origin).toBe("ai");
    },
  );

  it("ends a reading stopped after it started", async () => {
    // Steps long enough for the stop to land while the run goes.
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await api.cancelGeneration("gen-1");
    await expect(run).rejects.toMatchObject({ kind: "cancelled" });
    // Like the facade: its first stage, then Started.
    expect(kinds(events).slice(0, 2)).toEqual(["stage", "started"]);
    expect(events.at(-1)).toEqual({ type: "finished", ok: false });
  });

  it("starts a cloud reading at once, also one stopped at its first stage", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await api.cancelGeneration("gen-1");
    await expect(run).rejects.toMatchObject({ kind: "cancelled" });
    expect(kinds(events).slice(0, 2)).toEqual(["stage", "started"]);
    expect(kinds(events)).not.toContain("usage");
  });

  /** Ollama on this computer, with a cloud model for reading calendars, ready to run. */
  async function chooseOllamaCloud(api: ReturnType<typeof createMockApi>) {
    const ollama = { kind: "provider", provider_id: "ollama" } as const;
    await api.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const [note] = await api.modelDisclosure(ollama, false);
    await api.acknowledgeModelDisclosure(ollama, false, note.version);
    await api.acknowledgeUnpricedModel(ollama, "gpt-oss:120b-cloud");
  }

  it("ends a reading stopped while Ollama is asked before it started", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20, scenario: "ai-local" });
    await chooseOllamaCloud(api);
    await allow(api, DEMO101);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    await api.cancelGeneration("gen-1");
    await expect(run).rejects.toMatchObject({ kind: "cancelled" });
    expect(kinds(events)).toEqual(["stage", "finished"]);
  });

  it("stops a reading on remove-all and keeps nothing of it", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await api.removeAllAiData();
    await expect(run).rejects.toMatchObject({
      kind: "cancelled",
      message: "AI data was removed while the syllabus was read: the model's answer wasn't kept.",
    });
    // Stopped, not read to its end.
    expect(kinds(events)).not.toContain("usage");
    expect((await api.courseCalendar(UNLABELLED)).proposals.map((p) => p.origin)).toEqual(["scan"]);
  });

  it("keeps nothing of a reading whose provider was removed meanwhile", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    // Removing one provider stops nothing (like the facade); its reading keeps nothing at its end.
    await api.removeModelProvider("openai");
    await expect(run).rejects.toMatchObject({
      kind: "cancelled",
      message: expect.stringContaining("the model's answer wasn't kept"),
    });
    // Read to its end, not stopped.
    expect(kinds(events)).toContain("usage");
    expect((await api.courseCalendar(UNLABELLED)).proposals.map((p) => p.origin)).toEqual(["scan"]);
  });

  it("refuses remove-all while Codex reads: nothing stops, nothing goes", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20, scenario: "codex-plus" });
    await allow(api, DEMO101);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await expect(api.removeAllAiData()).rejects.toMatchObject({
      kind: "busy",
      message: expect.stringMatching(/^Codex is in use/),
    });
    // The reading goes on to its proposal, Codex stays signed in, the models stay chosen.
    expect((await run).origin).toBe("ai");
    expect((await api.codexStatus()).login.state).toBe("chatgpt");
    expect((await api.aiStatus()).features.every((f) => f.choice)).toBe(true);
    // Once Codex has finished, it goes through.
    expect((await api.removeAllAiData()).generations_removed).toBe(1);
    expect((await api.codexStatus()).login.state).toBe("signed_out");
  });

  /** Every answer that isn't "allowed" any more. */
  const LEAVING = ["not_allowed", "not_sure", "unanswered"] as const;

  it.each(LEAVING)('stops a course\'s cloud reading when its answer becomes "%s"', async (to) => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await api.setCourseMaterialSharing(UNLABELLED, to);
    await expect(run).rejects.toMatchObject({ kind: "cancelled" });
    expect(kinds(events)).not.toContain("usage");
  });

  /** A reading of DEMO101 with Ollama's cloud model, while Ollama is asked where it runs. */
  async function askingOllama() {
    const step = 50;
    const api = createMockApi({ ...fast, syncStepMs: step, scenario: "ai-local" });
    await chooseOllamaCloud(api);
    await allow(api, DEMO101);
    const timers = vi.spyOn(globalThis, "setTimeout");
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    // The run's first step, which no event says.
    await vi.waitFor(() => expect(timers).toHaveBeenCalledWith(expect.any(Function), step));
    timers.mockRestore();
    expect(kinds(events)).toEqual(["stage"]);
    return { api, events, run };
  }

  it.each(LEAVING)(
    'blocks a reading whose answer becomes "%s" while Ollama is asked',
    async (to) => {
      const { api, events, run } = await askingOllama();
      await api.setCourseMaterialSharing(DEMO101, to);
      // Where it runs wasn't known yet, so it isn't stopped: its gate says why it can't run.
      await expect(run).rejects.toMatchObject({
        kind: "blocked",
        blocked: `material_sharing_${to}`,
      });
      expect(kinds(events)).toEqual(["stage", "finished"]);
    },
  );

  type Change = (api: ReturnType<typeof createMockApi>, courseId: string) => Promise<unknown>;
  /** What stops a course's readings wherever they go, also before that is known. */
  const STOPPING: [string, Change][] = [
    ["is marked “No AI”", (api, id) => api.setCoursePolicy(id, "prohibited", null)],
    ["has its AI access turned off", (api, id) => api.setCourseAiAccess(id, false)],
    ["is hidden", (api, id) => api.setCourseHidden(id, true)],
    [
      "has a material left out",
      async (api, id) => {
        const { candidates } = await api.courseCalendar(id);
        const read = candidates.filter((c) => c.included).map((c) => c.material_id);
        expect(read).not.toEqual([]);
        await api.setCalendarSources(id, [], read.slice(0, 1));
      },
    ],
  ];

  it.each(STOPPING)("stops a reading, here too, when its course %s", async (_, change) => {
    const api = createMockApi({ ...fast, syncStepMs: 20, scenario: "ai-local" });
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await change(api, DEMO101);
    await expect(run).rejects.toMatchObject({ kind: "cancelled" });
    expect(kinds(events)).not.toContain("usage");
  });

  it.each(STOPPING)("stops it while Ollama is asked when its course %s", async (_, change) => {
    const { api, events, run } = await askingOllama();
    await change(api, DEMO101);
    // Stopped, not blocked at its gate: like the facade, which hears of it at any time.
    await expect(run).rejects.toMatchObject({ kind: "cancelled" });
    expect(kinds(events)).toEqual(["stage", "finished"]);
  });

  it("goes on when its course's AI settings allow it still", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED);
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await api.setCoursePolicy(UNLABELLED, "learning_aid", null);
    await api.setCourseAiAccess(UNLABELLED, true);
    await api.setCourseHidden(UNLABELLED, false);
    await allow(api, UNLABELLED);
    const { candidates } = await api.courseCalendar(UNLABELLED);
    await api.setCalendarSources(
      UNLABELLED,
      candidates.map((c) => c.material_id),
      [],
    );
    expect((await run).origin).toBe("ai");
  });

  it("keeps the model it started with when another is chosen while Ollama is asked", async () => {
    const { api, run } = await askingOllama();
    await api.setFeatureModel("course_calendar", null);
    expect((await run).ai_label).toMatchObject({ model: "gpt-oss:120b-cloud", on_device: false });
  });

  it("can't find its provider once that is removed while Ollama is asked", async () => {
    const { api, events, run } = await askingOllama();
    await api.removeModelProvider("ollama");
    await expect(run).rejects.toMatchObject({ kind: "not_found" });
    expect(kinds(events)).toEqual(["stage", "finished"]);
  });

  describe("stopped in its gate, once Ollama has answered", () => {
    beforeEach(() => {
      vi.useFakeTimers();
    });
    afterEach(() => {
      vi.useRealTimers();
    });

    // With this latency the gate runs from 210 ms to 310 ms: the model looked up and where it
    // runs (two calls), Ollama asked (a step), then the estimate (a call).
    const slow = { ...fast, latencyMs: 100, syncStepMs: 10, scenario: "ai-local" as const };

    async function readWhile(
      api: ReturnType<typeof createMockApi>,
      events: GenEvent[],
      before: number,
      stop: () => Promise<unknown>,
    ) {
      const ready = chooseOllamaCloud(api).then(() => allow(api, DEMO101));
      await vi.runAllTimersAsync();
      await ready;
      const read = () =>
        api
          .readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e))
          .then(
            () => null,
            (error) => error,
          );
      // `stop` starts `before` ms into the reading (before it, when negative).
      if (before < 0) {
        const stopping = stop();
        await vi.advanceTimersByTimeAsync(-before);
        const run = read();
        await vi.runAllTimersAsync();
        await stopping;
        return run;
      }
      const run = read();
      await vi.advanceTimersByTimeAsync(before);
      const stopping = stop();
      await vi.runAllTimersAsync();
      await stopping;
      return run;
    }

    it("ends without starting, and says nothing: nothing was sent", async () => {
      const api = createMockApi(slow);
      const events: GenEvent[] = [];
      // The stop takes a call's latency too: it lands at 250 ms.
      const error = await readWhile(api, events, 150, () => api.cancelGeneration("gen-1"));
      expect(error).toMatchObject({ kind: "cancelled" });
      expect(kinds(events)).toEqual(["stage", "finished"]);
    });

    it("ends as stopped on remove-all, not for the provider it took", async () => {
      const api = createMockApi(slow);
      const events: GenEvent[] = [];
      // Remove-all takes 400 ms: it lands at 250 ms of the reading.
      const error = await readWhile(api, events, -150, () => api.removeAllAiData());
      expect(error).toMatchObject({ kind: "cancelled" });
      expect(kinds(events)).toEqual(["stage", "finished"]);
    });
  });

  it("lets a reading on this computer go on when its course is answered not allowed", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20, scenario: "ai-local" });
    const events: GenEvent[] = [];
    const run = api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    await api.setCourseMaterialSharing(DEMO101, "not_allowed");
    expect((await run).origin).toBe("ai");
  });

  it("reads on this computer without an answer, and ends a blocked reading too", async () => {
    const api = createMockApi({ ...fast, scenario: "ai-local" });
    const events: GenEvent[] = [];
    await api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    expect(events.at(-1)).toEqual({ type: "finished", ok: true });
    // Blocked before it started (no model): its first stage, then Finished.
    await api.setFeatureModel("course_calendar", null);
    const blocked: GenEvent[] = [];
    await expect(
      api.readCourseCalendar(DEMO101, "gen-2", options, (e) => blocked.push(e)),
    ).rejects.toMatchObject({ kind: "blocked" });
    expect(kinds(blocked)).toEqual(["stage", "finished"]);
  });

  it("forgets the AI calendars not accepted with all AI data", async () => {
    const api = createMockApi(fast);
    await allow(api, UNLABELLED);
    await api.readCourseCalendar(UNLABELLED, "gen-1", options, () => {});
    const ai = async (id: string) =>
      (await api.courseCalendar(id)).proposals.filter((p) => p.origin === "ai").length;
    expect(await ai(UNLABELLED)).toBe(1);
    expect(await ai(FITTED)).toBe(1);
    expect(await ai(OUTDATED)).toBe(1);
    const report = await api.removeAllAiData();
    expect(report.generations_removed).toBe(3);
    expect(await ai(UNLABELLED)).toBe(0);
    expect(await ai(FITTED)).toBe(0);
    expect(await ai(OUTDATED)).toBe(0);
    // The scan's proposal and the accepted calendar stay.
    expect((await api.courseCalendar(UNLABELLED)).proposals.map((p) => p.origin)).toEqual(["scan"]);
    expect((await api.courseCalendar(LEGACY)).status).toBe("accepted_stale");
  });

  it("forgets them also when a key stays in the keychain", async () => {
    const api = createMockApi({ ...fast, scenario: "ai-keychain-locked" });
    await allow(api, DEMO101);
    await api.readCourseCalendar(DEMO101, "gen-1", options, () => {});
    expect((await api.courseCalendar(DEMO101)).proposals).toHaveLength(1);
    await expect(api.removeAllAiData()).rejects.toMatchObject({
      kind: "internal",
      message: expect.stringContaining("and 1 generated text(s)"),
    });
    expect((await api.courseCalendar(DEMO101)).proposals).toEqual([]);
  });

  it("ends a reading the provider failed, with nothing kept", async () => {
    // The "ai-errors" endpoint fails every request, a reading's too, once it started.
    const api = createMockApi({ ...fast, scenario: "ai-errors" });
    await allow(api, DEMO101);
    // Its model has no price: accepted first, so the run starts.
    const choice = (await api.aiStatus()).features.find((f) => f.feature === "course_calendar");
    if (!choice?.choice) throw new Error("no model for reading calendars");
    await api.acknowledgeUnpricedModel(choice.choice.backend, choice.choice.model);
    const events: GenEvent[] = [];
    await expect(
      api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e)),
    ).rejects.toMatchObject({ kind: "model", model_error: "rate_limited" });
    expect(kinds(events).slice(0, 2)).toEqual(["stage", "started"]);
    expect(events.at(-1)).toEqual({ type: "finished", ok: false });
    expect((await api.courseCalendar(DEMO101)).proposals).toEqual([]);
  });

  it("goes on in a batch past the courses that wait for an answer", async () => {
    const api = createMockApi(fast);
    await allow(api, FITTED);
    const outcomes = await api.readCourseCalendars(
      [UNLABELLED, FITTED],
      "batch-1",
      options,
      () => {},
    );
    expect(outcomes).toEqual([
      {
        ...NOTHING,
        course_id: UNLABELLED,
        blocked: "material_sharing_unanswered",
      },
      {
        ...NOTHING,
        course_id: FITTED,
        passing: expect.any(Boolean),
        proposal_id: expect.any(Number),
      },
    ]);
  });

  /** A batch of two courses; `during` runs once the first one's reading has started. */
  async function batchOf2(during: (api: ReturnType<typeof createMockApi>) => Promise<unknown>) {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED, FITTED);
    const events: GenEvent[] = [];
    const started: string[] = [];
    const run = api.readCourseCalendars([UNLABELLED, FITTED], "batch-1", options, (e) => {
      if (e.type === "course_started") started.push(e.course_id);
      if (e.type === "gen") events.push(e.event);
    });
    await once(events, "started");
    await during(api);
    return { outcomes: await run, started };
  }

  it.each<[string, Change]>([
    ...LEAVING.map((to): [string, Change] => [
      `its course's answer becomes "${to}"`,
      (api, id) => api.setCourseMaterialSharing(id, to),
    ]),
    ...STOPPING.map(([what, change]): [string, Change] => [`its course ${what}`, change]),
  ])("goes on with a batch's next course when %s, like the facade", async (_, change) => {
    const { outcomes, started } = await batchOf2((api) => change(api, UNLABELLED));
    expect(started).toEqual([UNLABELLED, FITTED]);
    expect(outcomes).toEqual([
      { ...NOTHING, course_id: UNLABELLED, error: "cancelled" },
      {
        ...NOTHING,
        course_id: FITTED,
        passing: expect.any(Boolean),
        proposal_id: expect.any(Number),
      },
    ]);
  });

  it("says for a batch's next course that its provider is gone, like the facade", async () => {
    const { outcomes } = await batchOf2((api) => api.removeModelProvider("openai"));
    expect(outcomes).toEqual([
      { ...NOTHING, course_id: UNLABELLED, error: "cancelled" },
      { ...NOTHING, course_id: FITTED, blocked: "no_model_chosen" },
    ]);
  });

  it("reads a course once at a time, on its own or in a batch", async () => {
    const api = createMockApi({ ...fast, syncStepMs: 20 });
    await allow(api, UNLABELLED, FITTED);
    const events: GenEvent[] = [];
    const first = api.readCourseCalendar(UNLABELLED, "gen-1", options, (e) => events.push(e));
    await once(events, "started");
    const second: GenEvent[] = [];
    await expect(
      api.readCourseCalendar(UNLABELLED, "gen-2", options, (e) => second.push(e)),
    ).rejects.toMatchObject({ kind: "busy" });
    expect(kinds(second)).not.toContain("started");
    const outcomes = await api.readCourseCalendars(
      [UNLABELLED, FITTED, FITTED],
      "batch-1",
      options,
      () => {},
    );
    expect(outcomes.map((o) => [o.course_id, o.error, o.proposal_id != null])).toEqual([
      [UNLABELLED, "busy", false],
      [FITTED, null, true],
    ]);
    await expect(first).resolves.toMatchObject({ course_id: UNLABELLED });
    // Both are free again.
    await api.readCourseCalendar(UNLABELLED, "gen-3", options, () => {});
  });

  it("ends a batch at a failure that every course would meet", async () => {
    const api = createMockApi({ ...fast, scenario: "ai-errors" });
    const current = (await api.listCourses()).filter((c) => c.lifecycle.group !== "past");
    const ids = current.map((c) => c.course.id).slice(0, 3);
    await allow(api, ...ids);
    const choice = (await api.aiStatus()).features.find((f) => f.feature === "course_calendar");
    if (!choice?.choice) throw new Error("no model for reading calendars");
    await api.acknowledgeUnpricedModel(choice.choice.backend, choice.choice.model);
    const started: string[] = [];
    const outcomes = await api.readCourseCalendars(
      [DEMO101, ...ids.filter((id) => id !== DEMO101)],
      "batch-1",
      options,
      (e) => e.type === "course_started" && started.push(e.course_id),
    );
    expect(started).toEqual([DEMO101]);
    expect(outcomes.length).toBeGreaterThan(1);
    expect(outcomes.map((o) => [o.model_error, o.not_tried])).toEqual(
      outcomes.map((_, i) => (i === 0 ? ["rate_limited", false] : [null, true])),
    );
  });

  it("ends a batch that is stopped itself, or with all AI data", async () => {
    for (const stop of [
      (api: ReturnType<typeof createMockApi>) => api.cancelGeneration("batch-1"),
      (api: ReturnType<typeof createMockApi>) => api.removeAllAiData(),
    ]) {
      const { outcomes, started } = await batchOf2(stop);
      expect(started).toEqual([UNLABELLED]);
      expect(outcomes.map((o) => o.error)).toEqual(["cancelled"]);
    }
  });
});
