import { describe, expect, it } from "vitest";
import { firstWeekMonday, weeksBetween } from "./isoDate";

describe("the week a first day of classes counts for", () => {
  it("is its own, or the next one for a weekend", () => {
    const monday = "2026-09-14";
    const counted = ["2026-09-12", "2026-09-13", "2026-09-14", "2026-09-18"];
    expect(counted.map(firstWeekMonday)).toEqual(counted.map(() => monday));
    expect(firstWeekMonday("2026-09-19")).toBe("2026-09-21");
  });

  it("counts whole weeks, over a change of the clock and a new year too", () => {
    expect(weeksBetween("2026-10-26", "2026-11-02")).toBe(1);
    expect(weeksBetween("2027-03-15", "2027-03-08")).toBe(-1);
    expect(weeksBetween("2026-09-07", "2027-01-11")).toBe(18);
  });
});
