import { describe, expect, it } from "vitest";
import type { Deadline, EventKind } from "@/api/types";
import { isDone } from "@/lib/deadlines";
import { countDue, forThisWeek, groupByDay } from "./thisWeek";

// Fixed local clock: Friday 2026-09-25, 10:00.
const NOW = new Date(2026, 8, 25, 10, 0);

function event(title: string, kind: EventKind, day: number, hour: number): Deadline {
  const when = new Date(2026, 8, 25 + day, hour, 0).toISOString();
  const isDue = kind !== "class_event" && kind !== "exam";
  return {
    id: title,
    source_id: "ical:test",
    title,
    kind,
    due_at: isDue ? when : null,
    starts_at: isDue ? null : when,
    updated_at: NOW.toISOString(),
  };
}

describe("groupByDay", () => {
  it("groups by calendar day, soonest first, with classes kept apart", () => {
    const groups = groupByDay(
      [
        event("Quiz", "quiz_due", 3, 9),
        event("Lecture", "class_event", 1, 10),
        event("Essay", "assignment_due", 1, 23),
        event("Lab", "assignment_due", 1, 8),
        event("Late tonight", "assignment_due", 0, 23),
      ],
      NOW,
    );
    expect(groups.map((g) => g.dayDiff)).toEqual([0, 1, 3]);
    expect(groups[1]?.deadlines.map((d) => d.title)).toEqual(["Lab", "Essay"]);
    expect(groups[1]?.classes.map((d) => d.title)).toEqual(["Lecture"]);
    expect(groups[0]?.deadlines.map((d) => d.title)).toEqual(["Late tonight"]);
  });

  it("drops events without any time", () => {
    const untimed: Deadline = { ...event("No date", "other", 1, 9), due_at: null, starts_at: null };
    expect(groupByDay([untimed], NOW)).toEqual([]);
  });
});

describe("countDue", () => {
  it("counts deadlines and exams but not class meetings or untimed events", () => {
    const untimed: Deadline = { ...event("No date", "other", 1, 9), due_at: null, starts_at: null };
    const groups = groupByDay(
      [
        event("Lecture", "class_event", 1, 10),
        event("Essay", "assignment_due", 1, 23),
        event("Midterm", "exam", 2, 18),
        untimed,
      ],
      NOW,
    );
    expect(countDue(groups, NOW)).toBe(2);
  });

  it("counts what was due earlier today, not what is done, nor an event that isn't due", () => {
    const done = { ...event("Essay", "assignment_due", 1, 23), done: { by: "submitted" as const } };
    const rows = [
      done,
      event("This morning", "quiz_due", 0, 8),
      event("Lab", "quiz_due", 2, 9),
      event("Career fair", "other", 2, 10),
    ];
    const groups = groupByDay(rows, NOW);
    expect(countDue(groups, NOW)).toBe(2);
    // Such an event stands with the classes.
    const day = groups.find((g) => g.dayDiff === 2);
    expect(day?.deadlines.map((d) => d.title)).toEqual(["Lab"]);
    expect(day?.classes.map((d) => d.title)).toEqual(["Career fair"]);
  });
});

describe("groupByDay with a day window", () => {
  it("keeps today and the next 6 calendar days, nothing on the 8th", () => {
    const groups = groupByDay(
      [
        event("Due today", "assignment_due", 0, 23),
        event("Due in 6 days", "assignment_due", 6, 23),
        // 7 × 24 h from 10:00 today reaches 09:00 on day 7 — outside "this week".
        event("Early on day 7", "assignment_due", 7, 9),
      ],
      NOW,
      7,
    );
    expect(groups.map((g) => g.dayDiff)).toEqual([0, 6]);
  });
});

describe("forThisWeek", () => {
  const titles = (rows: Deadline[], shownDone = isDone) =>
    forThisWeek(rows, shownDone, NOW).map((row) => row.title);

  it("keeps an open deadline from earlier today, but no class that is over", () => {
    const rows = [
      event("Due this morning", "assignment_due", 0, 8),
      event("Lecture this morning", "class_event", 0, 9),
      event("Lecture tonight", "class_event", 0, 18),
      event("Due tonight", "assignment_due", 0, 23),
    ];
    expect(titles(rows)).toEqual(["Due this morning", "Lecture tonight", "Due tonight"]);
  });

  it("leaves out what is done, unless it was ticked in this list just now", () => {
    const done = { ...event("Essay", "assignment_due", 1, 23), done: { by: "student" as const } };
    expect(titles([done])).toEqual([]);
    expect(titles([done], () => false)).toEqual(["Essay"]);
  });
});
