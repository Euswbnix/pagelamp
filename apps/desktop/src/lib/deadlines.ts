// Pure helpers for deadlines that can be ticked off.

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
  const timed = rows
    .filter(canBeDone)
    .map((row) => ({ row, at: deadlineTime(row) }))
    .filter((x): x is { row: Deadline; at: string } => x.at !== null)
    .sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
  for (const { row, at } of timed) {
    if (shownDone(row)) groups.done.push(row);
    else if (calendarDayDiff(at, now) < 0) groups.past.push(row);
    else groups.open.push(row);
  }
  groups.past.reverse();
  groups.done.reverse();
  return groups;
}
