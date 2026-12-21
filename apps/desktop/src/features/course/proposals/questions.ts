// What a proposal leaves to the student (calendar design §7.10): the questions its card asks, one
// for each date, and what it only shows, because no answer would change what accepting saves.

import type {
  AlternativeDate,
  CalendarConflict,
  CalendarProposal,
  ConflictCode,
  CourseCalendar,
  DateKind,
  ProposedDate,
} from "@/api/types";
import { addDays, parseIso } from "@/lib/isoDate";

/** The reasons that bring a date of their own: the week numbers, Canvas, the two calendars. */
export type DateSource = Exclude<ConflictCode, "syllabus_from_another_year" | "inconsistent">;

/** A date to choose, with what gives it besides the materials it quotes. */
export interface Option extends AlternativeDate {
  sources: DateSource[];
}

/** A choice between dates for one field: the proposal's own date first, then the others. */
export interface Question {
  key: string;
  kind: DateKind;
  segment: number;
  /** The materials give different dates. */
  materialsDiffer: boolean;
  /** What else disagrees, or doesn't fit. */
  codes: ConflictCode[];
  options: Option[];
  /**
   * No default, the student must choose: a conflict, the day of the final exam, or the day in
   * force is one of the others. A note that moves a date names both days, and the proposal's own
   * can be the wrong one.
   */
  required: boolean;
  /** "No break then" is an answer too (`NO_BREAK`). */
  orNone: boolean;
  /** The answer that the course's dates have now, if it is one of these. */
  now: string | null;
}

/** Dates the student reads and compares; `code` null: the materials give different ones. */
export interface Notice {
  key: string;
  kind: DateKind;
  segment: number;
  code: ConflictCode | null;
  options: AlternativeDate[];
}

/** The answer that there is no break then; the others are an option's `optionKey`. */
export const NO_BREAK = "none";

/** What choosing an option saves: one day, the last day of the exams, or a break's two. */
export function optionKey(kind: DateKind, { date, end }: AlternativeDate): string {
  if (kind === "first_class" || kind === "last_class" || kind === "final_exam") return date;
  return kind === "exam_period" ? (end ?? date) : `${date}/${end ?? date}`;
}

/** Every answer a question takes. */
export const answersTo = ({ kind, options, orNone }: Question): string[] => [
  ...options.map((option) => optionKey(kind, option)),
  ...(orNone ? [NO_BREAK] : []),
];

/** The materials give several days for the final exam: no day is known until the student says so. */
export const isExamQuestion = (d: ProposedDate) =>
  d.kind === "final_exam" && d.alternatives.length > 0;

/**
 * The exams end on one day and only their first day differs. What accepting sends has no place
 * for that day: the proposal's own is saved, whatever is chosen.
 */
const sameExamsEnd = (kind: DateKind, options: AlternativeDate[]) =>
  kind === "exam_period" && new Set(options.map((o) => optionKey(kind, o))).size === 1;

/** The materials differ about a date that no choice changes. */
const isDateNotice = (d: ProposedDate) =>
  d.alternatives.length > 0 && sameExamsEnd(d.kind, readings(d));

/** A conflict that no choice of a date settles: the student reads it, and edits if needed. */
const isNotice = (c: CalendarConflict) =>
  c.options.length === 0 || c.kind === "week_start" || sameExamsEnd(c.kind, c.options);

const readings = ({ date, end, label, evidence, alternatives }: ProposedDate) => [
  { date, end, label, evidence },
  ...alternatives,
];

const daysOf = (options: AlternativeDate[]) =>
  options.map((o) => `${o.date}/${o.end ?? ""}`).join("|");

/** The weekdays of a break: the week of October 26 is the same with the weekends around it. */
function weekdaysOf(start: string, end: string): string {
  const from = (parseIso(start).getDay() + 6) % 7;
  const to = (parseIso(end).getDay() + 6) % 7;
  return `${addDays(start, from > 4 ? 7 - from : 0)}/${addDays(end, to > 4 ? 4 - to : 0)}`;
}

/** Whether a calendar has this date. A first or last class counts in these `parts` of the year. */
function hasDate(
  calendar: CourseCalendar,
  parts: CourseCalendar["segments"],
  kind: DateKind,
  option: AlternativeDate,
) {
  const { date, end } = option;
  if (kind === "break_span") {
    const days = weekdaysOf(date, end ?? date);
    return calendar.breaks.some(({ span }) => weekdaysOf(span.start, span.end) === days);
  }
  if (kind === "exam_period") return calendar.exam_period?.end === optionKey(kind, option);
  if (kind === "final_exam") return calendar.final_exam_on === date;
  return parts.some(
    (part) => date === (kind === "first_class" ? part.first_class : part.last_class),
  );
}

/** Whether a calendar has no break on any of these days. */
const isFree = ({ breaks }: CourseCalendar, options: AlternativeDate[]) =>
  !breaks.some(({ span }) =>
    options.some(({ date, end }) => span.start <= (end ?? date) && date <= span.end),
  );

const isSource = (code: ConflictCode): code is DateSource =>
  code !== "syllabus_from_another_year" && code !== "inconsistent";

/** What one reason asks, before the questions about the same date become one. */
type Asked = Omit<Question, "key" | "now">;

/**
 * The questions about a proposal. A date can be asked about for several reasons (the materials
 * differ, and Canvas has another one too): it is still one question, with every date that was
 * named for it, so that two answers can't contradict each other. A course can have several
 * breaks: two questions are about the same one if they share an option. `inForce`: the course's
 * dates now, if it has any.
 */
export function questionsOf(
  proposal: CalendarProposal,
  inForce: CourseCalendar | null = null,
): Question[] {
  const { dates, conflicts } = proposal;
  /** The proposal's own date. The breaks in its list are never of the second part. */
  const isOwn = (kind: DateKind, segment: number, option: AlternativeDate) =>
    dates.some(
      (d) =>
        d.kind === kind &&
        (kind === "break_span" || d.segment === segment) &&
        optionKey(kind, d) === optionKey(kind, option),
    );
  const asked: Asked[] = [
    ...dates
      .filter((d) => d.alternatives.length > 0 && !isDateNotice(d))
      .map((d) => ({
        kind: d.kind,
        segment: d.segment,
        materialsDiffer: true,
        codes: [],
        options: readings(d).map((option) => ({ ...option, sources: [] })),
        required: isExamQuestion(d),
        orNone: false,
      })),
    ...conflicts
      .filter((c) => !isNotice(c))
      .map(({ code, kind, segment, options }) => ({
        kind,
        segment,
        materialsDiffer: false,
        codes: [code],
        // The proposal's own date is there to compare with: the reason gives the other one.
        options: options.map((option) => ({
          ...option,
          sources: isSource(code) && !isOwn(kind, segment, option) ? [code] : [],
        })),
        required: true,
        orNone: kind === "break_span",
      })),
  ];
  let questions: Asked[] = [];
  for (const question of asked) {
    const same = questions.filter((other) => sameDate(other, question));
    const merged = [...same, question].reduce(both);
    questions = same[0]
      ? questions.flatMap((q) => (q === same[0] ? [merged] : same.includes(q) ? [] : [q]))
      : [...questions, merged];
  }
  return questions.map((question) => {
    const { kind, segment, orNone } = question;
    const options = distinct(kind, question.options);
    // Its date is what it asks, whatever the reasons: an answer stays when one of them goes.
    const own = options.find((option) => isOwn(kind, segment, option)) ?? options[0];
    const key = kind === "break_span" && own ? optionKey(kind, own) : segment;
    const isIn = (parts: CourseCalendar["segments"]) => (option: Option) =>
      !!inForce && hasDate(inForce, parts, kind, option);
    // (The last class of a year stands in the first part while no start of a second one is known.
    // But the day that the question's own part has now goes first.)
    const all = inForce?.segments ?? [];
    const inPart = isIn(all.slice(segment, segment + 1));
    const isInForce = options.some(inPart) ? inPart : isIn(all);
    const same = own && isInForce(own) ? own : options.find(isInForce);
    const none = orNone && inForce && isFree(inForce, options) ? NO_BREAK : null;
    return {
      ...question,
      key: `${kind}-${key}`,
      options,
      required: question.required || (!!same && same !== own),
      now: same ? optionKey(kind, same) : none,
    };
  });
}

function sameDate(one: Asked, other: Asked): boolean {
  const { kind } = one;
  if (kind !== other.kind) return false;
  if (kind !== "break_span") return one.segment === other.segment;
  const days = new Set(one.options.map((option) => optionKey(kind, option)));
  return other.options.some((option) => days.has(optionKey(kind, option)));
}

const both = (one: Asked, other: Asked): Asked => ({
  ...other,
  materialsDiffer: one.materialsDiffer || other.materialsDiffer,
  codes: [...new Set([...one.codes, ...other.codes])],
  options: [...one.options, ...other.options],
  required: one.required || other.required,
  orNone: one.orNone || other.orNone,
});

/** Each date once, with all that gives it and what the schedule counts with it. */
function distinct(kind: DateKind, options: Option[]): Option[] {
  const all = new Map<string, Option>();
  for (const option of options) {
    const key = optionKey(kind, option);
    const same = all.get(key);
    if (!same) {
      all.set(key, option);
      continue;
    }
    const more = option.evidence.filter(
      (e) => !same.evidence.some((s) => s.material_id === e.material_id && s.quote === e.quote),
    );
    all.set(key, {
      ...same,
      label: same.label || option.label,
      evidence: [...same.evidence, ...more],
      sources: [...new Set([...same.sources, ...option.sources])],
      first_week_number: same.first_week_number ?? option.first_week_number,
      numbered: same.numbered ?? option.numbered,
    });
  }
  return [...all.values()];
}

/** What is shown about a proposal's dates without asking. */
export function noticesOf(proposal: CalendarProposal): Notice[] {
  return [
    ...proposal.dates.filter(isDateNotice).map((d) => ({
      key: `alt-${d.kind}-${d.segment}`,
      kind: d.kind,
      segment: d.segment,
      code: null,
      options: readings(d),
    })),
    ...proposal.conflicts.filter(isNotice).map((c) => ({
      key: `${c.code}-${c.kind}-${c.segment}-${daysOf(c.options)}`,
      kind: c.kind,
      segment: c.segment,
      code: c.code,
      options: c.options,
    })),
  ];
}
