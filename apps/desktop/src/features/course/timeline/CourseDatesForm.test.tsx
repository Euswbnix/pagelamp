import { act, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { addDays } from "@/api/mock/calendar";
import type { CourseDatesInput } from "@/api/types";
import i18n from "@/i18n";
import { openCourse } from "../testing";

// The dates form v2 (behind DATES_V2_UI, which is on in tests). Courses of the uoft-fall and
// phases mock scenarios.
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
    await api.restoreCourseDates([
      { course_id: FITTED, start: null, end: "2026-12-04", legacy: true, copied_from: null },
    ]);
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
    expect((await termOf(api, UNLABELLED)).student_end).toBe("2026-12-04");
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
    const accept = vi.spyOn(api, "acceptCalendarProposal");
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

  it("passes on another first week number it was given", async () => {
    const api = fallTerm();
    await api.setCourseDates(FITTED, { ...CALENDAR, first_week_number: 3 });
    const { user, form } = await openOver(api, FITTED);
    const setDates = vi.spyOn(api, "setCourseDates");
    await user.clear(within(form).getByLabelText("End of exams (optional)"));
    await user.click(saveButton());
    await screen.findByText(/^Saved, and used in/);
    expect(setDates).toHaveBeenCalledWith(FITTED, {
      ...CALENDAR,
      first_week_number: 3,
      exams_end: null,
    });
  });
});

describe("course dates form v2 — what goes wrong", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  const TOO_LONG = "a break is longer than 3 weeks (5 weeks for a winter break)";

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
