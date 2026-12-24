// Date/time formatting with the platform's Intl APIs, in the UI language.
// All functions take `now` so they are deterministic in tests.

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

// A formatter takes 10 to 30 KB outside the script's own memory, and the web view is late to give
// that back: on Windows, rows that count the minutes made a waiting PageLamp grow by more than a
// megabyte a minute. So one of each kind is kept, for the minute it was made in: a computer that
// moves to another time zone is right again with the next one.
const kept = new Map<string, unknown>();
let keptIn = Number.NaN;
function keep<T>(key: string, make: () => T): T {
  const minute = Math.floor(Date.now() / MINUTE);
  if (minute !== keptIn) {
    kept.clear();
    keptIn = minute;
  }
  if (!kept.has(key)) kept.set(key, make());
  return kept.get(key) as T;
}

function dates(locale: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${locale} ${JSON.stringify(options)}`;
  return keep(key, () => new Intl.DateTimeFormat(locale, options));
}

/** "A, B, and C" / "A、B和C". */
export function formatList(items: string[], locale: string): string {
  return new Intl.ListFormat(locale, { type: "conjunction" }).format(items);
}

/** "5 minutes ago", "in 2 days", "yesterday" — for sync freshness and deadlines. */
export function formatRelative(iso: string, locale: string, now: Date = new Date()): string {
  const diff = Date.parse(iso) - now.getTime();
  const abs = Math.abs(diff);
  const rtf = keep(
    `${locale} relative`,
    () => new Intl.RelativeTimeFormat(locale, { numeric: "auto" }),
  );
  // Under a minute reads as "1 minute ago": Intl's "now" would make "Synced now" / "现在同步"
  // sound like a command.
  if (abs < MINUTE) return rtf.format(diff < 0 ? -1 : 1, "minute");
  if (abs < HOUR) return rtf.format(Math.round(diff / MINUTE), "minute");
  if (abs < DAY) return rtf.format(Math.round(diff / HOUR), "hour");
  return rtf.format(calendarDayDiff(iso, now), "day");
}

/** Whole calendar days between `now` and `iso` in local time (tomorrow = 1). */
export function calendarDayDiff(iso: string, now: Date = new Date()): number {
  const a = new Date(iso);
  const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  return Math.round((startOf(a) - startOf(now)) / DAY);
}

/** "Fri, Oct 3, 11:59 PM" / "10月3日周五 23:59". */
export function formatDateTime(iso: string, locale: string): string {
  return dates(locale, {
    weekday: "short",
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  }).format(new Date(iso));
}

/** "Fri, Oct 3" / "10月3日周五". */
export function formatDay(iso: string, locale: string): string {
  return dates(locale, {
    weekday: "short",
    month: "short",
    day: "numeric",
  }).format(new Date(iso));
}

/** An instant as a plain date in local time: "Sep 25, 2026" / "2026年9月25日". */
export function formatDate(iso: string, locale: string): string {
  return dates(locale, {
    year: "numeric",
    month: "short",
    day: "numeric",
  }).format(new Date(iso));
}

/** Calendar date "YYYY-MM-DD" → "Oct 3, 2026" (no timezone shift). */
export function formatIsoDate(date: string, locale: string): string {
  const [y, m, d] = date.split("-").map(Number) as [number, number, number];
  return dates(locale, {
    year: "numeric",
    month: "short",
    day: "numeric",
  }).format(new Date(y, m - 1, d));
}

/** Calendar date "YYYY-MM-DD" → "Fri, Oct 3" (no timezone shift). */
export function formatIsoDay(date: string, locale: string): string {
  const [y, m, d] = date.split("-").map(Number) as [number, number, number];
  return dates(locale, {
    weekday: "short",
    month: "short",
    day: "numeric",
  }).format(new Date(y, m - 1, d));
}

/** Today's local date as "YYYY-MM-DD". */
export function todayIso(now: Date = new Date()): string {
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  return `${now.getFullYear()}-${m}-${d}`;
}
