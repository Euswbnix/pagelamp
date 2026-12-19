// Calendar arithmetic on ISO dates ("2026-09-30") in the local calendar: no time zone shifts a day.

import { todayIso } from "./format";

const WEEK_MS = 7 * 24 * 60 * 60 * 1000;

export function parseIso(iso: string): Date {
  const [y, m, d] = iso.split("-").map(Number) as [number, number, number];
  return new Date(y, m - 1, d);
}

export function addDays(iso: string, days: number): string {
  const d = parseIso(iso);
  return todayIso(new Date(d.getFullYear(), d.getMonth(), d.getDate() + days));
}

/** The Monday of the week containing `iso`. */
export function mondayOf(iso: string): string {
  return addDays(iso, -((parseIso(iso).getDay() + 6) % 7));
}

/**
 * The Monday of the week that a first day of classes counts for: a Saturday's or a Sunday's is
 * the one after it (as the facade counts the weeks).
 */
export function firstWeekMonday(firstClass: string): string {
  return mondayOf(addDays(firstClass, 2));
}

/** The weeks from one Monday to another; negative when the other is earlier. */
export function weeksBetween(monday: string, other: string): number {
  return Math.round((parseIso(other).getTime() - parseIso(monday).getTime()) / WEEK_MS);
}
