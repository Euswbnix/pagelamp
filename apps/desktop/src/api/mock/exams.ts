import type { AcceptedCalendar, Course, ExamAhead, ExamAheadKind } from "../types";
import { addDays, daysBetween } from "./calendar";

/**
 * A course's row of exams ahead from its calendar in force, like `views::exams_ahead`: the final
 * exam day from today on; without one, the exam period until it ends, shown by its end alone
 * when the student's dates gave only that (it starts the day after the last class). `copied`:
 * the calendar is a copy of another course's, so its exam period may not be this course's.
 * (The mock doesn't know a course that was answered "no final exam".)
 */
export function examOf(
  course: Course,
  accepted: AcceptedCalendar | null,
  copied: boolean,
  today: string,
): ExamAhead | null {
  if (!accepted) return null;
  const { calendar } = accepted;
  const row = (kind: ExamAheadKind, starts_on: string, ends_on: string): ExamAhead => ({
    course_id: course.id,
    course_code: course.code ?? null,
    course_name: course.name,
    kind,
    starts_on,
    ends_on,
    days_left: Math.max(0, daysBetween(today, starts_on)),
    state: starts_on > today ? "upcoming" : starts_on === today ? "today" : "running",
    in_doubt: !!accepted.in_doubt || accepted.stale || (copied && kind !== "final_exam"),
  });
  if (calendar.final_exam_on) {
    const day = calendar.final_exam_on;
    return day >= today ? row("final_exam", day, day) : null;
  }
  const period = calendar.exam_period;
  if (!period || period.end < today) return null;
  const last = calendar.segments.at(-1)?.last_class;
  const guessed = last ? [addDays(last, 1), period.end].sort()[0] : null;
  if (accepted.origin === "user" && guessed === period.start) {
    return row("exams_end", period.end, period.end);
  }
  return row("exam_period", period.start, period.end);
}

/** Soonest first: days left, then final exam, exam period, end of exams, then code, name, id. */
export function byExamOrder(a: ExamAhead, b: ExamAhead): number {
  const kinds: ExamAheadKind[] = ["final_exam", "exam_period", "exams_end"];
  const text = (row: ExamAhead) => [row.course_code ?? "", row.course_name, row.course_id];
  if (a.days_left !== b.days_left) return a.days_left - b.days_left;
  if (a.kind !== b.kind) return kinds.indexOf(a.kind) - kinds.indexOf(b.kind);
  const [ta, tb] = [text(a), text(b)];
  for (let i = 0; i < ta.length; i++) {
    if (ta[i] !== tb[i]) return (ta[i] ?? "") < (tb[i] ?? "") ? -1 : 1;
  }
  return 0;
}
