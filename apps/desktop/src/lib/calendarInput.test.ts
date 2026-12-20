import { describe, expect, it } from "vitest";
import type { AlternativeDate, CourseCalendar, CourseDatesInput, DateKind } from "@/api/types";
import { applyChoice, breaksClash, calendarToInput } from "./calendarInput";

const reading = { kind: "reading_week", numbered: true, label: "Reading Week" } as const;
const input: CourseDatesInput = {
  first_class: "2026-09-08",
  last_class: "2026-12-01",
  exams_end: null,
  breaks: [
    { kind: "holiday", start: "2026-10-12", end: "2026-10-12", numbered: true, label: null },
    { ...reading, start: "2026-10-26", end: "2026-10-30" },
  ],
  second_segment: null,
};
const option = (date: string, end: string | null = null): AlternativeDate => ({
  date,
  end,
  label: "",
  evidence: [],
});

describe("the student's choice between dates", () => {
  const ask = { kind: "break_span" as const, segment: 0 };

  it("saves the day chosen for the final exam, and keeps the calendar's own else", () => {
    const options = [option("2026-12-14"), option("2026-12-16")];
    const exam = { kind: "final_exam" as const, segment: 0, options };
    expect(applyChoice(input, exam, options[1] ?? null)).toEqual({
      ...input,
      final_exam_on: "2026-12-16",
      no_final_exam: false,
    });
    const segments = [
      { first_class: "2026-09-08", last_class: "2026-12-01", first_week_number: 1 },
    ];
    const calendar = { segments, breaks: [], weeks: [], exam_period: null };
    for (const final_exam_on of ["2026-12-14", null])
      expect(calendarToInput({ ...calendar, final_exam_on })).toMatchObject({
        final_exam_on,
        no_final_exam: final_exam_on === null,
      });
  });

  it("replaces the break that the question is about", () => {
    const options = [option("2026-10-26", "2026-10-30"), option("2026-11-02", "2026-11-06")];
    expect(applyChoice(input, { ...ask, options }, options[1] ?? null).breaks).toEqual([
      input.breaks[0],
      { ...reading, start: "2026-11-02", end: "2026-11-06" },
    ]);
    expect(applyChoice(input, { ...ask, options }, options[0] ?? null)).toEqual(input);
    // One day of it only.
    const day = option("2026-10-28");
    const both = { ...ask, options: [...options, day] };
    expect(applyChoice(input, both, day).breaks[1]).toEqual({
      ...reading,
      start: "2026-10-28",
      end: "2026-10-28",
    });
  });

  it("takes a break out, or adds one the calendar doesn't have", () => {
    const own = [option("2026-10-26", "2026-10-30")];
    expect(applyChoice(input, { ...ask, options: own }, null).breaks).toEqual([input.breaks[0]]);
    const other = [{ ...option("2026-09-21", "2026-09-25"), label: "Fall break" }];
    expect(applyChoice(input, { ...ask, options: other }, null)).toEqual(input);
    const added = {
      kind: "reading_week",
      start: "2026-09-21",
      end: "2026-09-25",
      numbered: false,
      label: "Fall break",
    };
    expect(applyChoice(input, { ...ask, options: other }, other[0] ?? null).breaks[0]).toEqual(
      added,
    );
    // The schedule gives its week a number: adding it moves no other week.
    const counted = other.map((o) => ({ ...o, numbered: true }));
    const { breaks } = applyChoice(input, { ...ask, options: counted }, counted[0] ?? null);
    expect(breaks[0]).toEqual({ ...added, numbered: true });
  });
});

/** A full-year calendar whose second part starts at week `number` (the first has 13 weeks). */
function year(number: number): CourseCalendar {
  return {
    segments: [
      { first_class: "2026-09-08", first_week_number: 1, last_class: "2026-12-01" },
      { first_class: "2027-01-11", first_week_number: number, last_class: "2027-04-09" },
    ],
    breaks: [],
    weeks: [],
    exam_period: { start: "2027-04-12", end: "2027-04-23" },
  };
}
const CONTINUES = calendarToInput(year(14));
const on = (date: string): AlternativeDate => ({ date, label: "", evidence: [] });
const about = (kind: DateKind, segment: number) => ({ kind, segment, options: [] });

describe("a student's choice on a full-year proposal", () => {
  it.each([
    ["last_class", "2026-12-08"],
    ["first_class", "2026-09-14"],
  ] as const)("has the second part counted again after another %s of the first", (kind, date) => {
    expect(CONTINUES.second_segment?.first_week_number).toBe(14);
    const input = applyChoice(CONTINUES, about(kind, 0), on(date));
    expect(input).toEqual({
      ...CONTINUES,
      [kind]: date,
      second_segment: { ...CONTINUES.second_segment, first_week_number: null },
    });
  });

  it.each([0, 1])("keeps the number of a second part that starts again at %i", (number) => {
    const input = calendarToInput(year(number));
    for (const choice of [
      applyChoice(input, about("last_class", 0), on("2026-12-08")),
      applyChoice(input, about("first_class", 0), on("2026-09-14")),
    ]) {
      expect(choice.second_segment).toEqual(input.second_segment);
      expect(choice.second_segment).toMatchObject({
        restart_numbering: true,
        first_week_number: number,
      });
    }
  });

  it("has the second part counted again after another break of the first", () => {
    const own = on("2026-10-26");
    const week = { ...own, end: "2026-10-30" };
    const winter = { ...on("2027-02-15"), end: "2027-02-19" };
    const breaks = [week, winter].map((b) => ({
      kind: "reading_week" as const,
      start: b.date,
      end: b.end,
      numbered: false,
      label: null,
    }));
    const input = { ...CONTINUES, breaks };
    const second = CONTINUES.second_segment;
    const again = { ...second, first_week_number: null };
    const fall = { kind: "break_span" as const, segment: 0, options: [own, week] };
    expect(applyChoice(input, fall, own).second_segment).toEqual(again);
    expect(applyChoice(input, fall, null).second_segment).toEqual(again);
    expect(applyChoice(input, fall, week)).toEqual(input);
    // A break of the second part itself doesn't move its first week.
    const spring = { kind: "break_span" as const, segment: 1, options: [winter] };
    expect(applyChoice(input, spring, null).second_segment).toEqual(second);
    // Nor does any move one that starts again at 1.
    const restarts = { ...calendarToInput(year(1)), breaks };
    expect(applyChoice(restarts, fall, null).second_segment).toEqual(restarts.second_segment);
  });

  it("takes the week number the schedule gives the chosen first class", () => {
    const input = { ...CONTINUES, first_week_number: 2 };
    const counted = { ...on("2026-09-01"), first_week_number: 1 };
    expect(applyChoice(input, about("first_class", 0), counted)).toMatchObject({
      first_class: "2026-09-01",
      first_week_number: 1,
    });
    // Nothing was counted for it: the number stays.
    expect(applyChoice(input, about("first_class", 0), on("2026-09-01"))).toMatchObject({
      first_week_number: 2,
    });
    const second = { ...on("2027-01-12"), first_week_number: 15 };
    expect(applyChoice(CONTINUES, about("first_class", 1), second).second_segment).toMatchObject({
      first_class: "2027-01-12",
      first_week_number: 15,
    });
  });

  it("keeps the number when the choice is the date proposed", () => {
    expect(applyChoice(CONTINUES, about("last_class", 0), on("2026-12-01"))).toEqual(CONTINUES);
    expect(applyChoice(CONTINUES, about("first_class", 0), on("2026-09-08"))).toEqual(CONTINUES);
  });

  it("keeps the number after a choice for the second part or the exams", () => {
    const second = CONTINUES.second_segment;
    expect(applyChoice(CONTINUES, about("first_class", 1), on("2027-01-04"))).toEqual({
      ...CONTINUES,
      second_segment: { ...second, first_class: "2027-01-04" },
    });
    expect(applyChoice(CONTINUES, about("last_class", 1), on("2027-04-06"))).toEqual({
      ...CONTINUES,
      second_segment: { ...second, last_class: "2027-04-06" },
    });
    expect(
      applyChoice(CONTINUES, about("exam_period", 1), { ...on("2027-04-12"), end: "2027-04-30" }),
    ).toEqual({ ...CONTINUES, exams_end: "2027-04-30" });
  });

  it("changes only the date of a calendar with one part", () => {
    const [first] = year(14).segments;
    const input = calendarToInput({ ...year(14), segments: first ? [first] : [] });
    expect(applyChoice(input, about("last_class", 0), on("2026-12-08"))).toEqual({
      ...input,
      last_class: "2026-12-08",
    });
  });
});

/** The same cases as core's `breaks_that_take_out_the_same_week_are_refused`. */
describe("two breaks", () => {
  const readingWeek = { start: "2026-10-26", end: "2026-10-30" };

  it.each([
    ["2026-10-26", "2026-10-30"],
    ["2026-10-28", "2026-11-04"],
    ["2026-10-19", "2026-11-06"],
    ["2026-10-12", "2026-10-28"],
  ])("can't both take out one week (%s to %s)", (start, end) => {
    expect(breaksClash(readingWeek, { start, end })).toBe(true);
    expect(breaksClash({ start, end }, readingWeek)).toBe(true);
  });

  it.each([
    ["2026-10-31", "2026-11-03"],
    ["2026-10-12", "2026-10-12"],
    ["2026-10-26", "2026-10-26"],
    ["2026-10-28", "2026-10-29"],
    ["2026-10-30", "2026-11-02"],
  ])("can have a holiday beside or in them (%s to %s)", (start, end) => {
    expect(breaksClash(readingWeek, { start, end })).toBe(false);
  });

  it("can't be the same holiday twice", () => {
    const holiday = { start: "2026-10-12", end: "2026-10-12" };
    expect(breaksClash(holiday, { ...holiday })).toBe(true);
  });
});
