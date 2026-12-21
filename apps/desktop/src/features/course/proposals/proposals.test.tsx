import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import type {
  CalendarCandidate,
  CalendarChange,
  CalendarProposal,
  NotShown,
  ProposedDate,
  SourceSyncResult,
} from "@/api/types";
import { createQueryClient } from "@/app/Providers";
import { brand } from "@/brand";
import { addDays } from "@/features/courses/lib/plan";
import { calendarToInput } from "@/lib/calendarInput";
import { formatIsoDate } from "@/lib/format";
import { DEMO310, openCourse } from "../testing";

// Courses of the "proposals" mock scenario (src/api/mock/proposals.ts).
const FITTED = "canvas:canvas.demo.test/course/332"; // AI proposal: alternatives + a conflict
const UNLABELLED = "canvas:canvas.demo.test/course/240"; // scan proposal
const LEGACY = "canvas:canvas.demo.test/course/205"; // stale accepted calendar
const OUTDATED = "folder:demo-courses/course/PHS170"; // AI proposal, words gone from the outline

beforeEach(() => {
  toast.dismiss();
});

/** The scenario's api, with what `change` makes of every proposal. */
function apiWith(change: (proposal: CalendarProposal) => CalendarProposal | CalendarProposal[]) {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
  const real = api.courseCalendar.bind(api);
  vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
    const view = await real(id);
    return { ...view, proposals: view.proposals.flatMap(change) };
  });
  return api;
}

async function openProposals(courseId: string, api?: PageLampApi) {
  const result = await openCourse(courseId, { query: "tab=timeline", scenario: "proposals", api });
  const section = await screen.findByRole("region", { name: "Proposed dates" });
  return { ...result, section };
}

/** What a screen reader says of a choice: its label's parts, a word apart. */
const nameOf = (radio: HTMLElement) => {
  const label = document.querySelector(`label[for="${CSS.escape(radio.id)}"]`);
  return [...(label?.childNodes ?? [])].map((part) => part.textContent?.trim()).join(" ");
};

describe("calendar proposal cards", () => {
  it("shows a scan proposal with its quotes and what accepting changes, and accepts it", async () => {
    const { user, api, section } = await openProposals(UNLABELLED);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const card = within(section).getByRole("article", {
      name: "Dates found in the course's materials",
    });
    const c = within(card);
    expect(c.getByText(/^Found by PageLamp without AI\./)).toBeInTheDocument();
    expect(c.getByText("First day of classes")).toBeInTheDocument();
    // The material's own words, with where they come from.
    expect(c.getByText(/^“Classes begin Tuesday, /)).toBeInTheDocument();
    expect(c.getAllByText("Course information, p. 1").length).toBeGreaterThan(0);
    expect(c.getByText("Today will be: Week 4")).toBeInTheDocument();
    expect(c.getByText("Today's week: Week unknown → Week 4")).toBeInTheDocument();

    await user.click(c.getByRole("button", { name: "Accept" }));
    expect(accept).toHaveBeenCalledWith(expect.any(Number), null);
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "Proposed dates" })).toBeNull(),
    );
    // The section went with its last proposal; focus continues on the card below.
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "Where this course is" })).toHaveFocus(),
    );
    expect(
      screen.getByText("Found in the syllabus by PageLamp, confirmed by you"),
    ).toBeInTheDocument();
  });

  it("says in a line that accepting moves an exam, adds one, or takes one away", async () => {
    const day = (iso: string) => formatIsoDate(iso, "en");
    const change = (code: CalendarChange["code"], params: Record<string, string>) => ({
      code,
      params: Object.entries(params).map(([key, value]) => ({ key, value })),
    });
    const changes = [
      change("final_exam_moved", { from: "2026-12-15", to: "2026-12-17" }),
      change("final_exam_removed", { from: "2026-12-15" }),
      change("final_exam_added", { to: "2026-12-17" }),
      change("exams_removed", { start: "2026-12-10", end: "2026-12-22" }),
    ];
    const api = apiWith((proposal) => ({ ...proposal, changes }));
    const { section } = await openProposals(UNLABELLED, api);
    const c = within(section);
    const lines = [
      `Final exam: ${day("2026-12-15")} → ${day("2026-12-17")}`,
      `Final exam removed: ${day("2026-12-15")}`,
      `Final exam added: ${day("2026-12-17")}`,
      `Exam period removed: ${day("2026-12-10")} – ${day("2026-12-22")}`,
    ];
    for (const line of lines) expect(c.getByText(line)).toBeInTheDocument();
  });

  it("takes away a card that was decided elsewhere, and says so", async () => {
    const { user, api, section } = await openProposals(UNLABELLED);
    const view = await api.courseCalendar(UNLABELLED);
    // As from the command line, while the page shows the card.
    for (const { id } of view.proposals) await api.dismissCalendarProposal(id);
    await user.click(within(section).getByRole("button", { name: "Accept" }));
    expect(await screen.findByText("We couldn't find that.")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "Proposed dates" })).toBeNull(),
    );
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "Where this course is" })).toHaveFocus(),
    );
  });

  /** The proposal's form with another first day typed in; then the proposal is dismissed. */
  async function editDecided() {
    const opened = await openProposals(UNLABELLED);
    const { user, api, section } = opened;
    await user.click(within(section).getByRole("button", { name: "Edit…" }));
    const form = within(section).getByRole("form", { name: "Edit the proposed dates" });
    const first = within(form).getByLabelText("First day of classes") as HTMLInputElement;
    const typed = addDays(first.value, 1);
    await user.clear(first);
    await user.type(first, typed);
    // As from the command line, while the student types.
    for (const { id } of (await api.courseCalendar(UNLABELLED)).proposals) {
      await api.dismissCalendarProposal(id);
    }
    return { ...opened, form, first, typed };
  }

  it("keeps the dates typed in a form whose proposal was decided elsewhere, and saves them", async () => {
    const { user, api, form, first, typed } = await editDecided();
    await user.click(within(form).getByRole("button", { name: "Accept these dates" }));
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    const { accepted } = await api.courseCalendar(UNLABELLED);
    expect(accepted?.origin).toBe("user");
    expect(accepted?.calendar.segments[0]?.first_class).toBe(typed);
    await waitFor(() => expect(first).not.toBeInTheDocument());
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "Where this course is" })).toHaveFocus(),
    );
  });

  it("keeps that form when the student comes back to the window, until it is closed", async () => {
    const { user, queryClient, form, first, typed } = await editDecided();
    act(() => void window.dispatchEvent(new Event("focus")));
    await act(() => queryClient.invalidateQueries());
    expect(first).toHaveValue(typed);
    expect(first).toHaveFocus();
    await user.click(within(form).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("region", { name: "Proposed dates" })).toBeNull();
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "Where this course is" })).toHaveFocus(),
    );
  });

  it("keeps chosen and typed dates in the form when a sync takes their question away", async () => {
    let synced = false;
    const api = apiWith((p) => {
      if (!synced) return p;
      const now = { ...p, conflicts: [] };
      return [now, { ...now, id: 9001, origin: "scan", ai_label: null }];
    });
    const { user, queryClient, section } = await openProposals(FITTED, api);
    const exams = () => within(section).queryByRole("radiogroup", { name: /^Exam period: / });
    const chosen = within(exams() as HTMLElement).getAllByRole("radio")[1] as HTMLElement;
    await user.click(chosen);
    const [proposal] = (await api.courseCalendar(FITTED)).proposals;
    const ends = proposal?.conflicts[0]?.options[1]?.end as string;
    expect(ends).not.toBe(proposal?.calendar.exam_period?.end);

    await user.click(within(section).getByRole("button", { name: "Edit…" }));
    const form = within(within(section).getByRole("form", { name: "Edit the proposed dates" }));
    const first = form.getByLabelText("First day of classes") as HTMLInputElement;
    const typed = addDays(first.value, 1);
    await user.clear(first);
    await user.type(first, typed);

    synced = true;
    await act(() => queryClient.invalidateQueries());
    // Its scan found dates too: the page shows what is stored now.
    await within(section).findByRole("article", { name: "Dates found in the course's materials" });
    expect(first).toHaveValue(typed);
    expect(form.getByLabelText("End of exams (optional)")).toHaveValue(ends);
    // Once the form is closed, the card is what is stored now.
    await user.click(form.getByRole("button", { name: "Cancel" }));
    expect(exams()).toBeNull();
  });

  it("asks once about a date that the materials and Canvas disagree about", async () => {
    let settled = false;
    let days: string[] = [];
    const api = apiWith((p) => {
      const [first] = p.dates;
      if (first?.kind !== "first_class") return p;
      const own = { date: first.date, label: first.label, evidence: first.evidence };
      const later = { ...own, date: addDays(first.date, 7), first_week_number: 2 };
      const canvas = { date: addDays(first.date, -7), label: "", evidence: [] };
      days = [own.date, later.date, canvas.date];
      const at = { kind: "first_class" as const, segment: 0 };
      return {
        ...p,
        dates: [{ ...first, alternatives: [later] }, ...p.dates.slice(1)],
        conflicts: settled
          ? []
          : [
              { ...at, code: "disagrees_with_lms_dates", options: [own, canvas] },
              { ...at, code: "disagrees_with_class_event", options: [own, later] },
            ],
      };
    });
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const { user, queryClient, section } = await openProposals(FITTED, api);
    const question = () => within(section).getByRole("radiogroup");
    expect(question()).toHaveAccessibleName(
      "First day of classes: This disagrees with the Canvas course dates. This disagrees with the class times in your calendar. The materials give different dates for this. Which is right?",
    );
    const radios = () => within(question()).getAllByRole("radio");
    expect(radios()).toHaveLength(days.length);
    // One of the reasons has no default, so the question has none.
    for (const radio of radios()) expect(radio).not.toBeChecked();
    expect(within(section).getByRole("button", { name: "Accept" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );

    await user.click(radios()[1] as HTMLElement);
    // The answer is about the date: it stays when the materials are all that still disagree.
    settled = true;
    await act(() => queryClient.invalidateQueries());
    await waitFor(() =>
      expect(question()).toHaveAccessibleName(
        /^First day of classes: The materials give different/,
      ),
    );
    expect(radios()).toHaveLength(2);
    expect(radios()[1]).toBeChecked();
    await user.click(within(section).getByRole("button", { name: "Accept with my choices" }));
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    expect(accept.mock.calls[0]?.[1]).toMatchObject({ first_class: days[1], first_week_number: 2 });
  });

  it("says beside each date what gives it", async () => {
    const day = (iso: string) => formatIsoDate(iso, "en");
    let names: string[][] = [];
    const api = apiWith((p) => {
      const [first] = p.dates;
      const reading = p.dates.find((d) => d.kind === "break_span");
      const read = first?.alternatives[0];
      if (!first || !reading?.end || !read) return p;
      const own = { date: first.date, label: first.label, evidence: first.evidence };
      const bare = (date: string, end?: string) => ({ date, end, label: "", evidence: [] });
      const notes = bare(addDays(first.date, 14));
      const canvas = bare(addDays(first.date, -14));
      const at = { kind: "first_class" as const, segment: 0 };
      const [start, end] = [reading.date, reading.end];
      const school = [addDays(start, 7), addDays(end, 7)] as const;
      names = [
        [
          `${day(own.date)} — from Course outline`,
          `${day(read.date)} — from Lecture schedule and the class times in your calendar`,
          `${day(notes.date)} — from the week numbers in the professor's materials`,
          `${day(canvas.date)} — from the Canvas course dates`,
        ],
        [
          `${day(start)} – ${day(end)} — from the dates PageLamp worked out`,
          `${day(school[0])} – ${day(school[1])} — from the university's calendar`,
          "No break then",
        ],
      ];
      return {
        ...p,
        dates: [{ ...first, alternatives: [read] }, ...p.dates.slice(1)],
        conflicts: [
          { ...at, code: "disagrees_with_notes", options: [own, notes] },
          { ...at, code: "disagrees_with_lms_dates", options: [own, canvas] },
          { ...at, code: "disagrees_with_class_event", options: [own, bare(read.date)] },
          {
            code: "differs_from_institution_calendar",
            kind: "break_span",
            segment: 0,
            options: [bare(start, end), bare(...school)],
          },
        ],
      };
    });
    const { section } = await openProposals(FITTED, api);
    const questions = within(section).getAllByRole("radiogroup");
    expect(questions).toHaveLength(names.length);
    for (const [i, question] of questions.entries()) {
      const radios = within(question).getAllByRole("radio");
      expect(radios).toHaveLength(names[i]?.length ?? 0);
      for (const [j, radio] of radios.entries()) {
        expect(radio).toHaveAccessibleName(names[i]?.[j]);
      }
    }
  });

  it("asks again when a conflict brings a date the student hasn't seen", async () => {
    let synced = false;
    const api = apiWith((p) => {
      const [first] = p.dates;
      const [exams] = p.conflicts;
      const [own] = exams?.options ?? [];
      if (!synced || !first || !exams || !own?.end) return p;
      const later = { ...own, end: addDays(own.end, 3) };
      const other = { date: addDays(first.date, 1), label: "", evidence: [] };
      return {
        ...p,
        dates: [{ ...first, alternatives: [...first.alternatives, other] }, ...p.dates.slice(1)],
        conflicts: [{ ...exams, options: [own, later] }],
      };
    });
    const { user, queryClient, section } = await openProposals(FITTED, api);
    const radios = (name: RegExp) =>
      within(within(section).getByRole("radiogroup", { name })).getAllByRole("radio");
    const [EXAMS, FIRST] = [/^Exam period: /, /^First day of classes: /];
    await user.click(radios(EXAMS)[0] as HTMLElement);
    await user.click(radios(FIRST)[1] as HTMLElement);
    const accept = within(section).getByRole("button", { name: "Accept with my choices" });
    await waitFor(() => expect(accept).not.toHaveAttribute("aria-disabled"));

    synced = true;
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(radios(FIRST)).toHaveLength(4));
    for (const radio of radios(EXAMS)) expect(radio).not.toBeChecked();
    expect(accept).toHaveAttribute("aria-disabled", "true");
    expect(accept).toHaveAccessibleDescription("Choose a date for each question above first.");
    // Another reading of a date that has a default takes no choice away.
    expect(radios(FIRST)[1]).toBeChecked();
    await user.click(radios(EXAMS)[0] as HTMLElement);
    await waitFor(() => expect(accept).not.toHaveAttribute("aria-disabled"));
  });

  // A note that moves a date names both days, and which of them is the new one is easily misread.
  it("chooses nothing beforehand when the day in force is one of the others", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    /** The day in force: the proposal's own, the other one, or a third. */
    let inForce = 1;
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const { accepted } = await real(LEGACY);
      const [proposal] = view.proposals;
      const first = proposal?.dates.find((d) => d.kind === "first_class");
      if (!accepted || !proposal || !first) return view;
      const days = [first.date, first.alternatives[0]?.date, addDays(first.date, 21)];
      const [segment, ...rest] = proposal.calendar.segments;
      const segments = [{ ...segment, first_class: days[inForce] }, ...rest];
      return {
        ...view,
        accepted: { ...accepted, calendar: { ...proposal.calendar, segments } },
        proposals: [{ ...proposal, conflicts: [] }],
      } as typeof view;
    });
    const { user, queryClient, section } = await openProposals(FITTED, api);
    const radios = () =>
      within(
        within(section).getByRole("radiogroup", { name: /^First day of classes: / }),
      ).getAllByRole("radio");
    const button = () => within(section).getByRole("button", { name: /^Accept/ });
    const marked = () => radios().map((radio) => / Same as your dates now$/.test(nameOf(radio)));
    for (const radio of radios()) expect(radio).not.toBeChecked();
    expect(marked()).toEqual([false, true, false]);
    expect(button()).toHaveAttribute("aria-disabled", "true");
    expect(button()).toHaveAccessibleDescription("Choose a date for each question above first.");

    // The proposal's own day, or one that is neither: nothing to mix up.
    for (const other of [0, 2]) {
      inForce = other;
      await act(() => queryClient.invalidateQueries());
      await waitFor(() => expect(radios()[0]).toBeChecked());
      expect(marked()).toEqual([other === 0, false, false]);
      expect(button()).not.toHaveAttribute("aria-disabled");
    }

    inForce = 1;
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(radios()[0]).not.toBeChecked());
    // The proposal's day can be the right one: choosing it is what accepts it.
    await user.click(radios()[0] as HTMLElement);
    await waitFor(() => expect(button()).not.toHaveAttribute("aria-disabled"));
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const own = (await api.courseCalendar(FITTED)).proposals[0]?.calendar.segments[0]?.first_class;
    await user.click(button());
    expect(accept.mock.calls[0]?.[1]?.first_class).toBe(own);
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
  });

  it("shows that only the first day of the exams differs, and asks nothing about it", async () => {
    let own = "";
    const api = apiWith((p) => {
      const exams = p.dates.find((d) => d.kind === "exam_period");
      if (!exams) return p;
      own = exams.date;
      const quote = { material_id: "page", title: "Exam page", quote: "Exams", derived: false };
      const later = { ...exams, date: addDays(own, 2), evidence: [quote] };
      const dates = p.dates.map((d) => (d === exams ? { ...d, alternatives: [later] } : d));
      return { ...p, passing: false, dates };
    });
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const { user, section } = await openProposals(UNLABELLED, api);
    const c = within(section);
    const day = (iso: string) => formatIsoDate(iso, "en");
    const notice = c.getByText(/^Exam period: The materials give different first days for this/);
    expect(notice).toHaveTextContent(`and PageLamp saves ${day(own)}. Compare them`);
    expect(notice).toHaveTextContent(new RegExp(`${day(own)} – .* — from Course information`));
    expect(notice).toHaveTextContent(new RegExp(`${day(addDays(own, 2))} – .* — from Exam page`));
    // The period is saved, so it stays in the list of dates.
    const dates = within(c.getByRole("region", { name: "Dates and where they come from" }));
    expect(dates.getByText("Exam period")).toBeInTheDocument();
    expect(c.queryByRole("radiogroup")).toBeNull();
    await user.click(c.getByRole("button", { name: "Accept" }));
    expect(accept).toHaveBeenCalledWith(expect.any(Number), null);
    expect((await api.courseCalendar(UNLABELLED)).accepted?.calendar.exam_period?.start).toBe(own);
  });

  describe("with two days for the final exam", () => {
    const NOTE = "Final exam: it moves to the week after";

    /** The outline's day and an announcement's, which is the proposal's own; and a break to ask about. */
    async function openExam() {
      let days: string[] = [];
      const api = apiWith((p) => {
        const last = p.calendar.segments[0]?.last_class ?? "";
        days = [addDays(last, 5), addDays(last, 7)];
        const quoted = (date = "", title: string, quote: string) => ({
          date,
          label: "Final exam",
          evidence: [{ material_id: title, title, quote, derived: false }],
        });
        const exam: ProposedDate = {
          ...quoted(days[0], "Course outline", "The final exam is at the end of term."),
          kind: "final_exam",
          segment: 0,
          alternatives: [quoted(days[1], "Exam moved", NOTE)],
        };
        const off = p.dates.filter((d) => d.kind === "break_span");
        const conflicts = [
          { code: "inconsistent" as const, kind: "break_span" as const, segment: 0, options: off },
        ];
        const calendar = { ...p.calendar, final_exam_on: days[1] };
        return { ...p, passing: false, calendar, dates: [...p.dates, exam], conflicts };
      });
      const page = await openProposals(UNLABELLED, api);
      return { ...page, c: within(page.section), days: days as [string, string] };
    }

    it("lets the student choose, with nothing chosen beforehand, and saves that day", async () => {
      const { user, api, c, days } = await openExam();
      const accept = vi.spyOn(api, "acceptCalendarProposal");
      const question = within(c.getByRole("radiogroup", { name: /^Final exam: / }));
      const radios = question.getAllByRole("radio");
      expect(radios).toHaveLength(2);
      for (const radio of radios) expect(radio).not.toBeChecked();
      const day = (iso: string) => formatIsoDate(iso, "en");
      expect(question.getByText(`${day(days[0])} — from Course outline`)).toBeInTheDocument();
      expect(question.getByText(`${day(days[1])} — from Exam moved`)).toBeInTheDocument();
      expect(question.getByText(`“${NOTE}”`)).toBeInTheDocument();
      // No day is listed as the course's while the question is open.
      const dates = within(c.getByRole("region", { name: "Dates and where they come from" }));
      expect(dates.getByText("Exam period")).toBeInTheDocument();
      expect(dates.queryByText("Final exam")).toBeNull();
      const button = c.getByRole("button", { name: /^Accept/ });
      expect(button).toHaveAttribute("aria-disabled", "true");
      expect(button).toHaveAccessibleDescription("Choose a date for each question above first.");
      // The other answer says nothing about the exam.
      const preview = vi.spyOn(api, "previewCalendarProposal");
      await user.click(c.getByRole("radio", { name: "No break then" }));
      await waitFor(() =>
        expect(preview).toHaveBeenLastCalledWith(
          expect.any(Number),
          expect.objectContaining({ breaks: [], final_exam_on: null, no_final_exam: false }),
        ),
      );
      await user.click(button);
      expect(accept).not.toHaveBeenCalled();

      await user.click(radios[1] as HTMLElement);
      await waitFor(() => expect(button).not.toHaveAttribute("aria-disabled"));
      await user.click(button);
      expect(accept).toHaveBeenCalledWith(
        expect.any(Number),
        expect.objectContaining({ breaks: [], final_exam_on: days[1], no_final_exam: false }),
      );
      const { accepted } = await api.courseCalendar(UNLABELLED);
      expect(accepted?.calendar.final_exam_on).toBe(days[1]);
    });

    it("asks for the day in the form too, until the student chose", async () => {
      const { user, api, c, days } = await openExam();
      const save = vi.spyOn(api, "saveProposalDates");
      const day = (iso: string) => formatIsoDate(iso, "en");
      const hint = `The materials give ${day(days[0])}, ${day(days[1])}. Set the right one.`;
      const openForm = async () => {
        await user.click(c.getByRole("button", { name: "Edit…" }));
        return within(c.getByRole("form", { name: "Edit the proposed dates" }));
      };
      const form = await openForm();
      const field = form.getByLabelText("Final exam");
      expect(field).toHaveValue("");
      expect(field).toHaveAccessibleDescription(hint);
      await user.click(form.getByRole("button", { name: "Accept these dates" }));
      expect(save).not.toHaveBeenCalled();
      expect(field).toHaveFocus();
      expect(field).toBeInvalid();
      expect(field).toHaveAccessibleDescription(
        `${hint} Set the day of the final exam: the materials give more than one.`,
      );
      await user.click(form.getByRole("button", { name: "Cancel" }));

      await user.click(c.getByRole("radio", { name: new RegExp(`^${day(days[1])}`) }));
      const again = await openForm();
      expect(again.getByLabelText("Final exam (optional)")).toHaveValue(days[1]);
      expect(again.queryByText(hint)).toBeNull();
      await user.click(again.getByRole("button", { name: "Accept these dates" }));
      expect(save).toHaveBeenCalledWith(
        expect.any(Number),
        expect.objectContaining({ final_exam_on: days[1] }),
      );
    });
  });

  it("keeps the final exam of a proposal in its form, and saves none when it is cleared", async () => {
    let on = "";
    const api = apiWith((p) => {
      on = addDays(p.calendar.segments[0]?.last_class ?? "", 5);
      return { ...p, calendar: { ...p.calendar, final_exam_on: on } };
    });
    const save = vi.spyOn(api, "saveProposalDates");
    const { user, section } = await openProposals(UNLABELLED, api);
    await user.click(within(section).getByRole("button", { name: "Edit…" }));
    const form = within(within(section).getByRole("form", { name: "Edit the proposed dates" }));
    const field = form.getByLabelText("Final exam (optional)");
    expect(field).toHaveValue(on);
    const first = form.getByLabelText<HTMLInputElement>("First day of classes").value;
    const button = form.getByRole("button", { name: "Accept these dates" });
    await user.clear(field);
    await user.type(field, addDays(first, -1));
    await user.click(button);
    expect(form.getByText(/^These dates are out of order\./)).toBeInTheDocument();
    expect(save).not.toHaveBeenCalled();
    await user.clear(field);
    await user.click(button);
    expect(save).toHaveBeenCalledWith(
      expect.any(Number),
      expect.objectContaining({ final_exam_on: null, no_final_exam: true }),
    );
  });

  it("quotes the announcement that says there is no final exam", async () => {
    const quote = "There is no final exam in this course.";
    const evidence = { material_id: "note", title: "No final exam", quote, derived: false };
    const api = apiWith((p) => ({ ...p, passing: false, no_final_exam: [evidence] }));
    const { section } = await openProposals(UNLABELLED, api);
    const said = within(section).getByText(
      "An announcement says that this course has no final exam.",
    );
    expect(said.closest("[role=status]")).toHaveTextContent(`“${quote}”`);
    expect(within(section).getByRole("button", { name: "Accept" })).toBeEnabled();
  });

  it("says which materials lost the words of a proposal, which can be accepted all the same", async () => {
    const { user, api, section } = await openProposals(OUTDATED);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const c = within(section);
    const compare = c.getByText("Compare these dates with your outline before you use them:");
    expect(within(compare.parentElement as HTMLElement).getByRole("listitem")).toHaveTextContent(
      /^Some quoted words can't be found in Course outline \(revised\) any more, so these dates may be out of date\.$/,
    );
    // Nothing says that all is shown.
    expect(c.queryByText("Dates found. Compare them with your outline.")).toBeNull();
    await user.click(c.getByRole("button", { name: "Accept" }));
    expect(accept).toHaveBeenCalledWith(expect.any(Number), null);
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    expect(await screen.findByText("The syllabus has changed")).toBeInTheDocument();
  });

  it("asks the student to settle conflicts, then accepts with their choices", async () => {
    const { user, api, section } = await openProposals(FITTED);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const card = within(section).getByRole("article", {
      name: "Dates read from the syllabus by AI",
    });
    const c = within(card);
    expect(
      c.getByText(/^AI-generated · Demo AI \(API key\) · demo-model-1 · /),
    ).toBeInTheDocument();
    expect(
      c.getByText("3 dates were left out because they couldn't be checked against the materials:"),
    ).toBeInTheDocument();

    // The conflict has no default: Accept waits for a choice.
    const acceptButton = c.getByRole("button", { name: "Accept" });
    expect(acceptButton).toHaveAttribute("aria-disabled", "true");
    expect(c.getByText("Choose a date for each question above first.")).toBeInTheDocument();

    // An option from PageLamp's own evidence says so instead of quoting a material.
    expect(c.getByText(/ — from the dates PageLamp worked out$/)).toBeInTheDocument();

    const firstClass = c.getByRole("radiogroup", {
      name: /^First day of classes: The materials give different dates/,
    });
    await user.click(within(firstClass).getAllByRole("radio")[1] as HTMLElement);
    const exams = c.getByRole("radiogroup", {
      name: /^Exam period: These dates don't fit together/,
    });
    await user.click(within(exams).getAllByRole("radio")[1] as HTMLElement);

    await user.click(c.getByRole("button", { name: "Accept with my choices" }));
    const [id, edits] = accept.mock.calls[0] ?? [];
    expect(id).toEqual(expect.any(Number));
    const proposal = (await api.courseCalendar(FITTED)).accepted;
    expect(edits?.first_class).toBe(proposal?.dates[0]?.alternatives[0]?.date);
    expect(edits?.exams_end).not.toBeNull();
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
  });

  it("lists what the outline doesn't show, and is accepted with one click all the same", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const { not_shown } = (await real(FITTED)).proposals[0] ?? {};
      const proposals = view.proposals.map((p) => ({ ...p, passing: false, not_shown }));
      return { ...view, proposals };
    });
    const { user, section } = await openProposals(UNLABELLED, api);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const c = within(within(section).getByRole("article"));
    const compare = c.getByText("Compare these dates with your outline before you use them:");
    const lines = within(compare.parentElement as HTMLElement).getAllByRole("listitem");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent(
      /^The outline doesn't show which week number follows the break of .* – .*\. These dates go on with week 7\.$/,
    );
    // Places of one kind are one line, with the words of each.
    expect(lines[1]).toHaveTextContent(
      /^The outline names days off that PageLamp couldn't match with these dates\..*field trip.*The lab is closed/,
    );
    expect(c.getByText(/the weeks count as an estimate until you save the dates/)).toBeVisible();
    expect(c.queryByRole("radiogroup")).toBeNull();
    await user.click(c.getByRole("button", { name: "Accept" }));
    expect(accept).toHaveBeenCalledWith(expect.any(Number), null);
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
  });

  it("says what speaks against the university's reading week, and which week comes too late", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const place = { segment: 0, evidence: [] };
      const not_shown: NotShown[] = [
        { ...place, code: "class_in_reading_week", date: "2026-10-28" },
        { ...place, code: "week_does_not_fit", week: 13 },
        { ...place, code: "week_does_not_fit", week: 9, date: "2026-11-04" },
      ];
      const proposals = view.proposals.map((p) => ({ ...p, passing: false, not_shown }));
      return { ...view, proposals };
    });
    const { section } = await openProposals(UNLABELLED, api);
    const c = within(within(section).getByRole("article"));
    const compare = c.getByText("Compare these dates with your outline before you use them:");
    const lines = within(compare.parentElement as HTMLElement).getAllByRole("listitem");
    expect(lines.map((line) => line.textContent)).toEqual([
      "The university's calendar has a reading week here, and the outline has a class on Oct 28, 2026. These dates have no break that week.",
      "The outline has a week 13, and these dates end before it.",
      expect.stringMatching(/Nov 4, 2026.*week 9/),
    ]);
  });

  it("asks about a break, and shows a week that doesn't fit without asking", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const at = { code: "inconsistent" as const, segment: 0 };
      const proposals = view.proposals.map((p) => {
        const reading = p.dates.find((d) => d.kind === "break_span");
        if (!reading) return p;
        const week = { date: "2026-11-04", end: null, label: "", evidence: reading.evidence };
        return {
          ...p,
          passing: false,
          conflicts: [
            { ...at, kind: "break_span" as const, options: [{ ...reading }] },
            { ...at, kind: "week_start" as const, options: [week] },
          ],
        };
      });
      return { ...view, proposals };
    });
    const { user, section } = await openProposals(UNLABELLED, api);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const c = within(within(section).getByRole("article"));
    // The week is a notice with its date and words; only the break is a question.
    expect(c.getByText(/^Week dates: These dates don't fit together\./)).toHaveTextContent(
      /2026.*from/,
    );
    expect(c.getAllByRole("radiogroup")).toHaveLength(1);
    const question = c.getByRole("radiogroup", { name: /^Break: These dates don't fit together/ });
    await user.click(within(question).getByRole("radio", { name: "No break then" }));
    await user.click(c.getByRole("button", { name: "Accept with my choices" }));
    expect(accept.mock.calls[0]?.[1]?.breaks).toEqual([]);
  });

  it("marks no break as what the student has now", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const { accepted } = await real(LEGACY);
      const [proposal] = view.proposals;
      const reading = proposal?.dates.find((d) => d.kind === "break_span");
      if (!accepted || !proposal || !reading) return view;
      const conflict = {
        code: "differs_from_institution_calendar" as const,
        kind: "break_span" as const,
        segment: 0,
        options: [reading],
      };
      return {
        ...view,
        accepted: { ...accepted, calendar: { ...proposal.calendar, breaks: [] } },
        proposals: [{ ...proposal, conflicts: [conflict] }],
      };
    });
    const { section } = await openProposals(UNLABELLED, api);
    const question = within(section).getByRole("radiogroup", { name: /^Break: / });
    const names = within(question).getAllByRole("radio").map(nameOf);
    expect(names).toHaveLength(2);
    expect(names[0]).not.toMatch(/your dates now/);
    expect(names[1]).toBe("No break then Same as your dates now");
  });

  it("asks once about a break, whatever the reasons, and by itself about another one", async () => {
    let days: string[] = [];
    const api = apiWith((p) => {
      const reading = p.dates.find((d) => d.kind === "break_span");
      if (!reading?.end) return p;
      const { date, label, evidence } = reading;
      const own = { date, end: reading.end, label, evidence };
      const moved = (by: number) => ({
        ...own,
        date: addDays(own.date, by),
        end: addDays(own.end, by),
      });
      const [second, another] = [moved(7), moved(-28)];
      days = [second.date, second.end];
      const at = { kind: "break_span" as const, segment: 0 };
      return {
        ...p,
        passing: false,
        dates: p.dates.map((d) => (d === reading ? { ...d, alternatives: [second] } : d)),
        conflicts: [
          { ...at, code: "inconsistent", options: [own] },
          {
            ...at,
            code: "differs_from_institution_calendar",
            options: [own, { ...second, numbered: true }],
          },
          { ...at, code: "differs_from_institution_calendar", options: [another] },
        ],
      };
    });
    const { user, section } = await openProposals(UNLABELLED, api);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const [first, second] = within(section).getAllByRole("radiogroup") as [
      HTMLElement,
      HTMLElement,
    ];
    expect(within(section).getAllByRole("radiogroup")).toHaveLength(2);
    expect(first).toHaveAccessibleName(
      "Break: These dates don't fit together. This differs from the university's calendar. The materials give different dates for this. Which is right?",
    );
    // Each reading once, and "No break then".
    expect(within(first).getAllByRole("radio")).toHaveLength(3);
    await user.click(within(first).getAllByRole("radio")[1] as HTMLElement);
    const button = within(section).getByRole("button", { name: "Accept with my choices" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    await user.click(within(second).getByRole("radio", { name: "No break then" }));
    await waitFor(() => expect(button).not.toHaveAttribute("aria-disabled"));
    await user.click(button);
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    // With the number that its week has in the schedule.
    expect(accept.mock.calls[0]?.[1]?.breaks).toEqual([
      expect.objectContaining({ start: days[0], end: days[1], numbered: true }),
    ]);
  });

  it("takes the dates saved in its form as the student's own, changed or not", async () => {
    const { user, api, section } = await openProposals(UNLABELLED);
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const save = vi.spyOn(api, "saveProposalDates");
    await user.click(within(section).getByRole("button", { name: "Edit…" }));
    const form = within(section).getByRole("form", { name: "Edit the proposed dates" });
    const f = within(form);
    expect(f.getByLabelText("First day of classes")).not.toHaveValue("");
    await user.clear(f.getByLabelText("Last day of classes (optional)"));
    await user.clear(f.getByLabelText("End of exams (optional)"));
    await user.click(f.getByRole("button", { name: "Accept these dates" }));
    expect(save).toHaveBeenCalledWith(
      expect.any(Number),
      expect.objectContaining({ last_class: null }),
    );
    expect(accept).not.toHaveBeenCalled();
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
  });

  it("counts no estimate for dates saved in the form, only for ones accepted as they are", async () => {
    const pending = async () => {
      const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
      const [proposal] = (await api.courseCalendar(FITTED)).proposals;
      if (!proposal) throw new Error("the fitted course has a proposal");
      expect(proposal.not_shown).not.toHaveLength(0);
      return { api, proposal };
    };
    const accepted = await pending();
    const view = await accepted.api.acceptCalendarProposal(accepted.proposal.id, null);
    expect(view.accepted?.in_doubt).toBe(true);
    const saved = await pending();
    const dates = calendarToInput(saved.proposal.calendar);
    const own = await saved.api.saveProposalDates(saved.proposal.id, dates);
    expect(own.accepted?.in_doubt).toBe(false);
    const { timeline } = await saved.api.courseOverview(FITTED);
    expect(timeline.term.anchor_confidence).toBe("high");
  });

  it("says which reading week is the school calendar's, in the dates and in a question", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const proposals = view.proposals.map((p) => {
        const own = p.dates.find((d) => d.kind === "break_span");
        if (!own) return p;
        // The same first day as a day off of the outline's: two lines all the same.
        const school = { ...own, label: "", evidence: [], from_institution: true };
        const dates = [...p.dates, { ...own, end: null, break_kind: "holiday" as const }];
        const options = [own, { date: "2026-11-09", end: "2026-11-13", label: "", evidence: [] }];
        const code = "differs_from_institution_calendar" as const;
        const asked = { code, kind: "break_span" as const, segment: 0, options };
        return {
          ...p,
          dates: dates.map((d) => (d === own ? school : d)),
          conflicts: [asked],
        };
      });
      return { ...view, proposals };
    });
    const { section } = await openProposals(UNLABELLED, api);
    const c = within(within(section).getByRole("article"));
    const said = c.getByText(
      "From the university's calendar. PageLamp found no dates for it in your materials.",
    );
    expect(said.closest("li")).toHaveTextContent(/Reading week/);
    expect(c.getAllByText(/From the university's calendar\./)).toHaveLength(1);
    const question = within(c.getByRole("radiogroup", { name: /differs from the university's/ }));
    const names = question.getAllByRole("radio").map((radio) => radio.getAttribute("id") ?? "");
    const labels = names.map((id) => document.querySelector(`label[for="${id}"]`)?.textContent);
    expect(labels[0]).toMatch(/ — from Course information$/);
    expect(labels[1]).toMatch(/ — from the university's calendar$/);
    expect(labels[2]).toBe("No break then");
  });

  it("keeps an answer with its question when another one comes before it", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    let more = false;
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const proposals = view.proposals.map((p) => {
        const last = p.dates.find((d) => d.kind === "last_class");
        if (!more || !last) return p;
        const options = [last, { ...last, date: "2026-12-01" }];
        const asked = { code: "inconsistent" as const, kind: "last_class" as const, segment: 0 };
        return { ...p, conflicts: [{ ...asked, options }, ...p.conflicts] };
      });
      return { ...view, proposals };
    });
    const { user, section, queryClient } = await openProposals(FITTED, api);
    const exams = () =>
      within(section).getByRole("radiogroup", { name: /^Exam period: These dates don't fit/ });
    await user.click(within(exams()).getAllByRole("radio")[1] as HTMLElement);
    more = true;
    await act(() => queryClient.invalidateQueries());
    const added = await within(section).findByRole("radiogroup", {
      name: /^Last day of classes: /,
    });
    for (const radio of within(added).getAllByRole("radio")) expect(radio).not.toBeChecked();
    expect(within(exams()).getAllByRole("radio")[1]).toBeChecked();
  });

  it("goes on from the student's choices: what accepting changes, and the form", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    const [proposal] = (await real(FITTED)).proposals;
    // The schedule page puts the first class a week later: week 4 is week 3 then.
    const first = addDays(proposal?.calendar.segments[0]?.first_class as string, 7);
    const ends = proposal?.conflicts[0]?.options[1]?.end as string;
    expect(ends).not.toBe(proposal?.calendar.exam_period?.end);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const later = (d: ProposedDate) => ({
        ...d,
        alternatives: d.alternatives.map((a, i) => (i === 0 ? { ...a, date: first } : a)),
      });
      const proposals = view.proposals.map((p) => ({ ...p, dates: p.dates.map(later) }));
      return { ...view, proposals };
    });
    const { user, section } = await openProposals(FITTED, api);
    const c = within(section);
    const accepting = within(c.getByRole("region", { name: "After accepting" }));
    expect(accepting.getByText("Today will be: Week 4")).toBeInTheDocument();

    const pick = async (name: RegExp) =>
      user.click(
        within(c.getByRole("radiogroup", { name })).getAllByRole("radio")[1] as HTMLElement,
      );
    await pick(/^First day of classes: /);
    expect(await accepting.findByText("Today will be: Week 3")).toBeInTheDocument();
    await pick(/^Exam period: /);

    const save = vi.spyOn(api, "saveProposalDates");
    await user.click(c.getByRole("button", { name: "Edit…" }));
    const form = within(c.getByRole("form", { name: "Edit the proposed dates" }));
    expect(form.getByLabelText("First day of classes")).toHaveValue(first);
    expect(form.getByLabelText("End of exams (optional)")).toHaveValue(ends);
    // Back in the card the answers are still there.
    await user.click(form.getByRole("button", { name: "Cancel" }));
    expect(
      within(c.getByRole("radiogroup", { name: /^Exam period: / })).getAllByRole("radio")[1],
    ).toBeChecked();
    await user.click(c.getByRole("button", { name: "Edit…" }));
    await user.click(c.getByRole("button", { name: "Accept these dates" }));
    expect(await screen.findByText("Dates accepted")).toBeInTheDocument();
    expect(save).toHaveBeenCalledWith(
      proposal?.id,
      expect.objectContaining({ first_class: first, exams_end: ends }),
    );
  });

  it("says when the chosen dates can't stand together, and leaves the form to settle it", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    vi.spyOn(api, "previewCalendarProposal").mockRejectedValue(
      new ApiError("invalid", "the end of exams is before the last day of classes"),
    );
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const { user, section } = await openProposals(FITTED, api);
    const c = within(section);
    const exams = c.getByRole("radiogroup", { name: /^Exam period: / });
    await user.click(within(exams).getAllByRole("radio")[1] as HTMLElement);
    const why = "The dates you chose don't fit together. Choose others, or edit them.";
    expect(await c.findByText(why)).toBeInTheDocument();
    const button = c.getByRole("button", { name: "Accept with my choices" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).toHaveAccessibleDescription(why);
    await user.click(button);
    expect(accept).not.toHaveBeenCalled();
    expect(c.getByRole("button", { name: "Edit…" })).toBeEnabled();
  });

  it("doesn't accept answers that are refused, also while the app would ask again", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const queryClient = createQueryClient();
    const real = api.previewCalendarProposal.bind(api);
    let refuse = () => {};
    const preview = vi
      .spyOn(api, "previewCalendarProposal")
      .mockImplementationOnce(async (id, edits) => ({
        ...(await real(id, edits)),
        resulting_week_today: 0,
      }))
      .mockImplementationOnce(
        () =>
          new Promise((_, reject) => {
            refuse = () => reject(new ApiError("invalid", "the dates are out of order"));
          }),
      );
    const accept = vi.spyOn(api, "acceptCalendarProposal");
    const { user } = await openCourse(FITTED, { query: "tab=timeline", api, queryClient });
    const c = within(await screen.findByRole("region", { name: "Proposed dates" }));
    const choose = async (index: number) => {
      const exams = c.getByRole("radiogroup", { name: /^Exam period: / });
      await user.click(within(exams).getAllByRole("radio")[index] as HTMLElement);
    };
    await choose(0);
    expect(await c.findByText("Today will be: Week 0")).toBeInTheDocument();
    const button = c.getByRole("button", { name: "Accept with my choices" });
    expect(button).not.toHaveAttribute("aria-disabled");

    // Not known yet, then refused: at once, not after another try.
    await choose(1);
    expect(button).toHaveAttribute("aria-disabled", "true");
    await act(async () => refuse());
    expect(await c.findByText(/^The dates you chose don't fit together\./)).toBeInTheDocument();
    await user.click(button);
    expect(accept).not.toHaveBeenCalled();
    expect(preview).toHaveBeenCalledTimes(2);
  });

  it("dismisses a proposal", async () => {
    const { user, api, section } = await openProposals(FITTED);
    const dismiss = vi.spyOn(api, "dismissCalendarProposal");
    await user.click(within(section).getByRole("button", { name: "Dismiss" }));
    expect(dismiss).toHaveBeenCalled();
    expect(await screen.findByText("Proposal dismissed")).toBeInTheDocument();
  });

  it("says when the syllabus behind the calendar in force changed, apart from proposals", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const { queryClient } = await openCourse(LEGACY, {
      query: "tab=timeline",
      scenario: "proposals",
      api,
    });
    const banner = () => screen.getByText("The syllabus has changed").closest('[role="status"]');
    await screen.findByText("The syllabus has changed");
    expect(banner()).toHaveTextContent(
      /Some quoted words aren't in Course outline \(updated\) any more\. The dates stay in force/,
    );
    // These dates are in force: nothing says that they wait to be accepted.
    expect(screen.queryByText(/They count only after you accept them/)).toBeNull();
    expect(screen.queryByRole("region", { name: "Proposed dates" })).toBeNull();

    // With a proposal too, only that one waits.
    const real = api.courseCalendar.bind(api);
    const { proposals } = await real(UNLABELLED);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => ({
      ...(await real(id)),
      proposals,
    }));
    await act(() => queryClient.invalidateQueries());
    const section = await screen.findByRole("region", { name: "Proposed dates" });
    expect(within(section).getByText(/They count only after you accept them/)).toBeVisible();
    expect(section).not.toContainElement(banner() as HTMLElement);
  });
});

describe("proposal quotes and labels", () => {
  it("opens a quoted local file through the shell, or says it can't", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const open = vi.spyOn(api, "openMaterial");
    const { user, section } = await openProposals(FITTED, api);
    const card = within(section).getByRole("article", {
      name: "Dates read from the syllabus by AI",
    });
    await user.click(
      within(card).getAllByRole("button", { name: "Open Course outline" })[0] as HTMLElement,
    );
    expect(open).toHaveBeenCalledWith(expect.stringContaining("/material/"));
    expect(await open.mock.results[0]?.value).toBe(true);

    // The schedule is a page: nothing to open on this computer.
    await user.click(
      within(card).getAllByRole("button", { name: "Open Lecture schedule" })[0] as HTMLElement,
    );
    expect(
      await screen.findByText(
        `Lecture schedule isn't on this computer, or it isn't a document ${brand.productName} opens.`,
      ),
    ).toBeInTheDocument();
  });

  it("asks for a check when a model on this computer read the dates", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    api.courseCalendar = async (courseId) => {
      const view = await real(courseId);
      return {
        ...view,
        proposals: view.proposals.map((p) =>
          p.ai_label ? { ...p, ai_label: { ...p.ai_label, on_device: true } } : p,
        ),
      };
    };
    const { section } = await openProposals(FITTED, api);
    expect(
      within(section).getByText(
        "Read by a model on this computer: check the dates before you accept.",
      ),
    ).toBeInTheDocument();
  });
});

describe("materials to read dates from", () => {
  async function openSources(courseId: string, scenario: "proposals" | "demo" = "proposals") {
    const result = await openCourse(courseId, { query: "tab=timeline", scenario });
    const section = await screen.findByRole("region", { name: "Read the dates from the syllabus" });
    return { ...result, section };
  }

  it("downloads one outline file only when asked, saying it counts as viewing", async () => {
    const { user, api, section } = await openSources(UNLABELLED);
    const download = vi.spyOn(api, "downloadMaterialFiles");
    const list = within(section).getByRole("list", { name: "Candidate materials" });
    expect(within(list).getByRole("checkbox", { name: "Syllabus.pdf" })).toBeDisabled();
    expect(
      within(list).getByText("Looks like the course outline · No text to read yet"),
    ).toBeInTheDocument();

    await user.click(
      within(list).getByRole("button", {
        name: "Download Syllabus.pdf (counts as viewing in Canvas)",
      }),
    );
    expect(download).toHaveBeenCalledWith(UNLABELLED, [expect.any(String)], expect.any(Function));
    expect(download.mock.calls[0]?.[1]).toHaveLength(1);
    expect(await screen.findByText("Syllabus.pdf downloaded")).toBeInTheDocument();
    await waitFor(() =>
      expect(within(list).getByRole("checkbox", { name: "Syllabus.pdf" })).toBeChecked(),
    );
  });

  describe("a download that brings nothing", () => {
    const TOO_LARGE = "Skipped 'Syllabus.pdf': it is larger than 200 MB.";

    /** Downloads the outline; the run ends with `end`, after saying `warnings` on its way. */
    async function downloadEndsWith(end: Partial<SourceSyncResult>, warnings: string[] = []) {
      const { user, api, section } = await openSources(UNLABELLED);
      const run = api.downloadMaterialFiles.bind(api);
      vi.spyOn(api, "downloadMaterialFiles").mockImplementation(async (course, _ids, onEvent) => {
        const result = await run(course, ["no-such-file"], onEvent);
        for (const message of warnings) {
          onEvent({ type: "warning", source_id: result.source_id, message });
        }
        return { ...result, ...end };
      });
      const row = within(section).getByRole("list", { name: "Candidate materials" });
      const name = "Download Syllabus.pdf (counts as viewing in Canvas)";
      await user.click(within(row).getByRole("button", { name }));
      return { again: () => within(row).findByRole("button", { name }) };
    }
    const toastOf = async (text: string) => {
      const toast = (await screen.findByText(text)).closest("[data-sonner-toast]");
      expect(screen.queryByText("Syllabus.pdf downloaded")).toBeNull();
      return { type: toast?.getAttribute("data-type"), text: toast?.textContent };
    };

    it("says why when the source failed, with what it warned of on its way", async () => {
      const { again } = await downloadEndsWith(
        { ok: false, error: "401", error_kind: "auth_expired_or_revoked", warnings: [] },
        [TOO_LARGE],
      );
      const { type, text } = await toastOf("Access expired");
      expect(type).toBe("error");
      expect(text).toContain(TOO_LARGE);
      expect(await again()).not.toHaveAttribute("aria-disabled");
    });

    it("says that a skipped file wasn't downloaded, and why", async () => {
      await downloadEndsWith({ files_downloaded: 0, warnings: [TOO_LARGE] }, [TOO_LARGE]);
      const { type, text } = await toastOf("Syllabus.pdf wasn't downloaded");
      expect(type).toBe("warning");
      expect(text).toContain(TOO_LARGE);
    });

    it("says that there was nothing new when the run gives no reason", async () => {
      await downloadEndsWith({ files_downloaded: 0, warnings: [] });
      expect((await toastOf("No new files to download")).type).toBe("warning");
    });
  });

  it("shows what a download that worked warned of", async () => {
    const { user, api, section } = await openSources(UNLABELLED);
    const run = api.downloadMaterialFiles.bind(api);
    const kept = "Your earlier copy of 'Syllabus.pdf' was kept beside the new one.";
    vi.spyOn(api, "downloadMaterialFiles").mockImplementation(async (...args) => ({
      ...(await run(...args)),
      warnings: [kept],
    }));
    await user.click(within(section).getByRole("button", { name: /^Download Syllabus\.pdf/ }));
    const toast = (await screen.findByText("Syllabus.pdf downloaded")).closest(
      "[data-sonner-toast]",
    );
    expect(toast).toHaveTextContent(kept);
  });

  it("leaves a candidate out at the student's request", async () => {
    const { user, api, section } = await openSources(UNLABELLED);
    const setSources = vi.spyOn(api, "setCalendarSources");
    const list = within(section).getByRole("list", { name: "Candidate materials" });
    await user.click(within(list).getByRole("checkbox", { name: "Course information" }));
    expect(setSources).toHaveBeenCalledWith(UNLABELLED, [], [expect.any(String)]);
    expect(await screen.findByText("Course information is left out")).toBeInTheDocument();
    expect(
      await within(list).findByText("Course information · Left out by you"),
    ).toBeInTheDocument();
  });

  it("says that AI gets only the dated parts of other materials, and lets them be left out", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    const lecture: CalendarCandidate = {
      material_id: "lecture-1",
      title: "Lecture 1",
      kind: "file",
      reason: "dated_parts",
      included: true,
      student_choice: null,
      has_text: true,
      downloadable: false,
      left_out: null,
      url: null,
    };
    api.courseCalendar = async (courseId) => {
      const view = await real(courseId);
      return { ...view, candidates: [...view.candidates, lecture] };
    };
    const setSources = vi.spyOn(api, "setCalendarSources").mockResolvedValue([]);
    const { user } = await openCourse(UNLABELLED, { query: "tab=timeline", api });
    const list = await screen.findByRole("list", { name: "Candidate materials" });
    // Not "Read by the scan and the AI": the scan doesn't read it.
    expect(within(list).getByText("AI gets only its passages with dates")).toBeInTheDocument();
    const box = within(list).getByRole("checkbox", { name: "Lecture 1" });
    expect(box).toBeChecked();
    await user.click(box);
    expect(setSources).toHaveBeenCalledWith(UNLABELLED, [], ["lecture-1"]);
  });

  it.each([
    "source_choices_unreadable",
    "course_policy_prohibited",
    "no_model_chosen",
    null,
  ] as const)("says that what was left out can't be read (AI: %s)", async (blocked) => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
    const real = api.courseCalendar.bind(api);
    api.courseCalendar = async (courseId) => {
      const view = await real(courseId);
      const candidates = view.candidates.map(
        (c): CalendarCandidate => ({
          ...c,
          included: false,
          left_out: "excluded_by_student",
        }),
      );
      return { ...view, candidates, blocked, sources_unreadable: true };
    };
    const scan = vi.spyOn(api, "scanCourseCalendar");
    const { user } = await openCourse(UNLABELLED, { query: "tab=timeline", api });
    const sources = await screen.findByRole("region", { name: "Materials to read dates from" });
    const text =
      "PageLamp can't read which materials you left out, so nothing is read. Tick the ones to read.";
    expect(within(sources).getByText(text)).toBeInTheDocument();
    // Where AI reading would start too, when that is what stops it, with the place to tick them.
    const there = /^PageLamp can't read which .* On its Timeline tab, under “Materials to read/;
    expect(screen.queryAllByText(there)).toHaveLength(
      blocked === "source_choices_unreadable" ? 1 : 0,
    );
    // The scan has nothing to read either.
    const button = screen.getByRole("button", { name: "Find dates without AI" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    await user.click(button);
    expect(scan).not.toHaveBeenCalled();
  });

  it("says why AI can't read a No-AI course's syllabus", async () => {
    const { section } = await openSources(DEMO310, "demo");
    expect(
      within(section).getByText(
        /^This course is marked “No AI”, so AI doesn't read its syllabus\./,
      ),
    ).toBeInTheDocument();
    expect(within(section).getByText("No outline or schedule found yet.")).toBeInTheDocument();
  });
});
