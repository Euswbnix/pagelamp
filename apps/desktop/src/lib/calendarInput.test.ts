import { describe, expect, it } from "vitest";
import type { AlternativeDate, CourseDatesInput } from "@/api/types";
import { applyChoice } from "./calendarInput";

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
    expect(applyChoice(input, { ...ask, options: other }, other[0] ?? null).breaks[0]).toEqual({
      kind: "other",
      start: "2026-09-21",
      end: "2026-09-25",
      numbered: false,
      label: "Fall break",
    });
  });
});
