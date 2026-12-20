import { act, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { addDays } from "@/api/mock/calendar";
import type { CourseDatesInput, EvidenceItem, TermResolution } from "@/api/types";
import i18n from "@/i18n";
import { keepLegacyDates } from "@/test/legacyDates";
import { openCourse } from "../testing";

// The course dates form. Courses of the uoft-fall and phases mock scenarios.
const UNLABELLED = "canvas:canvas.demo.test/course/240";
const FITTED = "canvas:canvas.demo.test/course/332"; // week from the professor's posts
const LEGACY = "canvas:canvas.demo.test/course/205"; // a v0.1 start date to check
const FULL_YEAR = "canvas:canvas.demo.test/course/PHS180";

async function openForm(courseId: string, scenario: "uoft-fall" | "phases") {
  const result = await openCourse(courseId, { query: "tab=timeline", scenario });
  const form = screen.getByRole("form", { name: "Course dates" });
  return { ...result, form };
}

describe("course dates form v2", () => {
  it("saves classes, the end of exams and a break", async () => {
    const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
    const setDates = vi.spyOn(api, "setCourseDates");
    const f = within(form);
    // Nothing to prefill: the Canvas window was set aside.
    expect(f.getByLabelText("First day of classes")).toHaveValue("");

    await user.type(f.getByLabelText("First day of classes"), "2026-09-08");
    await user.type(f.getByLabelText("Last day of classes (optional)"), "2026-12-08");
    await user.type(f.getByLabelText("End of exams (optional)"), "2026-12-22");
    expect(f.getByText("No breaks added.")).toBeInTheDocument();
    await user.click(f.getByRole("button", { name: "Add a break" }));
    const row = f.getByRole("group", { name: "Break 1" });
    await waitFor(() => expect(within(row).getByLabelText("First day")).toHaveFocus());
    await user.type(within(row).getByLabelText("First day"), "2026-10-12");
    await user.type(within(row).getByLabelText("Last day"), "2026-10-16");
    await user.type(within(row).getByLabelText("Name (optional)"), "Reading Week");
    await user.click(f.getByRole("button", { name: "Save dates" }));

    expect(setDates).toHaveBeenCalledWith(UNLABELLED, {
      first_class: "2026-09-08",
      first_week_number: 1,
      last_class: "2026-12-08",
      exams_end: "2026-12-22",
      final_exam_on: null,
      no_final_exam: false,
      breaks: [
        {
          kind: "reading_week",
          start: "2026-10-12",
          end: "2026-10-16",
          numbered: false,
          label: "Reading Week",
        },
      ],
      second_segment: null,
    });
    expect(await screen.findByText("Saved, and used in 1 other course")).toBeInTheDocument();
    expect(f.getByRole("button", { name: "Clear my dates" })).toBeInTheDocument();
  });

  it("refuses two breaks in one week, and says which rule that is", async () => {
    const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
    const setDates = vi.spyOn(api, "setCourseDates");
    const f = within(form);
    await user.type(f.getByLabelText("First day of classes"), "2026-09-08");
    await user.type(f.getByLabelText("Last day of classes (optional)"), "2026-12-08");
    const addBreak = async (index: number, start: string, end: string) => {
      await user.click(f.getByRole("button", { name: "Add a break" }));
      const row = within(f.getByRole("group", { name: `Break ${index}` }));
      await user.type(row.getByLabelText("First day"), start);
      await user.type(row.getByLabelText("Last day"), end);
      return row;
    };
    const first = await addBreak(1, "2026-10-14", "2026-10-16");
    await addBreak(2, "2026-10-12", "2026-10-16");
    await user.click(f.getByRole("button", { name: "Save dates" }));
    expect(
      f.getByText("Two of these breaks share a day. Change one of them, or make them one break."),
    ).toBeInTheDocument();
    expect(setDates).not.toHaveBeenCalled();

    // A holiday in the reading week is one of its own.
    await user.clear(first.getByLabelText("First day"));
    await user.type(first.getByLabelText("First day"), "2026-10-16");
    await user.click(f.getByRole("button", { name: "Save dates" }));
    expect(await screen.findByText(/^Saved/)).toBeInTheDocument();
    expect(setDates).toHaveBeenCalledTimes(1);
  });

  it("refuses dates out of order before saving", async () => {
    const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
    const setDates = vi.spyOn(api, "setCourseDates");
    const f = within(form);
    await user.type(f.getByLabelText("First day of classes"), "2026-12-08");
    await user.type(f.getByLabelText("Last day of classes (optional)"), "2026-09-08");
    await user.click(f.getByRole("button", { name: "Save dates" }));
    expect(setDates).not.toHaveBeenCalled();
    expect(f.getByText(/^These dates are out of order\./)).toBeInTheDocument();
    expect(f.getByLabelText("First day of classes")).toHaveAttribute("aria-invalid", "true");
  });

  it("removes a break and returns focus to Add a break", async () => {
    const { user, form } = await openForm(UNLABELLED, "uoft-fall");
    const f = within(form);
    await user.click(f.getByRole("button", { name: "Add a break" }));
    await user.click(f.getByRole("button", { name: "Remove break 1" }));
    expect(f.queryByRole("group", { name: "Break 1" })).toBeNull();
    expect(f.getByRole("button", { name: "Add a break" })).toHaveFocus();
  });

  it("prefills a full-year course's second part and saves how its weeks are numbered", async () => {
    const { user, api, form } = await openForm(FULL_YEAR, "phases");
    const setDates = vi.spyOn(api, "setCourseDates");
    const f = within(form);
    expect(f.getByRole("checkbox", { name: /has a second part/ })).toBeChecked();
    const second = f.getByRole("group", { name: "Second part" });
    expect(within(second).getByLabelText("First day of classes")).not.toHaveValue("");
    // The fixture continues the numbering (week 13 after 12 weeks).
    expect(
      within(second).getByRole("radio", { name: "Continue from the first part" }),
    ).toBeChecked();
    expect(f.getByRole("group", { name: "Break 1" })).toBeInTheDocument();

    await user.click(within(second).getByRole("radio", { name: "Start again at week 1" }));
    await user.click(f.getByRole("button", { name: "Save dates" }));
    expect(setDates).toHaveBeenCalledWith(
      FULL_YEAR,
      expect.objectContaining({
        second_segment: expect.objectContaining({ restart_numbering: true }),
      }),
    );
  });

  it("clears the student's calendar", async () => {
    const { user, api, form } = await openForm(FULL_YEAR, "phases");
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.click(within(form).getByRole("button", { name: "Clear my dates" }));
    expect(setDates).toHaveBeenCalledWith(FULL_YEAR, null);
    expect(await screen.findByText("Your dates were cleared")).toBeInTheDocument();
    // The button is gone: the focus is on Save, not lost.
    await waitFor(() =>
      expect(within(form).queryByRole("button", { name: "Clear my dates" })).toBeNull(),
    );
    expect(within(form).getByRole("button", { name: "Save dates" })).toHaveFocus();
  });
});

const fallTerm = () => createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "uoft-fall" });

/** A calendar with everything that goes along: "Week 0", a break and the end of exams. */
const CALENDAR: CourseDatesInput = {
  first_class: "2026-09-08",
  first_week_number: 0,
  last_class: "2026-12-04",
  exams_end: "2026-12-22",
  final_exam_on: null,
  no_final_exam: false,
  breaks: [
    {
      kind: "reading_week",
      start: "2026-10-26",
      end: "2026-10-30",
      numbered: false,
      label: "Reading Week",
    },
  ],
  second_segment: null,
};

/** The dates form of a course, over an API the test has set up. */
async function openOver(api: PageLampApi, courseId: string) {
  const result = await openCourse(courseId, { query: "tab=timeline", api });
  return { ...result, form: screen.getByRole("form", { name: "Course dates" }) };
}

/** A day after the first day of classes of a course whose dates follow today in the mock. */
const daysIn = async (api: PageLampApi, courseId: string, days: number) =>
  addDays((await termOf(api, courseId)).week_one_monday as string, days);

const termOf = async (api: PageLampApi, courseId: string) =>
  (await api.courseOverview(courseId)).timeline.term;
const others = () => screen.findByRole("group", { name: "Also use these dates in" });
const otherCourse = async (name: RegExp) => within(await others()).getByRole("checkbox", { name });
const saveButton = () => screen.getByRole("button", { name: "Save dates" });

/** The term of `courseId` as another resolver would say it, until dates are saved there. */
function resolvedAs(api: PageLampApi, courseId: string, patch: Partial<TermResolution>) {
  const overview = api.courseOverview;
  vi.spyOn(api, "courseOverview").mockImplementation(async (id) => {
    const real = await overview(id);
    if (id !== courseId || real.timeline.term.own_calendar) return real;
    const term = { ...real.timeline.term, ...patch };
    return { ...real, timeline: { ...real.timeline, term } };
  });
}

/** What the school's calendar gives a fall course: both days, a reading week and the exams. */
const SCHOOL: Partial<TermResolution> = {
  anchor: "institution_calendar",
  week_one_monday: "2026-09-07",
  teaching: [{ first_class: "2026-09-08", last_class: "2026-12-08", first_week_number: 1 }],
  breaks: [
    {
      kind: "reading_week",
      span: { start: "2026-10-26", end: "2026-10-30" },
      numbered: false,
      label: "Reading week",
    },
  ],
  exams_end: "2026-12-22",
};

const FILLED_IN = "Filled in with the dates PageLamp is using now.";
const ONLY_DATES =
  "Other courses of this term. Only the first and last day of classes you saved go along, not breaks or an end of exams. Untick any you want to leave as they are.";
const WHOLE_CALENDAR =
  "Other courses of this term. The breaks, the week numbers and the end of exams go along. Untick any you want to leave as they are.";

describe("course dates form v2 — the student's own dates are in the fields", () => {
  const fields = (form: HTMLElement) => ({
    first: within(form).getByLabelText("First day of classes"),
    last: within(form).getByLabelText("Last day of classes (optional)"),
    exams: within(form).getByLabelText("End of exams (optional)"),
  });

  it("shows a last day saved alone before the school's, and keeps it on Save", async () => {
    const api = fallTerm();
    await api.setCourseTerm(FITTED, null, "2026-12-04");
    resolvedAs(api, FITTED, SCHOOL);
    const { user, form } = await openOver(api, FITTED);
    const { first, last, exams } = fields(form);
    expect(first).toHaveValue("2026-09-08");
    expect(last).toHaveValue("2026-12-04");
    expect(exams).toHaveValue("2026-12-22");
    expect(within(form).getByRole("group", { name: "Break 1" })).toBeInTheDocument();
    // The first day, the break and the exams are PageLamp's.
    expect(within(form).getByText(FILLED_IN)).toBeInTheDocument();
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.click(within(form).getByRole("button", { name: "Remove break 1" }));
    await user.click(saveButton());
    await screen.findByText("Saved, and used in 1 other course");
    expect(setDates).toHaveBeenCalledWith(
      FITTED,
      expect.objectContaining({ last_class: "2026-12-04" }),
    );
    expect((await termOf(api, UNLABELLED)).teaching[0]?.last_class).toBe("2026-12-04");
  });

  it("shows a last day saved alone where PageLamp has no dates", async () => {
    const api = fallTerm();
    await api.setCourseTerm(UNLABELLED, null, "2026-12-04");
    resolvedAs(api, UNLABELLED, { anchor: "none", week_one_monday: null, teaching: [] });
    const { user, form } = await openOver(api, UNLABELLED);
    const { first, last } = fields(form);
    expect(first).toHaveValue("");
    expect(last).toHaveValue("2026-12-04");
    expect(within(form).queryByText(FILLED_IN)).toBeNull();
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.type(first, "2026-09-08");
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    expect(setDates).toHaveBeenCalledWith(
      UNLABELLED,
      expect.objectContaining({ first_class: "2026-09-08", last_class: "2026-12-04" }),
    );
  });

  it("shows a 0.1 last day PageLamp set aside, so an unchanged Save confirms what is shown", async () => {
    const api = fallTerm();
    await keepLegacyDates(api, FITTED, { start: "2026-09-08", end: "2026-09-20" });
    resolvedAs(api, FITTED, SCHOOL);
    const { user, form } = await openOver(api, FITTED);
    const { first, last, exams } = fields(form);
    expect(first).toHaveValue("2026-09-08");
    expect(last).toHaveValue("2026-09-20");
    // The school's other dates don't fit that end: they aren't offered as if they did.
    expect(exams).toHaveValue("");
    expect(within(form).getByText("No breaks added.")).toBeInTheDocument();
    await others();
    await user.click(saveButton());
    await screen.findByText("Saved, and used in 1 other course");
    expect(await termOf(api, UNLABELLED)).toMatchObject({
      student_start: "2026-09-08",
      student_end: "2026-09-20",
    });
  });

  it("confirms no 0.1 dates out of order, which 0.1 didn't check", async () => {
    const api = fallTerm();
    await keepLegacyDates(api, FITTED, { start: "2026-12-04", end: "2026-09-08" });
    resolvedAs(api, FITTED, {});
    const { user, form } = await openOver(api, FITTED);
    await others();
    const calls = [vi.spyOn(api, "confirmCourseDates"), vi.spyOn(api, "applyCourseDatesTo")];
    await user.click(saveButton());
    expect(within(form).getByRole("alert")).toHaveTextContent(/^These dates are out of order\./);
    for (const call of calls) expect(call).not.toHaveBeenCalled();
  });

  it("puts a last day of a full-year course in the part it ends", async () => {
    const year: Partial<TermResolution> = {
      teaching: [
        { first_class: "2026-09-08", last_class: "2026-12-04", first_week_number: 1 },
        { first_class: "2027-01-11", last_class: "2027-04-09", first_week_number: 14 },
      ],
      breaks: [],
      exams_end: null,
    };
    for (const [end, parts] of [
      ["2027-04-02", ["2026-12-04", "2027-04-02"]],
      ["2026-12-01", ["2026-12-01"]],
    ] as const) {
      const api = fallTerm();
      await api.setCourseTerm(FITTED, null, end);
      resolvedAs(api, FITTED, year);
      const { form, unmount } = await openOver(api, FITTED);
      const shown = within(form).getAllByLabelText(/^Last day of classes/);
      expect(shown.map((input) => (input as HTMLInputElement).value)).toEqual(parts);
      unmount();
    }
  });

  it("says which dates go along: two of them, or a whole calendar once one is saved", async () => {
    const api = fallTerm();
    await api.setCourseTerm(FITTED, "2026-09-08", null);
    resolvedAs(api, FITTED, SCHOOL);
    const { user, form } = await openOver(api, FITTED);
    const group = await others();
    // The fields show the school's break and exams: these aren't what Save gives now.
    expect(fields(form).exams).toHaveValue("2026-12-22");
    expect(within(group).getByText(ONLY_DATES)).toBeInTheDocument();
    expect(within(group).queryByText(WHOLE_CALENDAR)).toBeNull();
    await user.clear(fields(form).exams);
    expect(within(group).getByText(WHOLE_CALENDAR)).toBeInTheDocument();
    expect(within(group).queryByText(ONLY_DATES)).toBeNull();
    // Saved: a calendar now, which goes along whole without a change too.
    await user.click(saveButton());
    await screen.findByText("Saved, and used in 1 other course");
    expect(within(await others()).getByText(WHOLE_CALENDAR)).toBeInTheDocument();
  });
});

describe("course dates form v2 — a calendar PageLamp isn't sure about", () => {
  const IN_DOUBT =
    "PageLamp isn't sure about all of these dates. If they match your outline, save them.";
  const COPY_IN_DOUBT =
    "PageLamp isn't sure about these dates, which were copied from another course. If they're right for this one, save them.";
  /** DEM205's calendar is in force there, and its syllabus changed since. */
  const stale = () => createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });

  it("lets its dates be saved as they are: the student's word, here and where they go", async () => {
    const api = stale();
    const before = await termOf(api, LEGACY);
    const { user, form } = await openOver(api, LEGACY);
    await others();
    expect(within(form).getByText(IN_DOUBT)).toBeInTheDocument();
    expect(within(form).queryByText(COPY_IN_DOUBT)).toBeNull();
    const ticked = within(await others()).getAllByRole("checkbox", { checked: true });
    expect(ticked.length).toBeGreaterThan(0);
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    await waitFor(() => expect(screen.queryByText(IN_DOUBT)).toBeNull());
    expect(await termOf(api, LEGACY)).toMatchObject({
      anchor_confidence: "high",
      teaching: before.teaching,
      breaks: before.breaks,
    });
    expect((await termOf(api, UNLABELLED)).anchor_confidence).toBe("high");
  });

  it("lets the copy be saved as it is, which settles it", async () => {
    const api = stale();
    await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    expect((await termOf(api, UNLABELLED)).anchor_confidence).toBe("medium");
    const { user, form } = await openOver(api, UNLABELLED);
    expect(within(form).getByText(COPY_IN_DOUBT)).toBeInTheDocument();
    for (const box of within(await others()).getAllByRole("checkbox", { checked: true })) {
      await user.click(box);
    }
    expect(screen.queryByText(IN_DOUBT)).toBeNull();
    expect(saveButton()).toHaveAttribute("aria-disabled", "false");
    await user.click(saveButton());
    await screen.findByText("Course dates saved");
    expect(await termOf(api, UNLABELLED)).toMatchObject({
      anchor_confidence: "high",
      copied_calendar: false,
    });
    expect(within(form).queryByText(COPY_IN_DOUBT)).toBeNull();
    // Nothing left to say about them.
    await waitFor(() => expect(saveButton()).toHaveAttribute("aria-disabled", "true"));
  });

  it("lets a calendar without a break be saved as it is, where the school has one", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, { ...CALENDAR, breaks: [] });
    const BREAKS_UNKNOWN = /^PageLamp found no break in your materials/;
    const overview = api.courseOverview;
    const save = api.setCourseDates;
    let saved = false;
    api.setCourseDates = vi.fn(async (id, dates) => {
      saved = true;
      return save(id, dates);
    });
    api.courseOverview = vi.fn(async (id) => {
      const real = await overview(id);
      if (id !== FITTED || saved) return real;
      const unknown: EvidenceItem = { code: "breaks_unknown", params: [] };
      const evidence_items = [...real.timeline.evidence_items, unknown];
      return { ...real, timeline: { ...real.timeline, evidence_items } };
    });
    const { user, form } = await openOver(api, FITTED);
    expect(within(form).getByText(BREAKS_UNKNOWN)).toBeInTheDocument();
    expect(within(form).queryByText(IN_DOUBT)).toBeNull();
    for (const box of within(await others()).getAllByRole("checkbox", { checked: true })) {
      await user.click(box);
    }
    expect(saveButton()).toHaveAttribute("aria-disabled", "false");
    await user.click(saveButton());
    await screen.findByText("Course dates saved");
    expect(api.setCourseDates).toHaveBeenCalledWith(
      FITTED,
      expect.objectContaining({ breaks: [] }),
    );
    await waitFor(() => expect(screen.queryByText(BREAKS_UNKNOWN)).toBeNull());
    await waitFor(() => expect(saveButton()).toHaveAttribute("aria-disabled", "true"));
  });

  it("asks nothing about a copy of a calendar nobody doubts", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, CALENDAR);
    await api.applyCourseDatesTo(FITTED, [UNLABELLED]);
    const { form } = await openOver(api, UNLABELLED);
    await others();
    expect(within(form).queryByText(COPY_IN_DOUBT)).toBeNull();
    expect(screen.queryByText(IN_DOUBT)).toBeNull();
  });
});

describe("course dates form v2 — also use these dates in", () => {
  it("offers the other courses, and says that breaks, week numbers and exams go along", async () => {
    await openForm(FITTED, "uoft-fall");
    const group = await others();
    expect(
      within(group).getByText(
        "Other courses of this term. The breaks, the week numbers and the end of exams go along. Untick any you want to leave as they are.",
      ),
    ).toBeInTheDocument();
    expect(await otherCourse(/DEM240H5/)).toBeChecked();
    const withOwn = await otherCourse(/DEM205H5/);
    expect(withOwn).not.toBeChecked();
    expect(withOwn).toHaveAccessibleDescription("Has its own dates: they would be replaced.");
  });

  it("gives the calendar saved here to the courses ticked, whole, and says so once", async () => {
    const api = fallTerm();
    const { user, form } = await openOver(api, UNLABELLED);
    await user.click(await otherCourse(/DEM332H5/));
    await user.click(await otherCourse(/DEM205H5/));
    const f = within(form);
    const apply = vi.spyOn(api, "applyCourseDatesTo");
    await user.type(f.getByLabelText("First day of classes"), "2026-09-08");
    await user.type(f.getByLabelText("Last day of classes (optional)"), "2026-12-04");
    await user.type(f.getByLabelText("End of exams (optional)"), "2026-12-22");
    await user.click(f.getByRole("button", { name: "Add a break" }));
    const row = within(f.getByRole("group", { name: "Break 1" }));
    await user.type(row.getByLabelText("First day"), "2026-10-26");
    await user.type(row.getByLabelText("Last day"), "2026-10-30");
    await user.click(saveButton());
    expect(await screen.findByText("Saved, and used in 1 other course")).toBeInTheDocument();
    expect(screen.queryByText("Course dates saved")).toBeNull();
    // DEM332H5 was unticked, DEM205H5 ticked.
    expect(apply).toHaveBeenCalledWith(UNLABELLED, [LEGACY]);
    const there = await termOf(api, LEGACY);
    expect(there).toMatchObject({ own_calendar: true, exams_end: "2026-12-22" });
    expect(there.breaks.map((b) => b.span)).toEqual([{ start: "2026-10-26", end: "2026-10-30" }]);
    expect((await termOf(api, FITTED)).own_calendar).toBe(false);
    // The one that got them is unticked now, and nothing is left to give: Save waits.
    await waitFor(async () => expect(await otherCourse(/DEM205H5/)).not.toBeChecked());
    expect(saveButton()).toHaveAttribute("aria-disabled", "true");
  });

  it.each([
    ["a whole calendar", (api: PageLampApi) => api.setCourseDates(FITTED, CALENDAR), CALENDAR],
    ["plain dates", (api: PageLampApi) => api.setCourseTerm(FITTED, "2026-09-08", null), null],
  ])(
    "gives on %s the student has here without a change, and saves nothing here",
    async (_, set, calendar) => {
      const api = fallTerm();
      await set(api);
      const before = await termOf(api, FITTED);
      const { user } = await openOver(api, FITTED);
      expect(await otherCourse(/DEM240H5/)).toBeChecked();
      const save = [vi.spyOn(api, "setCourseDates"), vi.spyOn(api, "confirmCourseDates")];
      expect(saveButton()).toHaveAttribute("aria-disabled", "false");
      await user.click(saveButton());
      expect(await screen.findByText("Saved, and used in 1 other course")).toBeInTheDocument();
      for (const call of save) expect(call).not.toHaveBeenCalled();
      expect(await termOf(api, FITTED)).toEqual(before);
      const there = await termOf(api, UNLABELLED);
      expect(there.teaching).toEqual(before.teaching);
      expect(there.breaks).toHaveLength(calendar ? 1 : 0);
      expect(there.own_calendar).toBe(!!calendar);
    },
  );

  it("confirms dates kept from version 0.1 here before giving them on", async () => {
    const api = fallTerm();
    const { user } = await openOver(api, LEGACY);
    await others();
    const own = (await termOf(api, LEGACY)).student_start;
    const saved = vi.spyOn(api, "setCourseDates");
    await user.click(saveButton());
    expect(await screen.findByText("Saved, and used in 2 other courses")).toBeInTheDocument();
    // As they are: the student's date, not what the form was filled in with around it.
    expect(saved).not.toHaveBeenCalled();
    expect(await termOf(api, LEGACY)).toMatchObject({
      student_dates_confirmed: true,
      own_calendar: false,
    });
    expect(await termOf(api, UNLABELLED)).toMatchObject({
      student_start: own,
      student_end: null,
      own_calendar: false,
    });
  });

  it("gives on a last day of classes kept alone from version 0.1, once confirmed", async () => {
    // A last day is no anchor of its own, but it is the student's: to give on, and to clear.
    const api = fallTerm();
    // After the first day PageLamp shows there, which follows today in the mock.
    const end = await daysIn(api, FITTED, 88);
    await keepLegacyDates(api, FITTED, { start: null, end });
    const overview = api.courseOverview;
    vi.spyOn(api, "courseOverview").mockImplementation(async (courseId) => {
      const real = await overview(courseId);
      const { term } = real.timeline;
      if (courseId !== FITTED || term.student_start) return real;
      const anchored = { ...term, anchor: "published_week_labels" } as const;
      return { ...real, timeline: { ...real.timeline, term: anchored } };
    });
    const { user, form } = await openOver(api, FITTED);
    await others();
    expect(within(form).getByRole("button", { name: "Clear my dates" })).toBeInTheDocument();
    await user.click(saveButton());
    expect(await screen.findByText("Saved, and used in 1 other course")).toBeInTheDocument();
    expect((await termOf(api, FITTED)).student_dates_confirmed).toBe(true);
    expect((await termOf(api, UNLABELLED)).student_end).toBe(end);
  });

  it("gives nothing when this course has no dates of the student's: a prefill isn't theirs", async () => {
    const api = fallTerm();
    const { user, form } = await openOver(api, FITTED);
    expect(await otherCourse(/DEM240H5/)).toBeChecked();
    expect(within(form).getByLabelText("First day of classes")).not.toHaveValue("");
    const apply = vi.spyOn(api, "applyCourseDatesTo");
    expect(saveButton()).toHaveAttribute("aria-disabled", "true");
    await user.click(saveButton());
    expect(apply).not.toHaveBeenCalled();
  });

  it("gives nothing from a calendar that can't be copied until its dates are saved", async () => {
    // A calendar in force with no first day of classes: the weeks come from elsewhere.
    const api = fallTerm();
    const [listing, overview] = [api.sessionCourses, api.courseOverview];
    let refused = true;
    vi.spyOn(api, "sessionCourses").mockImplementation(async (courseId) => ({
      ...(await listing(courseId)),
      copy_refused: refused,
    }));
    vi.spyOn(api, "courseOverview").mockImplementation(async (courseId) => {
      const real = await overview(courseId);
      if (!refused || courseId !== FITTED) return real;
      const term = { ...real.timeline.term, own_calendar: true, teaching: [] };
      return { ...real, timeline: { ...real.timeline, term } };
    });
    const { user, form } = await openOver(api, FITTED);
    expect(await otherCourse(/DEM240H5/)).toBeChecked();
    expect(saveButton()).toHaveAttribute("aria-disabled", "true");
    // It is the student's all the same: to clear here, or to give a first day.
    expect(within(form).getByRole("button", { name: "Clear my dates" })).toBeInTheDocument();
    const first = within(form).getByLabelText("First day of classes");
    await user.clear(first);
    await user.type(first, "2026-09-08");
    refused = false;
    await user.click(saveButton());
    expect(await screen.findByText("Saved, and used in 1 other course")).toBeInTheDocument();
    expect((await termOf(api, UNLABELLED)).teaching[0]?.first_class).toBe("2026-09-08");
  });

  it("offers no other course where these dates start later than the term, and says so", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, {
      ...CALENDAR,
      first_class: "2026-09-21",
      first_week_number: 3,
    });
    const apply = vi.spyOn(api, "applyCourseDatesTo");
    const { user, form } = await openOver(api, FITTED);
    expect(
      await within(form).findByText(
        "These dates start later than the term, so they stay in this course.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Also use these dates in" })).toBeNull();
    // They are saved here as any others.
    await user.clear(within(form).getByLabelText("End of exams (optional)"));
    await user.click(saveButton());
    expect(await screen.findByText("Course dates saved")).toBeInTheDocument();
    expect(apply).not.toHaveBeenCalled();
  });

  it("replaces a copied calendar when ticked, and Undo puts it back by what the copy said", async () => {
    const api = fallTerm();
    await api.setCourseDates(LEGACY, CALENDAR);
    await api.applyCourseDatesTo(LEGACY, [UNLABELLED]);
    await api.setCourseDates(FITTED, { first_class: "2026-09-14", breaks: [] });
    const before = (await api.courseOverview(UNLABELLED)).timeline;
    const { user } = await openOver(api, FITTED);
    // Copied, so not a calendar of its own: offered, unticked, and said that it is replaced.
    const box = await otherCourse(/DEM240H5/);
    expect(box).toBeEnabled();
    expect(box).not.toBeChecked();
    expect(box).toHaveAccessibleDescription("Has its own dates: they would be replaced.");
    // One with a calendar of its own stays out.
    expect(await otherCourse(/DEM205H5/)).toBeDisabled();
    await user.click(box);
    const apply = vi.spyOn(api, "applyCourseDatesTo");
    const restore = vi.spyOn(api, "restoreCourseDates");
    await user.click(saveButton());
    await screen.findByText("Saved, and used in 1 other course");
    expect((await termOf(api, UNLABELLED)).teaching[0]?.first_class).toBe("2026-09-14");
    const report = await apply.mock.results[0]?.value;
    expect(report.replaced[0].calendar_id).toEqual(expect.any(Number));
    await user.click(screen.getByRole("button", { name: "Undo" }));
    await screen.findByText("1 other course is back as it was");
    // Every field as the copy gave it: the calendar comes back by its id.
    expect(restore).toHaveBeenCalledWith(report.replaced);
    expect((await api.courseOverview(UNLABELLED)).timeline).toEqual(before);
  });

  it("leaves a course whose dates changed since as it is on Undo, and says so", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, CALENDAR);
    const { user } = await openOver(api, FITTED);
    await user.click(await otherCourse(/DEM205H5/));
    expect(await otherCourse(/DEM240H5/)).toBeChecked();
    await user.click(saveButton());
    await screen.findByText("Saved, and used in 2 other courses");
    // Meanwhile, dates of its own are saved in one of them.
    await api.setCourseTerm(UNLABELLED, "2026-09-21", null);
    await user.click(screen.getByRole("button", { name: "Undo" }));
    expect(
      await screen.findByText(
        /^Left as it is: DEM240H5[^.]*\. Its dates changed since they were copied there\.$/,
      ),
    ).toBeInTheDocument();
    expect(await screen.findByText("1 other course is back as it was")).toBeInTheDocument();
    expect((await termOf(api, UNLABELLED)).student_start).toBe("2026-09-21");
    expect((await termOf(api, LEGACY)).own_calendar).toBe(false);
  });

  it("ticks a course again that Undo emptied", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, CALENDAR);
    const { user } = await openOver(api, FITTED);
    expect(await otherCourse(/DEM240H5/)).toBeChecked();
    await user.click(saveButton());
    await screen.findByText("Saved, and used in 1 other course");
    await waitFor(async () => expect(await otherCourse(/DEM240H5/)).not.toBeChecked());
    await user.click(screen.getByRole("button", { name: "Undo" }));
    await screen.findByText("1 other course is back as it was");
    await waitFor(async () => expect(await otherCourse(/DEM240H5/)).toBeChecked());
    expect(saveButton()).toHaveAttribute("aria-disabled", "false");
  });

  it("says where a calendar of its own is changed: in that course, whatever it is called", async () => {
    const api = fallTerm();
    await api.setCourseTerm(FITTED, "2026-09-08", null);
    const hostile = "Lab {{courses}} $t(common:errors.internal) <b>x</b> \u0000 end";
    const listing = api.sessionCourses;
    vi.spyOn(api, "sessionCourses").mockImplementation(async (courseId) => {
      const listed = await listing(courseId);
      const named = (c: (typeof listed.courses)[number]) =>
        c.course_id === UNLABELLED ? { ...c, code: hostile } : c;
      return { ...listed, courses: listed.courses.map(named) };
    });
    vi.spyOn(api, "applyCourseDatesTo").mockResolvedValue({
      applied: [],
      skipped: [{ course_id: UNLABELLED, reason: "own_calendar" }],
      replaced: [],
    });
    const { user } = await openOver(api, FITTED);
    await otherCourse(/Lab/);
    await user.click(saveButton());
    const said = await screen.findByText(/^Not used in Lab/);
    expect(said.textContent).toBe(
      `Not used in ${hostile.replace("\u0000", "\uFFFD")}: it counts its weeks from a calendar of its own. Change that calendar under Course dates, on that course's Timeline tab.`,
    );
    expect(said.querySelector("b")).toBeNull();
    // Nothing was saved here, and nothing given: the form doesn't say otherwise.
    expect(screen.queryByText("Course dates saved")).toBeNull();
  });

  it("says when the other courses weren't changed, with what went wrong under details", async () => {
    const api = fallTerm();
    const { user, form } = await openOver(api, FITTED);
    await others();
    vi.spyOn(api, "applyCourseDatesTo").mockRejectedValue(new ApiError("internal", "disk is full"));
    const [last, exams] = [await daysIn(api, FITTED, 88), await daysIn(api, FITTED, 106)];
    await user.type(within(form).getByLabelText("End of exams (optional)"), exams);
    await user.type(within(form).getByLabelText("Last day of classes (optional)"), last);
    await user.click(saveButton());
    const failed = "Your dates are saved for this course. The other courses weren't changed.";
    expect(await screen.findByRole("alert")).toHaveTextContent(failed);
    expect((await termOf(api, FITTED)).exams_end).toBe(exams);
    expect(screen.queryByText("disk is full")).toBeNull();
    await user.click(screen.getByRole("button", { name: /^Technical details for DEM332H5/ }));
    expect(screen.getByText("disk is full")).toBeInTheDocument();
    // Clearing the dates here ends that message: it isn't true any more.
    await user.click(screen.getByRole("button", { name: "Clear my dates" }));
    await screen.findByText("Your dates were cleared");
    expect(screen.queryByText(failed)).toBeNull();
  });

  it.each([
    ["cleared", null],
    ["replaced", CALENDAR],
  ])("stops saying so once the dates here are %s elsewhere", async (_, elsewhere) => {
    const api = fallTerm();
    const { user, form, queryClient } = await openOver(api, FITTED);
    const group = await others();
    vi.spyOn(api, "applyCourseDatesTo").mockRejectedValueOnce(new Error("Synthetic failure"));
    const first = within(form).getByLabelText("First day of classes");
    await user.clear(first);
    await user.type(first, "2026-09-16");
    await user.click(saveButton());
    const failed = "Your dates are saved for this course. The other courses weren't changed.";
    expect(await within(form).findByText(failed)).toBeInTheDocument();
    // Read again with nothing changed (a sync, say): still said, and the ticks stay.
    await act(() => queryClient.invalidateQueries());
    expect(within(form).getByText(failed)).toBeInTheDocument();
    expect(within(group).getByRole("checkbox", { name: /DEM240H5/ })).toBeChecked();
    // On the command line, then the course is read again.
    await api.setCourseDates(FITTED, elsewhere);
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(first).not.toHaveValue("2026-09-16"));
    expect(within(form).queryByText(failed)).toBeNull();
  });

  it("stops saying so once the dates here are cleared, though the ones shown stay", async () => {
    const api = fallTerm();
    const { user, form, queryClient } = await openOver(api, FITTED);
    await others();
    vi.spyOn(api, "applyCourseDatesTo").mockRejectedValueOnce(new Error("Synthetic failure"));
    const first = within(form).getByLabelText("First day of classes");
    await user.clear(first);
    await user.type(first, "2026-09-16");
    await user.click(saveButton());
    const failed = "Your dates are saved for this course. The other courses weren't changed.";
    expect(await within(form).findByText(failed)).toBeInTheDocument();
    // The school's calendar has the same day, so it stays filled in without the student's.
    resolvedAs(api, FITTED, {
      anchor: "institution_calendar",
      teaching: [{ first_class: "2026-09-16", last_class: null, first_week_number: 1 }],
      breaks: [],
      exams_end: null,
    });
    await api.setCourseDates(FITTED, null);
    await act(() => queryClient.invalidateQueries());
    await waitFor(() =>
      expect(within(form).queryByRole("button", { name: "Clear my dates" })).toBeNull(),
    );
    expect(first).toHaveValue("2026-09-16");
    expect(within(form).queryByText(failed)).toBeNull();
  });

  it("takes one Save at a time, and keeps the list as it is meanwhile", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, CALENDAR);
    const { user } = await openOver(api, FITTED);
    const box = await otherCourse(/DEM240H5/);
    let finish: () => void = () => {};
    const apply = vi.spyOn(api, "applyCourseDatesTo").mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = () => resolve({ applied: [], skipped: [], replaced: [] });
        }),
    );
    saveButton().focus();
    await user.keyboard("{Enter}");
    const saving = await screen.findByRole("button", { name: "Saving…" });
    expect(saving).toHaveAttribute("aria-disabled", "true");
    expect(saving).toHaveFocus();
    expect(box).toBeDisabled();
    await user.keyboard("{Enter}");
    expect(apply).toHaveBeenCalledTimes(1);
    finish();
    await waitFor(() => expect(saveButton()).toHaveFocus());
    expect(box).toBeEnabled();
  });

  it("saves here only when the other courses can't be listed, and says so", async () => {
    const api = fallTerm();
    vi.spyOn(api, "sessionCourses").mockRejectedValue(new Error("Synthetic failure"));
    const apply = vi.spyOn(api, "applyCourseDatesTo");
    const { user, form } = await openOver(api, FITTED);
    expect(await screen.findByText(/couldn't be listed/)).toBeInTheDocument();
    const last = await daysIn(api, FITTED, 88);
    await user.type(within(form).getByLabelText("Last day of classes (optional)"), last);
    await user.click(saveButton());
    expect(await screen.findByText("Course dates saved")).toBeInTheDocument();
    expect(apply).not.toHaveBeenCalled();
  });

  it("isn't offered while a proposal is edited, and accepting it gives nothing away", async () => {
    const { user, api } = await openCourse(FITTED, {
      query: "tab=timeline",
      scenario: "proposals",
    });
    await user.click((await screen.findAllByRole("button", { name: "Edit…" }))[0] as HTMLElement);
    const edited = screen.getByRole("form", { name: "Edit the proposed dates" });
    // The course's own form below has the list; the proposal's hasn't.
    const group = await others();
    expect(edited).not.toContainElement(group);
    expect(within(group).getByRole("checkbox", { name: /DEM240H5/ })).toBeChecked();
    const accept = vi.spyOn(api, "saveProposalDates");
    const apply = vi.spyOn(api, "applyCourseDatesTo");
    await user.click(within(edited).getByRole("button", { name: "Accept these dates" }));
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    expect(accept).toHaveBeenCalledTimes(1);
    expect(apply).not.toHaveBeenCalled();
  });
});

describe("course dates form v2 — Week 0", () => {
  const weekZero = () =>
    screen.queryByRole("checkbox", { name: "The first week of classes is Week 0" });

  it("is under More options, and saved with the dates", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, { ...CALENDAR, first_week_number: null });
    const { user } = await openOver(api, FITTED);
    expect(weekZero()).toBeNull();
    const more = screen.getByRole("button", { name: "More options" });
    expect(more).toHaveAttribute("aria-expanded", "false");
    await user.click(more);
    expect(weekZero()).not.toBeChecked();
    expect(weekZero()).toHaveAccessibleDescription(
      "For a schedule that starts with a Week 0: week 1 is then the week after.",
    );
    await user.click(weekZero() as HTMLElement);
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    expect(setDates).toHaveBeenCalledWith(FITTED, { ...CALENDAR, first_week_number: 0 });
    expect((await termOf(api, FITTED)).week_one_monday).toBe("2026-09-14");
  });

  it("shows at once for a calendar that has one, and stays when its dates are saved", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, CALENDAR);
    const { user, form } = await openOver(api, FITTED);
    expect(weekZero()).toBeChecked();
    expect(screen.queryByRole("button", { name: "More options" })).toBeNull();
    const setDates = vi.spyOn(api, "setCourseDates");
    const exams = within(form).getByLabelText("End of exams (optional)");
    await user.clear(exams);
    await user.type(exams, "2026-12-21");
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    expect(setDates).toHaveBeenLastCalledWith(FITTED, { ...CALENDAR, exams_end: "2026-12-21" });
    // Unticked, the first week is week 1.
    await user.click(weekZero() as HTMLElement);
    await user.click(saveButton());
    await waitFor(() =>
      expect(setDates).toHaveBeenLastCalledWith(
        FITTED,
        expect.objectContaining({ first_week_number: 1 }),
      ),
    );
  });

  // A proposal that adds one or takes it away waits for an answer: the dates say nothing of it.
  it("says something about the final exam only when its field was changed", async () => {
    const api = fallTerm();
    const exam = { final_exam_on: "2026-12-15", no_final_exam: false };
    await api.setCourseDates(FITTED, { ...CALENDAR, ...exam });
    const { user, form } = await openOver(api, FITTED);
    const setDates = vi.spyOn(api, "setCourseDates");
    const field = within(form).getByLabelText("Final exam (optional)");
    expect(field).toHaveValue("2026-12-15");
    await user.clear(within(form).getByLabelText("End of exams (optional)"));
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    const dates = { ...CALENDAR, exams_end: null };
    expect(dates).toMatchObject({ final_exam_on: null, no_final_exam: false });
    expect(setDates).toHaveBeenLastCalledWith(FITTED, dates);
    const inForce = async () =>
      (await api.courseCalendar(FITTED)).accepted?.calendar.final_exam_on ?? null;
    expect(await inForce()).toBe("2026-12-15");
    expect(field).toHaveValue("2026-12-15");

    await user.clear(field);
    await user.type(field, "2026-12-17");
    await user.click(saveButton());
    const moved = { ...dates, final_exam_on: "2026-12-17" };
    await waitFor(() => expect(setDates).toHaveBeenLastCalledWith(FITTED, moved));
    expect(await inForce()).toBe("2026-12-17");

    await user.clear(field);
    await user.click(saveButton());
    const none = { ...dates, no_final_exam: true };
    await waitFor(() => expect(setDates).toHaveBeenLastCalledWith(FITTED, none));
    expect(await inForce()).toBeNull();
    expect(field).toHaveValue("");
  });

  it("passes on another first week number it was given", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, { ...CALENDAR, first_week_number: 3 });
    const { user, form } = await openOver(api, FITTED);
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.clear(within(form).getByLabelText("End of exams (optional)"));
    await user.click(saveButton());
    await screen.findByText("Course dates saved");
    expect(setDates).toHaveBeenCalledWith(FITTED, {
      ...CALENDAR,
      first_week_number: 3,
      exams_end: null,
    });
  });

  it("moves that number with the first day, down to week 1", async () => {
    const api = fallTerm();
    // Joined late: the posts call the first week week 3.
    const late = { ...CALENDAR, first_class: "2026-09-21", first_week_number: 3 };
    await api.setCourseDates(FITTED, late);
    const { user, form } = await openOver(api, FITTED);
    const setDates = vi.spyOn(api, "setCourseDates").mockRejectedValue(new ApiError("busy", ""));
    const first = within(form).getByLabelText("First day of classes");
    const numbers: Record<string, number> = {
      "2026-09-08": 1, // the week of the 7th is two weeks earlier
      "2026-08-31": 1, // never below it
      "2026-09-18": 2,
      "2026-09-19": 3, // a Saturday counts for the next Monday
      "2026-09-25": 3,
      "2026-09-28": 4,
      "2026-09-21": 3, // back as it came
    };
    for (const [day, number] of Object.entries(numbers)) {
      await user.clear(first);
      await user.type(first, day);
      await user.type(within(form).getByLabelText("End of exams (optional)"), "2026-12-21");
      await user.click(saveButton());
      expect(setDates, day).toHaveBeenLastCalledWith(
        FITTED,
        expect.objectContaining({ first_class: day, first_week_number: number }),
      );
      await waitFor(() => expect(saveButton()).toHaveAttribute("aria-disabled", "false"));
    }
  });

  it("moves it for a proposal's dates too", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar;
    const [proposal] = (await real(FITTED)).proposals;
    const [part] = proposal?.calendar.segments ?? [];
    if (!proposal || !part) throw new Error("no proposal");
    const calendar = {
      ...proposal.calendar,
      segments: [{ ...part, first_class: "2026-09-15", first_week_number: 2 }],
    };
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      return id === FITTED ? { ...view, proposals: [{ ...proposal, calendar }] } : view;
    });
    const { user } = await openCourse(FITTED, { query: "tab=timeline", api });
    await user.click(await screen.findByRole("button", { name: "Edit…" }));
    const edited = within(screen.getByRole("form", { name: "Edit the proposed dates" }));
    const first = edited.getByLabelText("First day of classes");
    await user.clear(first);
    await user.type(first, "2026-09-08");
    const save = vi.spyOn(api, "saveProposalDates");
    await user.click(edited.getByRole("button", { name: "Accept these dates" }));
    expect(save.mock.calls[0]?.[1]).toMatchObject({
      first_class: "2026-09-08",
      first_week_number: 1,
    });
  });

  it("goes back to that number when Week 0 is ticked and unticked", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, { ...CALENDAR, first_week_number: 3 });
    const { user } = await openOver(api, FITTED);
    await user.click(screen.getByRole("button", { name: "More options" }));
    await user.click(weekZero() as HTMLElement);
    expect(saveButton()).toHaveAttribute("aria-disabled", "false");
    await user.click(weekZero() as HTMLElement);
    // As it was: nothing to save.
    expect(saveButton()).toHaveAttribute("aria-disabled", "true");
  });
});

describe("course dates form v2 — the second part's week numbers", () => {
  /** A full-year course: after the first part's 13 weeks, the second one starts at `number`. */
  const year = (number: number | null, restart = false): CourseDatesInput => ({
    ...CALENDAR,
    first_week_number: 1,
    exams_end: null,
    second_segment: {
      first_class: "2027-01-11",
      last_class: "2027-04-09",
      restart_numbering: restart,
      first_week_number: number,
    },
  });
  const sent = (setDates: { mock: { lastCall?: unknown[] } }) =>
    (setDates.mock.lastCall as [string, CourseDatesInput])[1].second_segment;
  const typeIn = async (user: Awaited<ReturnType<typeof openOver>>["user"], label: string) => {
    const [field] = screen.getAllByLabelText(label);
    if (!field) throw new Error(label);
    await user.clear(field);
    return field;
  };

  it("stay as they came when something else changes", async () => {
    const api = fallTerm();
    // Continuing would give 13 (12 numbered weeks before it).
    await api.setCourseDates(FITTED, year(12));
    const { user } = await openOver(api, FITTED);
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.type(await typeIn(user, "End of exams (optional)"), "2027-04-23");
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    expect(sent(setDates)).toMatchObject({ restart_numbering: false, first_week_number: 12 });
    expect((await termOf(api, FITTED)).teaching[1]?.first_week_number).toBe(12);
  });

  it("follow the choice once it is changed, and come back with it", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, year(12));
    const { user } = await openOver(api, FITTED);
    for (const box of within(await others()).getAllByRole("checkbox", { checked: true })) {
      await user.click(box);
    }
    const setDates = vi.spyOn(api, "setCourseDates");
    const restart = screen.getByRole("radio", { name: "Start again at week 1" });
    const goOn = screen.getByRole("radio", { name: "Continue from the first part" });
    expect(goOn).toBeChecked();
    await user.click(restart);
    expect(saveButton()).toHaveAttribute("aria-disabled", "false");
    await user.click(goOn);
    expect(saveButton()).toHaveAttribute("aria-disabled", "true");
    await user.click(restart);
    await user.click(saveButton());
    await screen.findByText("Course dates saved");
    expect(sent(setDates)).toMatchObject({ restart_numbering: true, first_week_number: null });
    expect((await termOf(api, FITTED)).teaching[1]?.first_week_number).toBe(1);
  });

  it("continue from the first part's weeks when those change", async () => {
    const changes: [
      string,
      (user: Awaited<ReturnType<typeof openOver>>["user"]) => Promise<void>,
    ][] = [
      [
        "its last day",
        async (user) => user.type(await typeIn(user, "Last day of classes"), "2026-11-27"),
      ],
      [
        "a break in it",
        async (user) => user.click(screen.getByRole("button", { name: "Remove break 1" })),
      ],
    ];
    for (const [what, change] of changes) {
      const api = fallTerm();
      await api.setCourseDates(FITTED, year(12));
      const { user, unmount } = await openOver(api, FITTED);
      const setDates = vi.spyOn(api, "setCourseDates");
      await change(user);
      await user.click(saveButton());
      await waitFor(() => expect(setDates, what).toHaveBeenCalled());
      expect(sent(setDates), what).toMatchObject({ first_week_number: null });
      unmount();
    }
  });

  it("say that they start again at Week 0 where they do", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, year(0, true));
    const { user } = await openOver(api, FITTED);
    expect(screen.getByRole("radio", { name: "Start again at Week 0" })).toBeChecked();
    const setDates = vi.spyOn(api, "setCourseDates");
    // The first part's days are nothing to a numbering of its own.
    await user.type(await typeIn(user, "Last day of classes"), "2026-11-27");
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    expect(sent(setDates)).toMatchObject({ restart_numbering: true, first_week_number: 0 });
  });
});

describe("course dates form v2 — what goes wrong", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  const TOO_LONG = "a break is longer than 5 weeks";

  it.each([
    [
      "en",
      ["Course dates", "Save dates", "Technical details for"],
      /^These dates can't be saved as they are\./,
    ],
    ["zh-CN", ["课程日期", "保存日期", "技术详情："], /^这些日期无法保存。/],
  ] as const)(
    "says what the facade refused in words of its own, the facade's under details (%s)",
    async (language, [title, save, details], sentence) => {
      const api = fallTerm();
      await api.setCourseDates(FITTED, {
        ...CALENDAR,
        breaks: [{ kind: "holiday", start: "2026-10-12", end: "2026-10-12", numbered: false }],
      });
      const { user } = await openCourse(FITTED, { query: "tab=timeline", api });
      await act(() => i18n.changeLanguage(language));
      const form = screen.getByRole("form", { name: title });
      const last = form.querySelectorAll<HTMLInputElement>('fieldset input[type="date"]')[1];
      if (!last) throw new Error("the break has a last day");
      await user.clear(last);
      await user.type(last, "2026-11-30");
      await user.click(within(form).getByRole("button", { name: save }));
      const alert = await within(form).findByRole("alert");
      expect(alert).toHaveTextContent(sentence);
      // Its own words only: the facade's English is nowhere until the details are opened.
      expect(form).not.toHaveTextContent(TOO_LONG);
      expect(last).toHaveAttribute("aria-invalid", "true");
      expect(last).toHaveAccessibleDescription(sentence);
      const button = within(form).getByRole("button", { name: new RegExp(`^${details}`) });
      expect(alert).not.toContainElement(button);
      await user.click(button);
      const raw = within(form).getByText(TOO_LONG);
      expect(raw.closest("[lang]")).toHaveAttribute("lang", "en");
    },
  );

  it("says another failure by its kind, and keeps the dates typed", async () => {
    const api = fallTerm();
    const { user, form } = await openOver(api, FITTED);
    vi.spyOn(api, "setCourseDates").mockRejectedValue(new ApiError("busy", "database is locked"));
    const last = within(form).getByLabelText("Last day of classes (optional)");
    const typed = await daysIn(api, FITTED, 88);
    await user.type(last, typed);
    await user.click(saveButton());
    expect(await within(form).findByRole("alert")).toHaveTextContent(
      "A sync is already running. Try again when it finishes.",
    );
    expect(last).toHaveValue(typed);
    expect(last).not.toHaveAttribute("aria-invalid");
    expect(form).not.toHaveTextContent("database is locked");
    await user.click(within(form).getByRole("button", { name: /^Technical details/ }));
    expect(form).toHaveTextContent("database is locked");
  });

  it("asks for a first day of classes before sending anything, in that field", async () => {
    const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
    const setDates = vi.spyOn(api, "setCourseDates");
    const f = within(form);
    await user.type(f.getByLabelText("Last day of classes (optional)"), "2026-12-04");
    await user.click(f.getByRole("button", { name: "Save dates" }));
    expect(f.getByRole("alert")).toHaveTextContent("Set the first day of classes.");
    const first = f.getByLabelText("First day of classes");
    expect(first).toHaveFocus();
    expect(first).toHaveAttribute("aria-invalid", "true");
    expect(first).toHaveAccessibleDescription("Set the first day of classes.");
    expect(f.getByLabelText("Last day of classes (optional)")).not.toHaveAttribute("aria-invalid");
    expect(setDates).not.toHaveBeenCalled();
    // Nothing the facade said: no details.
    expect(f.queryByRole("button", { name: /^Technical details/ })).toBeNull();
    await user.type(first, "2026-09-08");
    expect(f.queryByRole("alert")).toBeNull();
  });

  it.each([
    [
      "the second part's first day",
      { first: "2026-09-08", last: "2026-12-04", secondLast: "2027-04-09" },
      "Set the first day of the second part, or untick the second part.",
      ["Second part", "First day of classes"],
    ],
    [
      "the first part's last day, with a second part",
      { first: "2026-09-08", secondFirst: "2027-01-11", secondLast: "2027-04-09" },
      "Set the last day of classes of the first part: the second part comes after it.",
      [null, "Last day of classes"],
    ],
    [
      "the last day, with an end of exams",
      { first: "2026-09-08", exams: "2026-12-22" },
      "Set the last day of classes too: the end of exams comes after it.",
      [null, "Last day of classes (optional)"],
    ],
    [
      "the second part's last day, with an end of exams",
      { first: "2026-09-08", last: "2026-12-04", secondFirst: "2027-01-11", exams: "2027-04-23" },
      "Set the last day of classes too: the end of exams comes after it.",
      ["Second part", "Last day of classes (optional)"],
    ],
  ] as const)("asks for %s before sending anything, in that field", async (_, dates, text, at) => {
    const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
    const calls = [vi.spyOn(api, "setCourseDates"), vi.spyOn(api, "applyCourseDatesTo")];
    const f = within(form);
    const values: Record<string, string | undefined> = dates;
    const fill = async (label: RegExp, value: string | undefined, scope = f, index = 0) => {
      if (value) await user.type(scope.getAllByLabelText(label)[index] as HTMLElement, value);
    };
    await fill(/^First day of classes/, values.first);
    await fill(/^Last day of classes/, values.last);
    await fill(/^End of exams/, values.exams);
    if (values.secondFirst || values.secondLast) {
      await user.click(f.getByRole("checkbox", { name: /has a second part/ }));
      const second = within(f.getByRole("group", { name: "Second part" }));
      await fill(/^First day of classes/, values.secondFirst, second);
      await fill(/^Last day of classes/, values.secondLast, second);
    }
    await user.click(saveButton());
    expect(f.getByRole("alert")).toHaveTextContent(text);
    const [group, label] = at;
    const scope = group ? within(f.getByRole("group", { name: group })) : f;
    const field = scope.getAllByLabelText(label)[0] as HTMLElement;
    expect(field).toHaveFocus();
    expect(field).toHaveAccessibleDescription(text);
    // That field's alone.
    expect(form.querySelectorAll('input[aria-invalid="true"]')).toHaveLength(1);
    expect(field).toHaveAttribute("aria-invalid", "true");
    for (const call of calls) expect(call).not.toHaveBeenCalled();
    // Filled in, the message is gone.
    await user.type(field, "2027-01-12");
    expect(f.queryByRole("alert")).toBeNull();
  });

  const HALF_BREAK =
    "Set the first and last day of this break (the same day for a one-day break), or remove it.";
  const addBreak = async (
    user: Awaited<ReturnType<typeof openForm>>["user"],
    index: number,
    { start, end }: { start?: string; end?: string },
  ) => {
    await user.click(screen.getByRole("button", { name: "Add a break" }));
    const row = within(screen.getByRole("group", { name: `Break ${index}` }));
    const days = { start: row.getByLabelText("First day"), end: row.getByLabelText("Last day") };
    if (start) await user.type(days.start, start);
    if (end) await user.type(days.end, end);
    return days;
  };

  it.each([
    ["last", { start: "2026-11-11" }, "end"],
    ["first", { end: "2026-11-11" }, "start"],
    ["first", {}, "start"],
  ] as const)(
    "asks for a break's %s day in that field (with %o), and takes a one-day break",
    async (_, given, empty) => {
      const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
      const setDates = vi.spyOn(api, "setCourseDates");
      const f = within(form);
      await user.type(f.getByLabelText("First day of classes"), "2026-09-08");
      await addBreak(user, 1, { start: "2026-10-12", end: "2026-10-16" });
      const days = await addBreak(user, 2, given);
      await user.click(saveButton());
      expect(f.getByRole("alert")).toHaveTextContent(HALF_BREAK);
      expect(days[empty]).toHaveFocus();
      expect(days[empty]).toHaveAccessibleDescription(HALF_BREAK);
      expect(days[empty]).toHaveAttribute("aria-invalid", "true");
      expect(form.querySelectorAll('input[aria-invalid="true"]')).toHaveLength(1);
      expect(setDates).not.toHaveBeenCalled();

      for (const day of [days.start, days.end]) {
        await user.clear(day);
        await user.type(day, "2026-11-11");
      }
      expect(f.queryByRole("alert")).toBeNull();
      await user.click(saveButton());
      await screen.findByText(/^Saved, and used in/);
      expect(setDates.mock.lastCall?.[1]?.breaks).toMatchObject([
        { start: "2026-10-12", end: "2026-10-16" },
        { start: "2026-11-11", end: "2026-11-11" },
      ]);
    },
  );

  it("says that no break can end before it starts", async () => {
    const { user, api, form } = await openForm(UNLABELLED, "uoft-fall");
    const setDates = vi.spyOn(api, "setCourseDates");
    const f = within(form);
    await user.type(f.getByLabelText("First day of classes"), "2026-09-08");
    const days = await addBreak(user, 1, { start: "2026-10-16", end: "2026-10-12" });
    await user.click(saveButton());
    expect(f.getByRole("alert")).toHaveTextContent(
      "These dates are out of order. Each date must come after the one before it, and no break can end before it starts.",
    );
    expect(days.end).toHaveAttribute("aria-invalid", "true");
    expect(setDates).not.toHaveBeenCalled();
  });

  it("starts the end of exams after the last day shown, not a second part's unticked", async () => {
    const { user, form } = await openForm(FULL_YEAR, "phases");
    const f = within(form);
    const exams = f.getByLabelText("End of exams (optional)");
    const second = within(f.getByRole("group", { name: "Second part" }));
    const secondLast = second.getByLabelText<HTMLInputElement>("Last day of classes (optional)");
    expect(secondLast.value).not.toBe("");
    expect(exams).toHaveAttribute("min", secondLast.value);
    await user.click(f.getByRole("checkbox", { name: /has a second part/ }));
    const last = f.getByLabelText<HTMLInputElement>("Last day of classes (optional)");
    expect(last.value).not.toBe("");
    expect(exams).toHaveAttribute("min", last.value);
  });

  it("drops its message when the dates in force change elsewhere", async () => {
    const api = fallTerm();
    const { user, form, queryClient } = await openOver(api, FITTED);
    const first = within(form).getByLabelText("First day of classes");
    await user.clear(first);
    await user.click(saveButton());
    expect(within(form).getByRole("alert")).toBeInTheDocument();
    await api.setCourseDates(FITTED, CALENDAR);
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(first).toHaveValue("2026-09-08"));
    expect(within(form).queryByRole("alert")).toBeNull();
  });

  it("keeps the focus in a break's field when Enter saves", async () => {
    const api = fallTerm();
    const { user, form } = await openOver(api, FITTED);
    await user.click(within(form).getByRole("button", { name: "Add a break" }));
    const row = within(within(form).getByRole("group", { name: "Break 1" }));
    const last = row.getByLabelText("Last day");
    const monday = (await termOf(api, FITTED)).week_one_monday as string;
    await user.type(row.getByLabelText("First day"), monday);
    await user.type(last, monday);
    await user.keyboard("{Enter}");
    await screen.findByText(/^Saved, and used in/);
    await waitFor(() => expect(saveButton()).toHaveAttribute("aria-disabled", "true"));
    expect(last).toHaveFocus();
  });
});
