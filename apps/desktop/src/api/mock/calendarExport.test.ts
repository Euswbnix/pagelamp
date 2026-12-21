import { describe, expect, it } from "vitest";
import type { Deadline } from "../types";
import { createMockApi } from ".";
import { calendarExportOf } from "./calendarExport";

const NOW = new Date(2026, 8, 28, 10, 0); // Monday 2026-09-28
const fast = { latencyMs: 0, syncStepMs: 0, now: () => NOW };
const LEGACY = "canvas:canvas.demo.test/course/205";

function summaries(ics: string): string[] {
  return ics
    .split("\r\n")
    .filter((line) => line.startsWith("SUMMARY:"))
    .map((line) => line.slice("SUMMARY:".length));
}

describe("calendar export in the mock", () => {
  it("leaves a calendar feed's deadlines out unless asked, like the facade", async () => {
    // (The default demo has a deadline handed in on Canvas.)
    const api = createMockApi(fast);
    const plain = await api.exportCalendarIcs({});
    if (!plain) throw new Error("the mock always saves");
    expect(plain.ics.startsWith("BEGIN:VCALENDAR\r\n")).toBe(true);
    expect(plain.ics.endsWith("END:VCALENDAR\r\n")).toBe(true);
    // (The demo's deadlines all come from its calendar feed.)
    expect(plain.deadlines).toBe(0);
    expect(plain.feed_deadlines_left_out).toBeGreaterThan(0);

    const all = await api.exportCalendarIcs({ include_feed_entries: true });
    if (!all) throw new Error("the mock always saves");
    expect(all.deadlines).toBe(plain.feed_deadlines_left_out);
    expect(all.feed_deadlines_left_out).toBe(0);
    // No class, and nothing done unless asked for.
    const listed = (await api.listDeadlines(null, 3650, 0)).filter((d) => d.kind !== "class_event");
    expect(all.deadlines).toBe(listed.filter((d) => !d.done).length);
    const done = await api.exportCalendarIcs({ include_feed_entries: true, include_done: true });
    expect(done?.deadlines).toBe(listed.length);
    expect(listed.some((d) => d.done)).toBe(true);
  });

  it("adds the exams, in the app's language, and each part can be left out", async () => {
    const api = createMockApi({ ...fast, scenario: "proposals" });
    await api.setCourseDates(LEGACY, {
      first_class: "2026-09-08",
      last_class: "2026-12-04",
      final_exam_on: "2026-12-10",
      breaks: [],
    });
    const english = await api.exportCalendarIcs({ deadlines: false, plan_tasks: false });
    const [exam] = await api.examsAhead(365);
    expect(english?.exams).toBe(1);
    expect(summaries(english?.ics ?? "")).toEqual([`${exam?.course_code}: Final exam`]);
    const chinese = await api.exportCalendarIcs({
      deadlines: false,
      plan_tasks: false,
      locale: "zh-CN",
    });
    expect(summaries(chinese?.ics ?? "")).toEqual([`${exam?.course_code}: 期末考试`]);
    const none = await api.exportCalendarIcs({ deadlines: false, exams: false, plan_tasks: false });
    expect(none).toMatchObject({ deadlines: 0, exams: 0, plan_tasks: 0 });
    expect(summaries(none?.ics ?? "")).toEqual([]);
  });

  it("names a course by its name when its code is blank, and leaves out what has no time", () => {
    const deadline = (id: string, more: Partial<Deadline>): Deadline => ({
      id,
      kind: "assignment_due",
      source_id: "canvas:demo",
      title: `Demo ${id}`,
      updated_at: "2026-09-20T12:00:00Z",
      due_at: "2026-09-30T12:00:00Z",
      ...more,
    });
    const file = calendarExportOf(
      {
        deadlines: [
          deadline("a", { course_code: " ", course_name: "Demo Studies" }),
          deadline("b", { course_code: "", course_name: "\t", title: "Lab\tprep\u0007\rnow" }),
          deadline("c", { due_at: null, starts_at: null }),
        ],
        feedSources: new Set(),
        exams: [],
        tasks: [],
      },
      {},
    );
    expect(file.deadlines).toBe(2);
    expect(summaries(file.ics)).toEqual(["Demo Studies: Demo a", "Lab prep\\nnow"]);
  });
});
