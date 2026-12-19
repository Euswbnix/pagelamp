import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ev, resolution } from "@/api/mock/calendar";
import type { EvidenceItem, TermResolution } from "@/api/types";
import "@/i18n";
import { DatesUsed } from "./DatesUsed";

const reading = {
  kind: "reading_week" as const,
  span: { start: "2026-10-26", end: "2026-10-30" },
  numbered: false,
  label: "",
};
const fall = { first_class: "2026-09-08", last_class: "2026-12-08", first_week_number: 1 };
const winter = { first_class: "2027-01-11", last_class: "2027-04-12", first_week_number: 14 };

/** Each row of the list: its label, then its value with the notes below it. */
function rows(term: Partial<TermResolution>, evidence: EvidenceItem[]): Record<string, string> {
  const view = render(
    <DatesUsed
      term={resolution({ week_one_monday: "2026-09-07", breaks: [reading], ...term })}
      evidence={evidence}
    />,
  );
  const shown = Object.fromEntries(
    screen
      .getAllByRole("term")
      .map((label) => [
        label.textContent ?? "",
        [...(label.nextElementSibling?.childNodes ?? [])].map((n) => n.textContent).join(" | "),
      ]),
  );
  view.unmount();
  return shown;
}

describe("DatesUsed", () => {
  it("names the university's calendar for the dates Canvas doesn't give", () => {
    const shown = rows({ anchor: "lms_course_dates", teaching: [fall], exams_end: "2026-12-22" }, [
      ev("lms_course_dates", { start: "2026-09-08" }),
      ev("institution_calendar"),
    ]);
    expect(shown).toEqual({
      Source: "Canvas course dates",
      "Week 1": "Week of Sep 7, 2026",
      "First day of classes": "Sep 8, 2026",
      "Last day of classes": "Dec 8, 2026 | From the university's calendar",
      Breaks: "Reading week: Oct 26, 2026 – Oct 30, 2026 | From the university's calendar",
      "Exams end": "Dec 22, 2026 | From the university's calendar",
    });
  });

  it("leaves an end Canvas gives its own, and says what the calendar adds", () => {
    const evidence = [ev("lms_course_dates"), ev("institution_breaks")];
    const term = { anchor: "lms_course_dates" as const };
    expect(rows({ ...term, teaching: [fall] }, evidence)).toMatchObject({
      "Last day of classes": "Dec 8, 2026",
      Breaks: expect.stringMatching(/ \| From the university's calendar$/),
    });
    expect(rows({ ...term, teaching: [fall, winter] }, evidence)).toMatchObject({
      "Last day of classes": "Dec 8, 2026 | From the university's calendar",
      "Second part": "Jan 11, 2027 – Apr 12, 2027 | Start from the university's calendar",
    });
  });

  it("marks the student's own last day next to the university's dates", () => {
    const term = { anchor: "institution_calendar" as const };
    const calendar = ev("institution_calendar");
    expect(rows({ ...term, teaching: [fall] }, [calendar, ev("student_end_used")])).toMatchObject({
      "Last day of classes": "Dec 8, 2026 | Set by you",
    });
    expect(
      rows({ ...term, teaching: [fall, winter] }, [calendar, ev("student_end_used")]),
    ).toMatchObject({
      "Last day of classes": "Dec 8, 2026",
      "Second part": "Jan 11, 2027 – Apr 12, 2027 | End set by you",
    });
    // Only the first half's end is the student's: the course goes on in January.
    expect(
      rows({ ...term, teaching: [fall, winter] }, [
        calendar,
        ev("first_half_end", { end: "2026-12-08" }),
      ]),
    ).toMatchObject({
      "Last day of classes": "Dec 8, 2026 | Set by you",
      "Second part": "Jan 11, 2027 – Apr 12, 2027",
    });
  });

  it("names the source of an end that the student's dates don't have", () => {
    const term = { anchor: "student_confirmed" as const, anchor_origin: "user" as const };
    const from = (source: string) => ev("last_class_from", { end: "2026-12-08", source });
    expect(
      rows({ ...term, teaching: [fall], breaks: [] }, [ev("student_dates"), from("lms_term")]),
    ).toMatchObject({ "Last day of classes": "Dec 8, 2026 | From the Canvas term dates" });
    // The exams are the university's, also where no break lies in these dates.
    const exams = { teaching: [fall], breaks: [], exams_end: "2026-12-22" };
    expect(rows({ ...term, ...exams }, [ev("student_dates"), from("lms_term")])).toMatchObject({
      "Exams end": "Dec 22, 2026 | From the university's calendar",
    });
    expect(
      rows({ ...term, teaching: [fall, winter] }, [
        ev("student_dates"),
        from("lms_term"),
        ev("institution_breaks"),
      ]),
    ).toMatchObject({
      "Second part":
        "Jan 11, 2027 – Apr 12, 2027 | Start from the university's calendar | End from the Canvas term dates",
    });
    expect(
      rows({ ...term, teaching: [fall] }, [
        ev("student_dates"),
        from("institution_calendar"),
        ev("institution_breaks"),
      ]),
    ).toMatchObject({
      "Last day of classes": "Dec 8, 2026 | From the university's calendar",
      Breaks: expect.stringMatching(/ \| From the university's calendar$/),
    });
    // A start in the winter break counts from January's first class.
    expect(
      rows({ ...term, teaching: [winter] }, [
        ev("student_dates"),
        ev("start_in_break", { start: "2027-01-04", date: "2027-01-11" }),
      ]),
    ).toMatchObject({ "First day of classes": "Jan 11, 2027 | From the university's calendar" });
  });

  it("says nothing of the university for the exams of a calendar the student accepted", () => {
    const term = { anchor: "student_confirmed" as const, anchor_origin: "scan" as const };
    expect(
      rows({ ...term, teaching: [fall], exams_end: "2026-12-18" }, [ev("student_dates")]),
    ).toMatchObject({ "Exams end": "Dec 18, 2026" });
  });

  it("says when the last day is only that of the session's months", () => {
    const may = { first_class: "2026-05-11", last_class: "2026-06-30", first_week_number: 1 };
    const unused = ev("end_not_used", {
      source: "lms_term",
      end: "2026-08-28",
      until: "2026-06-30",
      reason: "end_outside_session_window",
    });
    const note = "Jun 30, 2026 | The end of the session's months. The real last day isn't known.";
    const rest = { teaching: [may], breaks: [] };
    expect(
      rows({ ...rest, anchor: "lms_term" }, [
        ev("lms_term_dates", { start: "2026-05-11" }),
        unused,
      ]),
    ).toMatchObject({ "Last day of classes": note });
    const own = { ...rest, anchor: "student_confirmed" as const, anchor_origin: "user" as const };
    expect(rows(own, [ev("student_dates", { start: "2026-05-11" }), unused])).toMatchObject({
      "Last day of classes": note,
    });
    // The student's own last day is one.
    expect(
      rows(own, [ev("student_dates", { start: "2026-05-11", end: "2026-06-30" }), unused]),
    ).toMatchObject({ "Last day of classes": "Jun 30, 2026" });
  });

  it("shows the student's last day when it is the only date", () => {
    const only = { week_one_monday: null, breaks: [], teaching: [], student_end: "2026-12-11" };
    expect(rows({ ...only, anchor: "none" }, [ev("student_dates", { end: "2026-12-11" })])).toEqual(
      { "Last day of classes": "Dec 11, 2026 | Set by you" },
    );
  });

  it("adds no note to dates of one source", () => {
    const shown = rows({ anchor: "institution_calendar", teaching: [fall] }, [
      ev("institution_calendar"),
    ]);
    expect(Object.values(shown).join()).not.toContain("From the university's calendar");
  });
});
