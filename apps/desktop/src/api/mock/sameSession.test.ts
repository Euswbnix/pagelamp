import { describe, expect, it } from "vitest";
import type { CourseDatesInput } from "@/api/types";
import { calendarToInput } from "@/lib/calendarInput";
import { keepLegacyDates } from "@/test/legacyDates";
import { createMockApi } from "./index";

const FITTED = "canvas:canvas.demo.test/course/332";
const UNLABELLED = "canvas:canvas.demo.test/course/240";
const LEGACY = "canvas:canvas.demo.test/course/205";
const SUMMER = "canvas:canvas.demo.test/course/101";

/** Nothing copied there before. */
const noEarlier = { copied_from: null, calendar_id: null };

/** What a copy of two dates from `FITTED` says it gave. */
const given = (start: string | null, end: string | null) => ({
  given: { from: FITTED, start, end, calendar_id: null },
});

const mock = () => createMockApi({ latencyMs: 0, scenario: "uoft-fall" });

describe("mock: the other courses of a session", () => {
  it("lists the courses of the same session, with their own dates, not the course itself", async () => {
    const api = mock();
    const listed = await api.sessionCourses(FITTED);
    expect(listed.session).toMatch(/^\d{4}9$/);
    expect(listed.campus).toBe(5);
    expect(listed.courses.map((c) => c.course_id).sort()).toEqual([LEGACY, UNLABELLED].sort());
    const legacy = listed.courses.find((c) => c.course_id === LEGACY);
    expect(legacy).toMatchObject({ own_dates: true, hidden: false });
    expect(legacy?.student_start).toBeTruthy();
    expect(listed.courses.find((c) => c.course_id === UNLABELLED)).toMatchObject({
      own_dates: false,
      student_start: null,
      student_end: null,
    });
  });

  it("lists nothing for a course whose code names no session", async () => {
    const api = createMockApi({ latencyMs: 0 });
    expect(await api.sessionCourses("folder:demo-courses/course/DEMO101")).toEqual({
      session: null,
      campus: null,
      courses: [],
      copy_refused: false,
      starts_late: false,
      copy_in_doubt: false,
    });
  });

  it("says when the course's calendar can't be copied, like the facade", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "uoft-fall" });
    const refused = async () => (await api.sessionCourses(FITTED)).copy_refused;
    expect(await refused()).toBe(false);
    // Any calendar the form can save is copied whole...
    await api.setCourseDates(FITTED, { first_class: "2026-09-08", breaks: [] });
    expect(await refused()).toBe(false);
    // ...and it saves none without a first day of classes, the one kind that can't be.
    await expect(
      api.setCourseDates(FITTED, { last_class: "2026-12-04", breaks: [] }),
    ).rejects.toMatchObject({ kind: "invalid", message: "Set the first day of classes." });
  });

  it("keeps dates that start later than the term in their course, like the facade", async () => {
    const api = mock();
    const late = async () => (await api.sessionCourses(FITTED)).starts_late;
    const before = (await api.courseOverview(UNLABELLED)).timeline;
    await api.setCourseDates(FITTED, {
      first_class: "2026-09-21",
      first_week_number: 3,
      breaks: [],
    });
    expect(await late()).toBe(true);
    expect(await api.applyCourseDatesTo(FITTED, [UNLABELLED])).toEqual({
      applied: [],
      skipped: [{ course_id: UNLABELLED, reason: "starts_late" }],
      replaced: [],
    });
    expect((await api.courseOverview(UNLABELLED)).timeline).toEqual(before);
    await api.setCourseDates(FITTED, { first_class: "2026-09-08", breaks: [] });
    expect(await late()).toBe(false);
  });

  it("copies a course's own dates to the courses chosen, and skips what it can't", async () => {
    const api = mock();
    await api.setCourseTerm(FITTED, "2026-09-08", "2026-12-04");
    const report = await api.applyCourseDatesTo(FITTED, [UNLABELLED, SUMMER, "no-such-course"]);
    expect(report.applied).toEqual([UNLABELLED]);
    expect(report.replaced).toEqual([
      {
        course_id: UNLABELLED,
        start: null,
        end: null,
        legacy: false,
        ...noEarlier,
        ...given("2026-09-08", "2026-12-04"),
      },
    ]);
    expect(report.skipped).toEqual([
      { course_id: SUMMER, reason: "not_same_session" },
      { course_id: "no-such-course", reason: "unknown_course" },
    ]);
    const there = (await api.courseOverview(UNLABELLED)).timeline.term;
    expect(there).toMatchObject({
      anchor: "student_confirmed",
      student_start: "2026-09-08",
      student_end: "2026-12-04",
    });
  });

  it("copies nothing from a course with no dates of the student's", async () => {
    const api = mock();
    const report = await api.applyCourseDatesTo(UNLABELLED, [FITTED]);
    expect(report).toEqual({
      applied: [],
      skipped: [{ course_id: FITTED, reason: "no_dates" }],
      replaced: [],
    });
  });

  it("never gives a course its own dates, and gives a course asked for twice its dates once", async () => {
    const api = mock();
    await api.setCourseTerm(FITTED, "2026-09-08", null);
    const report = await api.applyCourseDatesTo(FITTED, [FITTED, UNLABELLED, UNLABELLED]);
    expect(report.skipped).toEqual([{ course_id: FITTED, reason: "from_course" }]);
    expect(report.applied).toEqual([UNLABELLED]);
    expect(report.replaced).toHaveLength(1);
  });

  it("gives on no dates from version 0.1 the student hasn't confirmed", async () => {
    const api = mock();
    expect((await api.applyCourseDatesTo(LEGACY, [UNLABELLED])).skipped).toEqual([
      { course_id: UNLABELLED, reason: "dates_not_confirmed" },
    ]);
  });

  it("knows unconfirmed dates by the confirmed list, a last day alone too, like the facade", async () => {
    const api = mock();
    // A 0.1 course with only a last day of classes: no anchor of its own says "legacy".
    await keepLegacyDates(api, FITTED, { start: null, end: "2026-12-04" });
    const term = (await api.courseOverview(FITTED)).timeline.term;
    expect(term).toMatchObject({ student_end: "2026-12-04", student_dates_confirmed: false });
    expect(term.anchor_origin).not.toBe("legacy");
    expect((await api.applyCourseDatesTo(FITTED, [UNLABELLED])).skipped).toEqual([
      { course_id: UNLABELLED, reason: "dates_not_confirmed" },
    ]);
    // Confirmed ("These dates are right"), they go on.
    await api.confirmCourseDates(FITTED);
    expect((await api.courseOverview(FITTED)).timeline.term.student_dates_confirmed).toBe(true);
    expect((await api.applyCourseDatesTo(FITTED, [UNLABELLED])).applied).toEqual([UNLABELLED]);
    // Saved, a course's dates are confirmed, and a course with none has none to confirm.
    await api.setCourseTerm(LEGACY, null, "2026-12-04");
    expect((await api.courseOverview(LEGACY)).timeline.term.student_dates_confirmed).toBe(true);
    await api.setCourseTerm(LEGACY, null, null);
    expect((await api.courseOverview(LEGACY)).timeline.term.student_dates_confirmed).toBe(true);
  });

  it("puts back where a course's dates had been copied from before", async () => {
    const api = mock();
    await api.setCourseTerm(FITTED, "2026-09-08", null);
    await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    // Then the dates of the course they went to go on to a third one... and come back.
    await api.setCourseTerm(LEGACY, "2026-09-15", null);
    const report = await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    expect(report.replaced[0]).toMatchObject({ course_id: UNLABELLED, copied_from: FITTED });
    await api.restoreCourseDates(report.replaced);
    const items = (await api.courseOverview(UNLABELLED)).timeline.evidence_items;
    expect(items.find((i) => i.code === "dates_copied_from")?.params).toEqual([
      expect.objectContaining({ key: "course", value: expect.stringMatching(/^DEM332H5/) }),
    ]);
  });

  it("restores from what it is given, like the facade", async () => {
    const api = mock();
    await api.setCourseTerm(FITTED, "2026-09-08", null);
    const { replaced } = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    const there = replaced.map((r) => ({ ...r, start: "2026-09-01", legacy: true }));
    const gone = replaced.map((r) => ({ ...r, course_id: "removed-since" }));
    expect(await api.restoreCourseDates([...there, ...gone])).toEqual([UNLABELLED]);
    expect((await api.courseOverview(UNLABELLED)).timeline.term).toMatchObject({
      student_start: "2026-09-01",
      anchor_origin: "legacy",
      student_dates_confirmed: false,
    });
  });

  it("tells Undo of a last day kept alone from version 0.1, and puts it back unconfirmed", async () => {
    const api = mock();
    await keepLegacyDates(api, UNLABELLED, { start: null, end: "2026-12-11" });
    await api.setCourseTerm(FITTED, "2026-09-08", "2026-12-04");
    const report = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    expect(report.replaced).toEqual([
      {
        course_id: UNLABELLED,
        start: null,
        end: "2026-12-11",
        legacy: true,
        ...noEarlier,
        ...given("2026-09-08", "2026-12-04"),
      },
    ]);
    await api.restoreCourseDates(report.replaced);
    expect((await api.courseOverview(UNLABELLED)).timeline.term).toMatchObject({
      student_start: null,
      student_end: "2026-12-11",
      student_dates_confirmed: false,
    });
  });

  /** A calendar of its own for `courseId`, saved with the dates form v2 (exams after classes). */
  const ownCalendar = (api: ReturnType<typeof mock>, courseId: string) =>
    api.setCourseDates(courseId, {
      first_class: "2026-09-08",
      last_class: "2026-12-04",
      exams_end: "2026-12-22",
      breaks: [],
    });

  it("lists a course with a calendar of its own as such, and leaves it alone, like the facade", async () => {
    const api = mock();
    await ownCalendar(api, UNLABELLED);
    const listed = (await api.sessionCourses(FITTED)).courses;
    // Its term dates are only the calendar's span as mirrored there: they end with the exams.
    expect(listed.find((c) => c.course_id === UNLABELLED)).toMatchObject({
      own_calendar: true,
      own_dates: true,
      student_start: "2026-09-08",
      student_end: "2026-12-22",
    });
    expect(listed.find((c) => c.course_id === LEGACY)?.own_calendar).toBe(false);
    await api.setCourseTerm(FITTED, "2026-09-15", null);
    const report = await api.applyCourseDatesTo(FITTED, [UNLABELLED, LEGACY]);
    expect(report.applied).toEqual([LEGACY]);
    expect(report.skipped).toEqual([{ course_id: UNLABELLED, reason: "own_calendar" }]);
    expect(report.replaced.map((r) => r.course_id)).toEqual([LEGACY]);
    expect((await api.courseOverview(UNLABELLED)).timeline.term.student_start).toBe("2026-09-08");
    // Cleared with the dates form, it has no calendar of its own any more.
    await api.setCourseDates(UNLABELLED, null);
    const again = (await api.sessionCourses(FITTED)).courses;
    expect(again.find((c) => c.course_id === UNLABELLED)?.own_calendar).toBe(false);
  });

  it("says in the timeline whether a course has a calendar of its own, with no session too", async () => {
    const api = mock();
    expect((await api.courseOverview(FITTED)).timeline.term.own_calendar).toBe(false);
    await ownCalendar(api, FITTED);
    expect((await api.courseOverview(FITTED)).timeline.term.own_calendar).toBe(true);
    const plain = createMockApi({ latencyMs: 0 });
    const folder = "folder:demo-courses/course/DEMO101";
    await plain.setCourseDates(folder, {
      first_class: "2026-09-08",
      last_class: "2026-12-04",
      breaks: [],
    });
    expect(await plain.sessionCourses(folder)).toMatchObject({ session: null, courses: [] });
    expect((await plain.courseOverview(folder)).timeline.term.own_calendar).toBe(true);
  });

  it("copies a calendar whole, whatever its shape, like the facade", async () => {
    const reading = { kind: "reading_week", label: null } as const;
    const days = { first_class: "2026-09-08", last_class: "2026-12-04", exams_end: "2026-12-22" };
    const calendars: CourseDatesInput[] = [
      { ...days, breaks: [] },
      // A schedule from "Week 0", with a break its weeks skip.
      {
        ...days,
        first_week_number: 0,
        breaks: [{ ...reading, start: "2026-11-09", end: "2026-11-13", numbered: false }],
      },
      // Two parts (a full-year calendar).
      {
        ...days,
        exams_end: "2027-04-30",
        second_segment: {
          first_class: "2027-01-06",
          last_class: "2027-04-02",
          restart_numbering: false,
        },
        breaks: [],
      },
      // The second one from a Week 0 of its own.
      {
        ...days,
        exams_end: null,
        second_segment: {
          first_class: "2027-01-06",
          last_class: "2027-04-02",
          restart_numbering: true,
          first_week_number: 0,
        },
        breaks: [],
      },
      // No last day of classes.
      { first_class: "2026-09-08", breaks: [] },
    ];
    for (const calendar of calendars) {
      const api = mock();
      const before = (await api.courseOverview(LEGACY)).timeline.term;
      await api.setCourseDates(FITTED, calendar);
      const report = await api.applyCourseDatesTo(FITTED, [LEGACY]);
      expect(report.applied).toEqual([LEGACY]);
      const from = (await api.courseOverview(FITTED)).timeline.term;
      const to = (await api.courseOverview(LEGACY)).timeline.term;
      expect(to.teaching).toEqual(from.teaching);
      expect(to.breaks).toEqual(from.breaks);
      expect(to.exams_end).toBe(from.exams_end);
      expect(to.week_one_monday).toBe(from.week_one_monday);
      expect(to).toMatchObject({
        own_calendar: true,
        copied_calendar: true,
        student_dates_confirmed: true,
      });
      expect(from.copied_calendar).toBe(false);
      expect(to.teaching[1]?.first_week_number).toBe(
        calendar.second_segment?.first_week_number ?? from.teaching[1]?.first_week_number,
      );
      await api.restoreCourseDates(report.replaced);
      expect((await api.courseOverview(LEGACY)).timeline.term).toMatchObject({
        own_calendar: false,
        student_start: before.student_start,
        student_dates_confirmed: false,
        breaks: [],
      });
    }
  });

  it("offers and replaces a copied calendar, and brings it back by its id, like the facade", async () => {
    const api = mock();
    await ownCalendar(api, FITTED);
    const first = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    expect(first.replaced[0]?.calendar_id).toBeNull();
    // In force there, but not a calendar of its own: another copy may replace it.
    const row = async () =>
      (await api.sessionCourses(LEGACY)).courses.find((c) => c.course_id === UNLABELLED);
    expect(await row()).toMatchObject({ own_dates: true, own_calendar: false });
    const copied = (await api.courseOverview(UNLABELLED)).timeline;
    expect(copied.term.own_calendar).toBe(true);
    for (const save of [
      () => ownCalendar(api, LEGACY),
      // Plain dates take its place too.
      () =>
        api.setCourseDates(LEGACY, null).then(() => api.setCourseTerm(LEGACY, "2026-09-15", null)),
    ]) {
      await save();
      const second = await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
      expect(second.replaced[0]).toMatchObject({
        copied_from: FITTED,
        calendar_id: expect.any(Number),
      });
      expect((await api.courseOverview(UNLABELLED)).timeline).not.toEqual(copied);
      await api.restoreCourseDates(second.replaced);
      expect((await api.courseOverview(UNLABELLED)).timeline).toEqual(copied);
    }
    // An id that is no longer kept changes nothing, nor does a report that doesn't say what the
    // copy gave.
    const nothing = first.replaced.flatMap((r) => [
      { ...r, calendar_id: 999 },
      { ...r, given: null },
    ]);
    expect(await api.restoreCourseDates(nothing)).toEqual([]);
    expect((await api.courseOverview(UNLABELLED)).timeline).toEqual(copied);
    // Saved there, it is the course's own; plain dates saved there end it.
    await api.setCourseTerm(UNLABELLED, "2026-09-21", null);
    expect((await api.courseOverview(UNLABELLED)).timeline.term).toMatchObject({
      own_calendar: false,
      student_start: "2026-09-21",
    });
    await ownCalendar(api, UNLABELLED);
    expect((await row())?.own_calendar).toBe(true);
  });

  it("offers no course with a calendar in force for reading, saved or copied, like the facade", async () => {
    // In the middle of the term: a course whose dates are over isn't offered either.
    const now = () => new Date(2026, 9, 7, 12);
    const api = createMockApi({ latencyMs: 0, scenario: "proposals", now });
    const offered = async () => {
      const offers = (await api.syllabusReadingOffers()).map((o) => o.course_id);
      // The app's start asks for them too.
      const atStart = (await api.startupTasks()).calendar_offers.map((o) => o.course_id);
      expect(atStart).toEqual(offers);
      return offers;
    };
    const [course] = await offered();
    if (!course) throw new Error("the scenario offers a course");
    await ownCalendar(api, course);
    expect(await offered()).not.toContain(course);
    await api.setCourseDates(course, null);
    expect(await offered()).toContain(course);
    // Copied from another course of its session, and undone.
    const from = [FITTED, UNLABELLED].find((id) => id !== course) ?? FITTED;
    await ownCalendar(api, from);
    const report = await api.applyCourseDatesTo(from, [course]);
    expect(report.applied).toEqual([course]);
    expect(await offered()).not.toContain(course);
    await api.restoreCourseDates(report.replaced);
    expect(await offered()).toContain(course);
  });

  it("makes a copied calendar the course's own once saved or accepted there, and ends it when cleared", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "proposals" });
    await ownCalendar(api, UNLABELLED);
    const row = async () => {
      const listed = (await api.sessionCourses(UNLABELLED)).courses;
      const inForce = (await api.courseOverview(FITTED)).timeline.term.own_calendar;
      return [inForce, listed.find((c) => c.course_id === FITTED)?.own_calendar];
    };
    const copy = async () => {
      expect((await api.applyCourseDatesTo(UNLABELLED, [FITTED])).applied).toEqual([FITTED]);
      expect(await row()).toEqual([true, false]);
    };
    await copy();
    await api.setCourseDates(FITTED, null);
    expect(await row()).toEqual([false, false]);
    await copy();
    await ownCalendar(api, FITTED);
    expect(await row()).toEqual([true, true]);
    await api.setCourseDates(FITTED, null);
    await copy();
    const pending = (await api.courseCalendar(FITTED)).proposals[0];
    if (!pending) throw new Error("the scenario has a proposal for DEM332");
    await api.acceptCalendarProposal(pending.id, calendarToInput(pending.calendar));
    expect(await row()).toEqual([true, true]);
  });

  it("refuses to copy a calendar without a first day of classes, like the facade", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "proposals" });
    const pending = (await api.courseCalendar(UNLABELLED)).proposals[0];
    if (!pending) throw new Error("the scenario has a proposal for DEM240");
    // The mock accepts what it is given: the way to such a calendar here.
    await api.acceptCalendarProposal(pending.id, { exams_end: "2026-12-22", breaks: [] });
    expect((await api.sessionCourses(UNLABELLED)).copy_refused).toBe(true);
    await expect(api.applyCourseDatesTo(UNLABELLED, [FITTED])).rejects.toMatchObject({
      kind: "invalid",
      message: expect.stringContaining("no first day of classes"),
    });
  });

  it("counts the weeks from the first week's number, like the facade", async () => {
    const week = async (first_week_number?: number) => {
      const api = createMockApi({
        latencyMs: 0,
        scenario: "uoft-fall",
        now: () => new Date(2026, 9, 7, 12),
      });
      await api.setCourseDates(FITTED, {
        first_class: "2026-09-08",
        first_week_number,
        last_class: "2026-12-04",
        breaks: [],
      });
      return (await api.courseOverview(FITTED)).timeline.current_week;
    };
    expect(await week()).toBe(5);
    expect(await week(0)).toBe(4);
  });

  it("never gives a break's name along, whoever saved the calendar, like the facade", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "proposals" });
    const names = async (courseId: string) =>
      (await api.courseOverview(courseId)).timeline.term.breaks.map((b) => b.label);
    // DEM205's calendar was read from its materials.
    expect(await names(LEGACY)).toEqual(["Reading Week"]);
    await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    expect(await names(UNLABELLED)).toEqual([""]);
    // Saved in the dates form, which gives the name back as it got it.
    const { term } = (await api.courseOverview(LEGACY)).timeline;
    await api.setCourseDates(LEGACY, {
      first_class: term.teaching[0]?.first_class,
      last_class: term.teaching[0]?.last_class,
      breaks: term.breaks.map(({ kind, span, numbered, label }) => ({
        kind,
        ...span,
        numbered,
        label,
      })),
    });
    expect(await names(LEGACY)).toEqual(["Reading Week"]);
    await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    expect(await names(UNLABELLED)).toEqual([""]);
  });

  it("gives a doubt about the calendar along until it is saved there, like the facade", async () => {
    const now = () => new Date(2026, 9, 7, 12);
    const api = createMockApi({ latencyMs: 0, scenario: "proposals", now });
    const there = async () => (await api.courseOverview(UNLABELLED)).timeline;
    // DEM205's syllabus changed since its calendar was accepted.
    expect((await api.sessionCourses(LEGACY)).copy_in_doubt).toBe(true);
    expect((await api.courseOverview(LEGACY)).timeline.calendar).toBe("accepted_stale");
    await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    expect((await there()).term).toMatchObject({
      copied_calendar: true,
      anchor_confidence: "medium",
    });
    expect((await there()).confidence).not.toBe("high");
    // In doubt there too, so in a copy of the copy, until it is saved there.
    expect((await api.sessionCourses(UNLABELLED)).copy_in_doubt).toBe(true);
    await ownCalendar(api, UNLABELLED);
    expect((await there()).term.anchor_confidence).toBe("high");
    expect((await api.sessionCourses(UNLABELLED)).copy_in_doubt).toBe(false);
    // And a calendar nobody doubts is copied as sure as it is.
    await ownCalendar(api, LEGACY);
    await api.setCourseDates(UNLABELLED, null);
    await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    expect((await there()).term.anchor_confidence).toBe("high");
  });

  it("leaves alone in an Undo a course whose dates changed since, like the facade", async () => {
    const copies = [
      (api: ReturnType<typeof mock>) => api.setCourseTerm(FITTED, "2026-09-08", "2026-12-04"),
      (api: ReturnType<typeof mock>) => ownCalendar(api, FITTED),
    ];
    const changes = [
      (api: ReturnType<typeof mock>) => api.setCourseTerm(UNLABELLED, "2026-09-21", null),
      // The same dates, now the student's own there.
      (api: ReturnType<typeof mock>) => api.setCourseTerm(UNLABELLED, "2026-09-08", "2026-12-04"),
      (api: ReturnType<typeof mock>) => api.setCourseTerm(UNLABELLED, null, null),
      (api: ReturnType<typeof mock>) =>
        api
          .setCourseTerm(LEGACY, "2026-09-15", null)
          .then(() => api.applyCourseDatesTo(LEGACY, [UNLABELLED])),
    ];
    for (const copy of copies) {
      for (const change of changes) {
        const api = mock();
        await copy(api);
        const { replaced } = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
        await change(api);
        const since = (await api.courseOverview(UNLABELLED)).timeline;
        expect(await api.restoreCourseDates(replaced)).toEqual([]);
        expect((await api.courseOverview(UNLABELLED)).timeline).toEqual(since);
      }
    }
  });

  it("puts back exactly a course that had only a last day of classes, like the facade", async () => {
    const api = mock();
    await api.setCourseTerm(UNLABELLED, null, "2026-12-11");
    const { timeline: before, course } = await api.courseOverview(UNLABELLED);
    for (const first_week_number of [1, 0]) {
      await api.setCourseDates(FITTED, {
        first_class: "2026-09-15",
        first_week_number,
        last_class: "2026-12-04",
        breaks: [],
      });
      const { replaced } = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
      expect((await api.courseOverview(UNLABELLED)).timeline).not.toEqual(before);
      expect(await api.restoreCourseDates(replaced)).toEqual([UNLABELLED]);
      const after = await api.courseOverview(UNLABELLED);
      expect(after.timeline).toEqual(before);
      expect(after.course).toEqual(course);
    }
    // And one with dates from version 0.1 to check, with all its timeline said of them.
    const { timeline: legacy } = await api.courseOverview(LEGACY);
    expect(legacy.term.student_dates_confirmed).toBe(false);
    const report = await api.applyCourseDatesTo(FITTED, [LEGACY]);
    expect(await api.restoreCourseDates(report.replaced)).toEqual([LEGACY]);
    expect((await api.courseOverview(LEGACY)).timeline).toEqual(legacy);
    // Saved over a copy, the last day alone keeps nothing of the copy either.
    await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    await api.setCourseTerm(UNLABELLED, null, "2026-12-11");
    const { term } = (await api.courseOverview(UNLABELLED)).timeline;
    expect(term.teaching).toEqual(before.term.teaching);
    expect(term.week_one_monday).toEqual(before.term.week_one_monday);
  });

  it("leaves alone in an Undo a course with a calendar of its own since, like the facade", async () => {
    const api = mock();
    await api.setCourseTerm(FITTED, "2026-09-08", "2026-12-04");
    const report = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    expect(report.applied).toEqual([UNLABELLED]);
    // The course gets a calendar of its own before the Undo.
    await ownCalendar(api, UNLABELLED);
    const before = (await api.courseOverview(UNLABELLED)).timeline;
    await api.restoreCourseDates(report.replaced);
    const after = (await api.courseOverview(UNLABELLED)).timeline;
    expect(after.term).toEqual(before.term);
    expect(after.term).toMatchObject({ own_calendar: true, student_start: "2026-09-08" });
    expect(after.evidence_items).toEqual(before.evidence_items);
    // Applying again isn't told of an earlier copy: none came back.
    const listed = (await api.sessionCourses(FITTED)).courses;
    expect(listed.find((c) => c.course_id === UNLABELLED)?.own_calendar).toBe(true);
  });

  it("ends a course's copied mark when its dates are cleared with the dates form", async () => {
    const api = mock();
    await api.setCourseTerm(FITTED, "2026-09-08", null);
    await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    await api.setCourseDates(UNLABELLED, null);
    // Copied again: nothing to say it had come from FITTED before.
    const report = await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    expect(report.applied).toEqual([UNLABELLED]);
    expect(report.replaced[0]?.copied_from ?? null).toBeNull();
  });

  it("counts an accepted calendar as the course's own, and copies from it", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "proposals" });
    // DEM205 starts with an accepted calendar (gone stale): its own, like the facade says.
    expect((await api.courseCalendar(LEGACY)).status).toBe("accepted_stale");
    expect((await api.courseOverview(LEGACY)).timeline.term.own_calendar).toBe(true);
    const pending = (await api.courseCalendar(FITTED)).proposals[0];
    if (!pending) throw new Error("the scenario has a proposal for DEM332");
    await api.acceptCalendarProposal(pending.id, calendarToInput(pending.calendar));
    const listed = (await api.sessionCourses(UNLABELLED)).courses;
    expect(listed.find((c) => c.course_id === FITTED)?.own_calendar).toBe(true);
    expect(listed.find((c) => c.course_id === LEGACY)?.own_calendar).toBe(true);
    await api.setCourseTerm(UNLABELLED, "2026-09-15", null);
    expect((await api.applyCourseDatesTo(UNLABELLED, [FITTED, LEGACY])).skipped).toEqual([
      { course_id: FITTED, reason: "own_calendar" },
      { course_id: LEGACY, reason: "own_calendar" },
    ]);
    const segments = pending.calendar.segments;
    expect(segments[0]?.first_class).not.toBe("2026-09-15");
    expect((await api.applyCourseDatesTo(FITTED, [UNLABELLED])).applied).toEqual([UNLABELLED]);
    const there = (await api.courseOverview(UNLABELLED)).timeline.term;
    expect(there.teaching).toEqual(segments);
    expect(there.breaks).toHaveLength(pending.calendar.breaks.length);
    expect(there.exams_end).toBe(pending.calendar.exam_period?.end);
  });

  it("keeps a course's own calendar when its term dates are saved, like the facade", async () => {
    const api = mock();
    await ownCalendar(api, FITTED);
    await api.setCourseTerm(FITTED, "2026-09-15", null);
    const term = (await api.courseOverview(FITTED)).timeline.term;
    expect(term).toMatchObject({ student_start: "2026-09-15", student_end: null });
    expect(term.teaching[0]).toMatchObject({ first_class: "2026-09-08", last_class: "2026-12-04" });
    expect((await api.courseOverview(FITTED)).timeline.term.own_calendar).toBe(true);
    // A course with a calendar and no term dates of its own: own_calendar, not own_dates.
    await api.setCourseTerm(FITTED, null, null);
    const listed = (await api.sessionCourses(UNLABELLED)).courses.find(
      (c) => c.course_id === FITTED,
    );
    expect(listed).toMatchObject({ own_calendar: true, own_dates: false });
  });

  it("counts a calendar the scenario starts with as the course's own", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "phases" });
    const course = (await api.listCourses()).find((c) => c.course.code === "PHS180Y");
    if (!course) throw new Error("the phases scenario has PHS180Y");
    expect(course.timeline.calendar).toBe("accepted");
    expect((await api.courseOverview(course.course.id)).timeline.term.own_calendar).toBe(true);
    // Cleared with the dates form, it is gone.
    await api.setCourseDates(course.course.id, null);
    expect((await api.courseOverview(course.course.id)).timeline).toMatchObject({
      calendar: "none",
      term: { own_calendar: false, teaching: [] },
    });
  });

  it("puts every course back exactly, unconfirmed dates from version 0.1 included", async () => {
    const api = mock();
    const before = (await api.courseOverview(LEGACY)).timeline.term;
    await api.setCourseTerm(FITTED, "2026-09-08", "2026-12-04");
    const report = await api.applyCourseDatesTo(FITTED, [UNLABELLED, LEGACY]);
    const gave = given("2026-09-08", "2026-12-04");
    expect(report.replaced).toEqual([
      { course_id: UNLABELLED, start: null, end: null, legacy: false, ...noEarlier, ...gave },
      {
        course_id: LEGACY,
        start: before.student_start,
        end: null,
        legacy: true,
        ...noEarlier,
        ...gave,
      },
    ]);
    await api.restoreCourseDates(report.replaced);
    const legacy = (await api.courseOverview(LEGACY)).timeline.term;
    expect(legacy).toMatchObject({
      anchor_origin: "legacy",
      student_start: before.student_start,
      student_dates_confirmed: false,
    });
    const unlabelled = (await api.courseOverview(UNLABELLED)).timeline.term;
    expect(unlabelled.student_start ?? null).toBeNull();
    expect(unlabelled.anchor).not.toBe("student_confirmed");
  });
});
