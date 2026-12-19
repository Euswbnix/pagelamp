// Calendar arithmetic on ISO dates ("2026-09-30") in the local calendar: no time zone shifts a day.

import { todayIso } from "./format";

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
