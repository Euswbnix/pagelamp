// Pure helpers for deadlines that can be ticked off. The core has the same rules
// (`pagelamp_core::views::place_deadlines`), which the Mac app uses: change both together.

import type { Deadline, EventKind } from "@/api/types";
import { calendarDayDiff } from "./format";

/** When a deadline is due, or when an event starts. */
export function deadlineTime(deadline: Deadline): string | null {
  return deadline.due_at ?? deadline.starts_at ?? null;
}

/** What can be done: work that is due, an exam or a to-do (`EventKind::is_deadline` in the core). */
const TICKABLE: readonly EventKind[] = ["assignment_due", "quiz_due", "exam", "planner_item"];

export function canBeDone(deadline: Deadline): boolean {
  return TICKABLE.includes(deadline.kind);
}

export function isDone(deadline: Deadline): boolean {
  return deadline.done != null;
}

/**
 * Whether a row is over, in every list alike. What can be done is over from the next day on: due
 * earlier today it is still to do, and being a little late is when it counts. A class or another
 * event is over once it has begun.
 */
export function isOver(deadline: Deadline, now: Date = new Date()): boolean {
  const at = deadlineTime(deadline);
  if (at === null) return false;
  return canBeDone(deadline) ? calendarDayDiff(at, now) < 0 : Date.parse(at) < now.getTime();
}

/** How many are still to do, from the start of today on, wherever a list has them. */
export function countOpen(rows: readonly Deadline[], now: Date = new Date()): number {
  return rows.filter(
    (row) => canBeDone(row) && deadlineTime(row) !== null && !isDone(row) && !isOver(row, now),
  ).length;
}

export interface DeadlineGroups {
  /** Open, from the start of today on: what was due earlier today is still there. */
  open: Deadline[];
  /** Due before today and still open, latest first. A calendar feed never says "handed in". */
  past: Deadline[];
  /** Done, latest first. */
  done: Deadline[];
}

/**
 * Where each deadline stands on the Deadlines page. `shownDone` is what counts for the place: a row
 * ticked just now keeps the one it had (`useTick`). Classes and undated rows aren't listed.
 */
export function placeDeadlines(
  rows: readonly Deadline[],
  shownDone: (row: Deadline) => boolean,
  now: Date = new Date(),
): DeadlineGroups {
  const groups: DeadlineGroups = { open: [], past: [], done: [] };
  const time = (row: Deadline) => Date.parse(deadlineTime(row) ?? "");
  const timed = rows
    .filter((row) => canBeDone(row) && deadlineTime(row) !== null)
    .sort((a, b) => time(a) - time(b));
  for (const row of timed) {
    if (shownDone(row)) groups.done.push(row);
    else if (isOver(row, now)) groups.past.push(row);
    else groups.open.push(row);
  }
  groups.past.reverse();
  groups.done.reverse();
  return groups;
}
