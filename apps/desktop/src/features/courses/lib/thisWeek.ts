// Pure helpers for the "This week" strip.

import type { Deadline } from "@/api/types";
import { canBeDone, countOpen, deadlineTime, isOver } from "@/lib/deadlines";
import { calendarDayDiff } from "@/lib/format";

export interface DayGroup {
  /** Calendar days from today: 0 = today, 1 = tomorrow. */
  dayDiff: number;
  /** A timestamp on that day, used to format the heading. */
  iso: string;
  /** Things that are due (assignments, quizzes, exams, to-dos). */
  deadlines: Deadline[];
  /** Class meetings and other events: shown, but quieter than deadlines. */
  classes: Deadline[];
}

/**
 * Groups events by local calendar day, soonest first. Events without a time are dropped, and
 * with `days` set only today and the following `days - 1` calendar days are kept (the backend's
 * window is "now + N×24 h", which would reach into an extra day).
 */
export function groupByDay(items: Deadline[], now: Date = new Date(), days?: number): DayGroup[] {
  const timed = items
    .map((deadline) => ({ deadline, iso: deadlineTime(deadline) }))
    .filter((x): x is { deadline: Deadline; iso: string } => x.iso !== null)
    .sort((a, b) => Date.parse(a.iso) - Date.parse(b.iso));

  const groups = new Map<number, DayGroup>();
  for (const { deadline, iso } of timed) {
    const dayDiff = calendarDayDiff(iso, now);
    if (days !== undefined && (dayDiff < 0 || dayDiff >= days)) continue;
    let group = groups.get(dayDiff);
    if (!group) {
      group = { dayDiff, iso, deadlines: [], classes: [] };
      groups.set(dayDiff, group);
    }
    (canBeDone(deadline) ? group.deadlines : group.classes).push(deadline);
  }
  return [...groups.values()].sort((a, b) => a.dayDiff - b.dayDiff);
}

/**
 * What This Week shows of the backend's rows: what isn't over (`isOver`) nor done. `shownDone`: the
 * row counts as done here (one ticked just now doesn't, and stays).
 */
export function forThisWeek(
  rows: readonly Deadline[],
  shownDone: (row: Deadline) => boolean,
  now: Date = new Date(),
): Deadline[] {
  return rows.filter((row) => deadlineTime(row) !== null && !shownDone(row) && !isOver(row, now));
}

/** What is still to do in the groups: no classes, nothing done; what was due earlier today counts. */
export function countDue(groups: DayGroup[], now: Date = new Date()): number {
  return groups.reduce((sum, group) => sum + countOpen(group.deadlines, now), 0);
}
