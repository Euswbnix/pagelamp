import type {
  CalendarExport,
  CalendarExportOptions,
  Deadline,
  ExamAhead,
  StudyPlanItem,
} from "../types";

/** The words the facade adds to a calendar file (calendar_export.rs). */
const WORDS = {
  en: {
    final_exam: "Final exam",
    exam_period: "Exam period",
    exams_end: "End of exams",
    minutes: "min",
  },
  "zh-CN": {
    final_exam: "期末考试",
    exam_period: "考试周",
    exams_end: "考试结束",
    minutes: "分钟",
  },
} as const;

/** What goes into the mock's calendar file: rows as the facade chooses them. */
export interface ExportRows {
  /** The deadlines from today on (classes and other entries already left out). */
  deadlines: Deadline[];
  /** The ids of the calendar feeds: their deadlines are in the student's calendar already. */
  feedSources: Set<string>;
  exams: ExamAhead[];
  /** The newest plan's tasks from today on, without hidden or removed courses', with the code. */
  tasks: { item: StudyPlanItem; code: string | null }[];
}

/**
 * The facade's calendar file, as far as the mock goes: the same rows and counts and the same
 * titles, each event with its SUMMARY only (no times, links or UIDs).
 */
export function calendarExportOf(rows: ExportRows, options: CalendarExportOptions): CalendarExport {
  const words = options.locale?.toLowerCase() === "zh-cn" ? WORDS["zh-CN"] : WORDS.en;
  const includeDone = options.include_done ?? false;
  const summaries: string[] = [];
  let deadlines = 0;
  let feedLeftOut = 0;
  if (options.deadlines ?? true) {
    for (const d of rows.deadlines) {
      if (d.done && !includeDone) continue;
      // (One with no time to put it at isn't an event.)
      if (!d.due_at && !d.starts_at) continue;
      if (rows.feedSources.has(d.source_id) && !(options.include_feed_entries ?? false)) {
        feedLeftOut += 1;
        continue;
      }
      summaries.push(summary(given(d.course_code) ?? given(d.course_name), d.title));
      deadlines += 1;
    }
  }
  let exams = 0;
  if (options.exams ?? true) {
    for (const exam of rows.exams) {
      summaries.push(summary(given(exam.course_code) ?? given(exam.course_name), words[exam.kind]));
      exams += 1;
    }
  }
  let planTasks = 0;
  if (options.plan_tasks ?? true) {
    for (const { item, code } of rows.tasks) {
      if (item.done && !includeDone) continue;
      const what = item.minutes ? `${item.title} (${item.minutes} ${words.minutes})` : item.title;
      summaries.push(summary(given(code), what));
      planTasks += 1;
    }
  }
  const events = summaries.flatMap((s) => ["BEGIN:VEVENT", `SUMMARY:${text(s)}`, "END:VEVENT"]);
  const lines = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//PageLamp//PageLamp mock//EN",
    ...events,
    "END:VCALENDAR",
  ];
  return {
    ics: lines.map((line) => `${line}\r\n`).join(""),
    deadlines,
    exams,
    plan_tasks: planTasks,
    feed_deadlines_left_out: feedLeftOut,
  };
}

function summary(course: string | null, what: string): string {
  return course ? `${course}: ${what}` : what;
}

/** The words, unless they are blank. */
function given(words: string | null | undefined): string | null {
  return words?.trim() || null;
}

/** An iCalendar TEXT value: line ends as `\n`, a tab as a space, other control characters dropped. */
function text(value: string): string {
  return (
    value
      .replace(/\r\n?/g, "\n")
      .replace(/\t/g, " ")
      // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it drops
      .replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/g, "")
      .replace(/[\\;,]/g, (c) => `\\${c}`)
      .replace(/\n/g, "\\n")
  );
}
