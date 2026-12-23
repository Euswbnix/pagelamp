import { describe, expect, it } from "vitest";
import type { Deadline, DoneBy, EventKind } from "@/api/types";
import { canBeDone, isDone, placeDeadlines } from "./deadlines";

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
    ["back to standard time", 2026, 10, 1],
    ["to summer time", 2027, 2, 14],
  ])("goes by calendar days when the clocks change %s", (_, year, month, day) => {
    const rows = [
      row("Day before 23:30", new Date(year, month, day - 1, 23, 30)),
      row("That day 00:30", new Date(year, month, day, 0, 30)),
      row("Day after 00:30", new Date(year, month, day + 1, 0, 30)),
    ];
    const late = new Date(year, month, day, 23, 45);
    expect(placed(rows, late)).toEqual({
      open: ["That day 00:30", "Day after 00:30"],
      past: ["Day before 23:30"],
      done: [],
    });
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
