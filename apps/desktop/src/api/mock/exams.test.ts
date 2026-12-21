import { describe, expect, it } from "vitest";
import type { AcceptedCalendar, Course, CourseCalendar, ExamAheadKind } from "../types";
import { createMockApi } from ".";
import { byExamOrder, examOf } from "./exams";

const NOW = new Date(2026, 8, 28, 10, 0); // Monday 2026-09-28
const fast = { latencyMs: 0, syncStepMs: 0, now: () => NOW, scenario: "proposals" as const };
const LEGACY = "canvas:canvas.demo.test/course/205";

const course = { id: "folder:demo/course/DEMO101", code: "DEMO101", name: "Demo" } as Course;

function accepted(
  calendar: Partial<CourseCalendar>,
  origin: AcceptedCalendar["origin"] = "user",
): AcceptedCalendar {
  return {
    id: 1,
    accepted_at: "2026-09-20T12:00:00Z",
    origin,
    stale: false,
    changed_materials: [],
    dates: [],
    calendar: {
      segments: [{ first_class: "2026-09-08", last_class: "2026-12-08", first_week_number: 1 }],
      breaks: [],
      weeks: [],
      ...calendar,
    },
  };
}

describe("exams ahead in the mock", () => {
  it("shows a final exam day until it passes, like the facade", () => {
    const calendar = accepted({
      final_exam_on: "2026-12-16",
      exam_period: { start: "2026-12-09", end: "2026-12-22" },
    });
    expect(examOf(course, calendar, false, "2026-12-10")).toMatchObject({
      kind: "final_exam",
      starts_on: "2026-12-16",
      ends_on: "2026-12-16",
      days_left: 6,
      state: "upcoming",
      in_doubt: false,
    });
    expect(examOf(course, calendar, false, "2026-12-16")?.state).toBe("today");
    expect(examOf(course, calendar, false, "2026-12-17")).toBeNull();
    expect(examOf(course, null, false, "2026-12-10")).toBeNull();
  });

  it("shows the student's end of exams alone, and a read period whole", () => {
    const period = { exam_period: { start: "2026-12-09", end: "2026-12-22" } };
    expect(examOf(course, accepted(period), false, "2026-12-10")).toMatchObject({
      kind: "exams_end",
      starts_on: "2026-12-22",
      days_left: 12,
    });
    const read = accepted(period, "scan");
    expect(examOf(course, read, false, "2026-12-10")).toMatchObject({
      kind: "exam_period",
      starts_on: "2026-12-09",
      ends_on: "2026-12-22",
      days_left: 0,
      state: "running",
    });
    expect(examOf(course, read, false, "2026-12-23")).toBeNull();
    // A copy's period may not be this course's: check the dates.
    expect(examOf(course, accepted(period), true, "2026-12-10")?.in_doubt).toBe(true);
    expect(examOf(course, { ...read, stale: true }, false, "2026-12-10")?.in_doubt).toBe(true);
  });

  it("sorts by days left, then final exam, exam period and end of exams, then by code", () => {
    const base = examOf(course, accepted({ final_exam_on: "2026-12-16" }), false, "2026-12-10");
    if (!base) throw new Error("a final exam ahead");
    const row = (code: string, kind: ExamAheadKind, days_left: number) => ({
      ...base,
      course_code: code,
      kind,
      days_left,
    });
    const rows = [
      row("DEMO099", "exams_end", 4),
      row("DEMO103", "final_exam", 4),
      row("DEMO102", "exam_period", 4),
      row("DEMO101", "final_exam", 4),
      row("DEMO104", "exams_end", 2),
      row("DEMO100", "exam_period", 2),
    ].sort(byExamOrder);
    expect(rows.map((r) => r.course_code)).toEqual([
      "DEMO100",
      "DEMO104",
      "DEMO101",
      "DEMO103",
      "DEMO102",
      "DEMO099",
    ]);
  });

  it("lists a course once its dates are saved, within the days asked for", async () => {
    const api = createMockApi(fast);
    const own = async () => (await api.examsAhead(30)).filter((r) => r.course_id === LEGACY);
    expect(await own()).toEqual([]);
    await api.setCourseDates(LEGACY, {
      first_class: "2026-09-08",
      last_class: "2026-12-04",
      final_exam_on: "2026-10-05",
      breaks: [],
    });
    expect(await own()).toMatchObject([
      { kind: "final_exam", starts_on: "2026-10-05", days_left: 7 },
    ]);
    expect((await api.examsAhead(6)).filter((r) => r.course_id === LEGACY)).toEqual([]);
  });
});
