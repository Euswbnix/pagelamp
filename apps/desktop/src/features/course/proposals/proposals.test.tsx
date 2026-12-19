import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import type { CalendarCandidate, ProposedDate, SourceSyncResult } from "@/api/types";
import { createQueryClient } from "@/app/Providers";
import { brand } from "@/brand";
import { addDays } from "@/features/courses/lib/plan";
import { calendarToInput } from "@/lib/calendarInput";
import { DEMO310, openCourse } from "../testing";

// Courses of the "proposals" mock scenario (src/api/mock/proposals.ts).
const FITTED = "canvas:canvas.demo.test/course/332"; // AI proposal: alternatives + a conflict
const UNLABELLED = "canvas:canvas.demo.test/course/240"; // scan proposal
const LEGACY = "canvas:canvas.demo.test/course/205"; // stale accepted calendar

beforeEach(() => {
  toast.dismiss();
});

async function openProposals(courseId: string, api?: PageLampApi) {
  const result = await openCourse(courseId, { query: "tab=timeline", scenario: "proposals", api });
  const section = await screen.findByRole("region", { name: "Proposed dates" });
  return { ...result, section };
}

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
