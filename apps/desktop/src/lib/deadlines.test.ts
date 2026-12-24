import { afterAll, describe, expect, it, vi } from "vitest";
import type { Deadline, DoneBy, EventKind } from "@/api/types";
import { groupByDay } from "@/features/courses/lib/thisWeek";
import { canBeDone, countOpen, isDone, isOver, placeDeadlines } from "./deadlines";

// The core has the same rules (`views/places.rs`), for the Mac app, until this app takes them from
// there: its tests are these cases, change both together.

// A place whose clocks change, whatever the computer's own zone is (UTC on some).
vi.hoisted(() => vi.stubEnv("TZ", "America/Toronto"));
afterAll(() => {
  vi.unstubAllEnvs();
});

function row(title: string, when: Date | null, kind: EventKind = "assignment_due", by?: DoneBy) {
  const at = when?.toISOString() ?? null;
  const deadline: Deadline = {
    id: title,
    source_id: "ical:test",
    title,
    kind,
    due_at: at,
    starts_at: null,
    updated_at: "2026-09-01T00:00:00Z",
    done: by ? { by } : null,
  };
  return deadline;
}

function placed(rows: Deadline[], now: Date, shownDone = isDone) {
  const { open, past, done } = placeDeadlines(rows, shownDone, now);
  const titles = (list: Deadline[]) => list.map((d) => d.title);
  return { open: titles(open), past: titles(past), done: titles(done) };
}

describe("placeDeadlines", () => {
  // Friday 2026-09-25, 14:00.
  const NOW = new Date(2026, 8, 25, 14, 0);

  it("keeps what was due earlier today open until midnight", () => {
    const rows = [
      row("Yesterday 23:59", new Date(2026, 8, 24, 23, 59)),
      row("Today 00:00", new Date(2026, 8, 25, 0, 0)),
      row("Today 12:00", new Date(2026, 8, 25, 12, 0)),
      row("Tomorrow", new Date(2026, 8, 26, 9, 0)),
    ];
    expect(placed(rows, NOW)).toEqual({
      open: ["Today 00:00", "Today 12:00", "Tomorrow"],
      past: ["Yesterday 23:59"],
      done: [],
    });
    const midnight = new Date(2026, 8, 26, 0, 0, 1);
    expect(placed(rows, midnight).past).toEqual(["Today 12:00", "Today 00:00", "Yesterday 23:59"]);
  });

  it.each([
    ["back to standard time, a day of 25 hours", 2026, 10, 1, 25],
    ["to summer time, a day of 23 hours", 2027, 2, 14, 23],
  ])("goes by calendar days when the clocks change %s", (_, year, month, day, hours) => {
    const at = (d: number, hour: number, minute: number) => new Date(year, month, d, hour, minute);
    // The zone is the one of this test, else it would prove nothing.
    expect((at(day + 1, 0, 0).getTime() - at(day, 0, 0).getTime()) / 3_600_000).toBe(hours);
    const rows = [
      row("Day before 23:30", at(day - 1, 23, 30)),
      row("That day 00:30", at(day, 0, 30)),
      row("That day 23:30", at(day, 23, 30)),
      row("Day after 00:30", at(day + 1, 0, 30)),
      row("Two days after 23:30", at(day + 2, 23, 30)),
    ];
    for (const now of [at(day, 0, 5), at(day, 12, 0), at(day, 23, 55)]) {
      const { open, past } = placeDeadlines(rows, isDone, now);
      expect(past.map((d) => d.title)).toEqual(["Day before 23:30"]);
      const days = groupByDay(open, now).map((g) => [g.dayDiff, g.deadlines.map((d) => d.title)]);
      expect(days).toEqual([
        [0, ["That day 00:30", "That day 23:30"]],
        [1, ["Day after 00:30"]],
        [2, ["Two days after 23:30"]],
      ]);
    }
    // From the evening before, the changed day is tomorrow, also at its end.
    const before = groupByDay(rows.slice(1, 3), at(day - 1, 23, 45));
    expect(before.map((g) => g.dayDiff)).toEqual([1]);
  });

  it("puts done ones apart, latest first, whenever they were due", () => {
    const rows = [
      row("Last week", new Date(2026, 8, 18), "quiz_due", "student"),
      row("Next week", new Date(2026, 9, 2), "exam", "submitted"),
      row("Open", new Date(2026, 9, 1)),
    ];
    expect(placed(rows, NOW)).toEqual({
      open: ["Open"],
      past: [],
      done: ["Next week", "Last week"],
    });
    // Ticked just now: it keeps its place.
    expect(placed(rows, NOW, () => false).open).toEqual(["Open", "Next week"]);
  });

  it("lists no classes, no other events and nothing without a time", () => {
    const at = new Date(2026, 8, 26);
    const rows = [row("Class", at, "class_event"), row("Fair", at, "other"), row("Undated", null)];
    expect(placed(rows, NOW)).toEqual({ open: [], past: [], done: [] });
  });
});

it("only work that is due, an exam or a to-do can be done", () => {
  const kinds: EventKind[] = [
    "assignment_due",
    "quiz_due",
    "exam",
    "planner_item",
    "class_event",
    "other",
  ];
  const can = kinds.filter((kind) => canBeDone(row("x", null, kind)));
  expect(can).toEqual(["assignment_due", "quiz_due", "exam", "planner_item"]);
});

describe("what is over, and what is still to do", () => {
  const NOW = new Date(2026, 8, 25, 14, 0);
  const morning = new Date(2026, 8, 25, 9, 0);

  it("a deadline is over from the next day on, a class once it has begun", () => {
    expect(isOver(row("Quiz", morning, "quiz_due"), NOW)).toBe(false);
    expect(isOver(row("Quiz", morning, "quiz_due"), new Date(2026, 8, 26, 0, 1))).toBe(true);
    expect(isOver(row("Class", morning, "class_event"), NOW)).toBe(true);
    expect(isOver(row("Fair", morning, "other"), NOW)).toBe(true);
    expect(isOver(row("Undated", null), NOW)).toBe(false);
  });

  it("counts what can be done, isn't, and is due today or later", () => {
    const later = new Date(2026, 8, 28);
    const rows = [
      row("This morning", morning),
      row("Later", later, "exam"),
      row("Done", later, "quiz_due", "submitted"),
      row("Yesterday", new Date(2026, 8, 24)),
      row("Class", later, "class_event"),
      row("Fair", later, "other"),
      row("Undated", null),
    ];
    expect(countOpen(rows, NOW)).toBe(2);
  });
});
