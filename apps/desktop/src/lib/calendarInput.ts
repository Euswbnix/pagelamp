// A course calendar as the dates form's input, and the student's choices applied to it. Used
// when a proposal is accepted with choices or edited (calendar design §7.10); the facade still
// validates whatever is sent.

import type {
  AlternativeDate,
  CourseCalendar,
  CourseDatesInput,
  DateKind,
  TermResolution,
} from "@/api/types";
import { addDays, mondayOf } from "./isoDate";

export function calendarToInput(calendar: CourseCalendar): CourseDatesInput {
  const [first, second] = calendar.segments;
  return {
    first_class: first?.first_class ?? null,
    first_week_number: first?.first_week_number ?? null,
    last_class: first?.last_class ?? null,
    exams_end: calendar.exam_period?.end ?? null,
    final_exam_on: calendar.final_exam_on ?? null,
    no_final_exam: !calendar.final_exam_on,
    breaks: calendar.breaks.map((b) => ({
      kind: b.kind,
      start: b.span.start,
      end: b.span.end,
      numbered: b.numbered,
      label: b.label || null,
    })),
    second_segment: second
      ? {
          first_class: second.first_class,
          last_class: second.last_class ?? null,
          restart_numbering: second.first_week_number <= 1,
          // Its own number, which needn't be 1 or the one after the first part's last week.
          first_week_number: second.first_week_number,
        }
      : null,
  };
}

/**
 * The dates form's starting point for a proposal, in the shape the resolver gives it: its dates,
 * or `chosen`, the same with the student's answers in them (`applyChoice`). A second part whose
 * number went with an answer keeps the proposal's here: whether it is counted on or starts again
 * is read from it, and the form is told to count it anew.
 */
export function proposalAsTerm(
  calendar: CourseCalendar,
  chosen: CourseDatesInput | null,
): TermResolution {
  const input = chosen ?? calendarToInput(calendar);
  const [first, second] = calendar.segments;
  const teaching = [
    input.first_class && {
      first_class: input.first_class,
      last_class: input.last_class ?? null,
      first_week_number: input.first_week_number ?? first?.first_week_number ?? 1,
    },
    input.second_segment && {
      first_class: input.second_segment.first_class,
      last_class: input.second_segment.last_class ?? null,
      first_week_number: input.second_segment.first_week_number ?? second?.first_week_number ?? 1,
    },
  ].filter((part) => !!part);
  return {
    week_one_monday: null,
    teaching,
    breaks: input.breaks.map((b) => ({
      kind: b.kind,
      span: { start: b.start, end: b.end },
      numbered: b.numbered,
      label: b.label ?? "",
    })),
    exams_end: input.exams_end ?? null,
    final_exam_on: input.final_exam_on ?? null,
    anchor: "none",
    anchor_confidence: "low",
    anchor_origin: null,
    ai_label: null,
    outer_frame: null,
    not_used: [],
    student_start: null,
    student_end: null,
    student_dates_confirmed: true,
    own_calendar: false,
    copied_calendar: false,
  };
}

/**
 * `input` with one date replaced by the student's choice (null: none of the dates). Another first
 * or last day of the first part, or another break in it, changes the weeks a second part
 * continues from: its number goes then, and the facade counts it again (the dates form's rule).
 * A part that starts again keeps its own.
 */
export function applyChoice(
  input: CourseDatesInput,
  { kind, segment, options }: { kind: DateKind; segment: number; options: AlternativeDate[] },
  choice: AlternativeDate | null,
): CourseDatesInput {
  if (kind === "break_span") return withBreak(input, options, choice);
  if (!choice) return input;
  const second = input.second_segment;
  /** The second part after the first one's day changed from `before` to the chosen one. */
  const following = (before: string | null | undefined) =>
    second && !second.restart_numbering && choice.date !== before
      ? { ...second, first_week_number: null }
      : second;
  switch (kind) {
    case "first_class":
      return segment === 1 && second
        ? {
            ...input,
            second_segment: {
              ...second,
              first_class: choice.date,
              first_week_number: choice.first_week_number ?? second.first_week_number,
            },
          }
        : {
            ...input,
            first_class: choice.date,
            // The weeks counted with that first class, where the schedule's rows show them.
            first_week_number: choice.first_week_number ?? input.first_week_number,
            second_segment: following(input.first_class),
          };
    case "last_class":
      return segment === 1 && second
        ? { ...input, second_segment: { ...second, last_class: choice.date } }
        : { ...input, last_class: choice.date, second_segment: following(input.last_class) };
    case "exam_period":
      return { ...input, exams_end: choice.end ?? choice.date };
    case "final_exam":
      return { ...input, final_exam_on: choice.date, no_final_exam: false };
    default:
      return input;
  }
}

/**
 * The break one of `options` is, replaced by the chosen one. A break the calendar doesn't have yet
 * is added as the option says: the school's reading week, with a number if the schedule gives its
 * week one.
 */
function withBreak(
  input: CourseDatesInput,
  options: AlternativeDate[],
  choice: AlternativeDate | null,
): CourseDatesInput {
  const isOption = (b: CourseDatesInput["breaks"][number]) =>
    options.some((o) => o.date === b.start && (o.end ?? o.date) === b.end);
  const asked = input.breaks.find(isOption);
  const others = input.breaks.filter((b) => !isOption(b));
  const second = input.second_segment;
  /** With `breaks`: a second part after one that changed is counted again. */
  const having = (breaks: CourseDatesInput["breaks"], changed: (string | undefined)[]) => ({
    ...input,
    breaks,
    second_segment:
      second &&
      !second.restart_numbering &&
      changed.some((day) => day && day < (second.first_class ?? ""))
        ? { ...second, first_week_number: null }
        : second,
  });
  if (!choice) return having(others, [asked?.start]);
  const chosen = {
    kind: asked?.kind ?? ("reading_week" as const),
    numbered: choice.numbered ?? asked?.numbered ?? false,
    start: choice.date,
    end: choice.end ?? choice.date,
    label: choice.label || (asked?.label ?? null),
  };
  const breaks = [...others, chosen].sort((a, b) => a.start.localeCompare(b.start));
  const same = asked && asked.start === chosen.start && asked.end === chosen.end;
  return having(breaks, same ? [] : [asked?.start, chosen.start]);
}

/** A break as the dates form has it. */
type BreakDays = Pick<CourseDatesInput["breaks"][number], "start" | "end">;

/**
 * Whether two breaks both decide about one week (three of its weekdays or more are in each), or
 * are the same days: the facade refuses that. A holiday in a reading week is fine: it takes no
 * week out of the count.
 */
export function breaksClash(one: BreakDays, other: BreakDays): boolean {
  if (one.start === other.start && one.end === other.end) return true;
  const last = one.end < other.end ? one.end : other.end;
  let monday = mondayOf(one.start > other.start ? one.start : other.start);
  for (; monday <= last; monday = addDays(monday, 7)) {
    if (takesWeek(one, monday) && takesWeek(other, monday)) return true;
  }
  return false;
}

const BREAK_WEEKDAYS = 3;

function takesWeek({ start, end }: BreakDays, monday: string): boolean {
  const weekdays = [0, 1, 2, 3, 4].map((day) => addDays(monday, day));
  return weekdays.filter((day) => start <= day && day <= end).length >= BREAK_WEEKDAYS;
}
