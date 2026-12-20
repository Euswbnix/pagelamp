import { describe, expect, it } from "vitest";
import type { CalendarProposal, CourseCalendar, DateKind } from "@/api/types";
import { questionsOf } from "./questions";

type Days = [date: string, end?: string];

/** A course with every date that can be asked about. */
const CALENDAR = {
  schema_version: 1,
  segments: [
    { first_class: "2026-09-08", last_class: "2026-12-08", first_week_number: 1 },
    { first_class: "2027-01-11", last_class: "2027-04-09", first_week_number: 13 },
  ],
  breaks: [
    {
      span: { start: "2026-10-24", end: "2026-11-01" },
      kind: "reading_week",
      numbered: false,
      label: "",
    },
  ],
  exam_period: { start: "2027-04-12", end: "2027-04-30" },
} as unknown as CourseCalendar;

/** Whether the student must choose between `own` and `other`, with `CALENDAR` in force. */
function mustChoose(kind: DateKind, segment: number, own: Days, other: Days, inForce = CALENDAR) {
  const option = ([date, end]: Days) => ({ date, end: end ?? null, label: "", evidence: [] });
  const proposal = {
    dates: [{ kind, segment, ...option(own), alternatives: [option(other)] }],
    conflicts: [],
  } as unknown as CalendarProposal;
  const questions = questionsOf(proposal, inForce);
  expect(questions).toHaveLength(1);
  // The proposal's own date is the first one still.
  expect(questions[0]?.options[0]?.date).toBe(own[0]);
  return questions[0]?.required;
}

describe("a choice between the day in force and another one", () => {
  const cases: [DateKind, segment: number, inForce: Days, other: Days, third: Days][] = [
    ["first_class", 0, ["2026-09-08"], ["2026-09-10"], ["2026-09-15"]],
    ["last_class", 0, ["2026-12-08"], ["2026-12-04"], ["2026-12-01"]],
    ["first_class", 1, ["2027-01-11"], ["2027-01-12"], ["2027-01-18"]],
    ["last_class", 1, ["2027-04-09"], ["2027-04-06"], ["2027-04-02"]],
    [
      "exam_period",
      0,
      ["2027-04-12", "2027-04-30"],
      ["2027-04-12", "2027-04-28"],
      ["2027-04-12", "2027-04-27"],
    ],
    // The same week with its weekends and without them.
    [
      "break_span",
      0,
      ["2026-10-26", "2026-10-30"],
      ["2026-11-09", "2026-11-13"],
      ["2026-10-26", "2026-10-28"],
    ],
    [
      "break_span",
      0,
      ["2026-10-24", "2026-11-01"],
      ["2026-11-09", "2026-11-13"],
      ["2026-10-27", "2026-10-30"],
    ],
  ];
  it.each(cases)("has no default for %s of part %i", (kind, segment, inForce, other, third) => {
    expect(mustChoose(kind, segment, other, inForce)).toBe(true);
    expect(mustChoose(kind, segment, inForce, other)).toBe(false);
    expect(mustChoose(kind, segment, other, third)).toBe(false);
  });

  it("has no default for the day of the final exam, whichever is in force", () => {
    const [own, other]: Days[] = [["2026-12-14"], ["2026-12-16"]];
    for (const day of ["2026-12-14", "2026-12-16", "2026-12-18", null]) {
      const inForce = { ...CALENDAR, final_exam_on: day } as CourseCalendar;
      expect(mustChoose("final_exam", 0, own as Days, other as Days, inForce)).toBe(true);
    }
  });

  it("has no default for the last class of a year that is one part still", () => {
    const year = [{ ...CALENDAR.segments[0], last_class: "2027-04-09" }];
    const inForce = { ...CALENDAR, segments: year } as CourseCalendar;
    expect(mustChoose("last_class", 1, ["2027-04-06"], ["2027-04-09"], inForce)).toBe(true);
    expect(mustChoose("last_class", 1, ["2027-04-09"], ["2027-04-06"], inForce)).toBe(false);
  });

  it("has one while no dates are in force, or ones without that date", () => {
    const own: Days = ["2027-01-12"];
    const { segments } = CALENDAR;
    const half = { ...CALENDAR, segments: segments.slice(0, 1), breaks: [], exam_period: null };
    expect(mustChoose("first_class", 1, own, ["2027-01-11"], half)).toBe(false);
    const week: Days = ["2026-11-09", "2026-11-13"];
    expect(mustChoose("break_span", 0, week, ["2026-10-26", "2026-10-30"], half)).toBe(false);
    const none = null as unknown as CourseCalendar;
    expect(mustChoose("first_class", 1, own, ["2027-01-11"], none)).toBe(false);
  });
});
