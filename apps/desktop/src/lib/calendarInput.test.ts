import { describe, expect, it } from "vitest";
import type { CourseCalendar } from "@/api/types";
import { applyChoice, calendarToInput } from "./calendarInput";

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
const on = (date: string) => ({ date, label: "", evidence: [] });

describe("a student's choice on a full-year proposal", () => {
  it.each([
    ["last_class", "2026-12-08"],
    ["first_class", "2026-09-14"],
  ] as const)("has the second part counted again after another %s of the first", (kind, date) => {
    expect(CONTINUES.second_segment?.first_week_number).toBe(14);
    const input = applyChoice(CONTINUES, kind, 0, on(date));
    expect(input).toEqual({
      ...CONTINUES,
      [kind]: date,
      second_segment: { ...CONTINUES.second_segment, first_week_number: null },
    });
  });

  it.each([0, 1])("keeps the number of a second part that starts again at %i", (number) => {
    const input = calendarToInput(year(number));
    for (const choice of [
      applyChoice(input, "last_class", 0, on("2026-12-08")),
      applyChoice(input, "first_class", 0, on("2026-09-14")),
    ]) {
      expect(choice.second_segment).toEqual(input.second_segment);
      expect(choice.second_segment).toMatchObject({
        restart_numbering: true,
        first_week_number: number,
      });
    }
  });

  it("keeps the number when the choice is the date proposed", () => {
    expect(applyChoice(CONTINUES, "last_class", 0, on("2026-12-01"))).toEqual(CONTINUES);
    expect(applyChoice(CONTINUES, "first_class", 0, on("2026-09-08"))).toEqual(CONTINUES);
  });

  it("keeps the number after a choice for the second part or the exams", () => {
    const second = CONTINUES.second_segment;
    expect(applyChoice(CONTINUES, "first_class", 1, on("2027-01-04"))).toEqual({
      ...CONTINUES,
      second_segment: { ...second, first_class: "2027-01-04" },
    });
    expect(applyChoice(CONTINUES, "last_class", 1, on("2027-04-06"))).toEqual({
      ...CONTINUES,
      second_segment: { ...second, last_class: "2027-04-06" },
    });
    expect(
      applyChoice(CONTINUES, "exam_period", 1, { ...on("2027-04-12"), end: "2027-04-30" }),
    ).toEqual({ ...CONTINUES, exams_end: "2027-04-30" });
  });

  it("changes only the date of a calendar with one part", () => {
    const [first] = year(14).segments;
    const input = calendarToInput({ ...year(14), segments: first ? [first] : [] });
    expect(applyChoice(input, "last_class", 0, on("2026-12-08"))).toEqual({
      ...input,
      last_class: "2026-12-08",
    });
  });
});
