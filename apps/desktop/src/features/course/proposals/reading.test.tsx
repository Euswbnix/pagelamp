import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { EstimateRequest, GenEvent } from "@/api/ai";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { proposalKeys } from "@/api/proposalQueries";
import type { CalendarRunOutcome, DateKind } from "@/api/types";
import en from "@/i18n/locales/en/ai.json";
import { paths } from "@/lib/routes";
import { useCalendarReadings } from "@/stores/calendarReadings";
import { renderRoute } from "@/test/render";
import { openCourse } from "../testing";

// Courses of the "proposals" mock scenario (src/api/mock/proposals.ts); it routes AI to an
// OpenAI key (gpt-6-luna), so AI reading can run.
const FITTED = "canvas:canvas.demo.test/course/332"; // AI proposal already; outline readable
const UNLABELLED = "canvas:canvas.demo.test/course/240"; // scan proposal already
const LEGACY = "canvas:canvas.demo.test/course/205"; // accepted calendar gone stale
const DEMO101 = "folder:demo-courses/course/DEMO101"; // demo: a course syllabus

beforeEach(() => {
  toast.dismiss();
});

/** Question (b) is answered "allowed" for every course, so a model in the cloud can read them. */
async function mockApi(scenario: "proposals" | "ai-errors" | "sharing-allowed" = "proposals") {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario });
  for (const { course } of await api.listCourses()) {
    await api.setCourseMaterialSharing(course.id, "allowed");
  }
  return api;
}

async function openReading(courseId: string, given?: Awaited<ReturnType<typeof mockApi>>) {
  const api = given ?? (await mockApi());
  const result = await openCourse(courseId, { query: "tab=timeline", scenario: "proposals", api });
  const section = await screen.findByRole("region", { name: "Read with AI" });
  return { ...result, section };
}

/** The rule, whatever was sent before it was given. */
const NOT_WITH_CLOUD = "PageLamp doesn't read this course's materials with a cloud model";

describe("Read the syllabus with AI", () => {
  it("shows the cost first, runs and labels the proposal", async () => {
    const { user, section } = await openReading(UNLABELLED);
    const read = within(section).getByRole("button", { name: "Read the syllabus with AI" });
    // "≈ $x" before the run.
    await waitFor(() => expect(within(section).getByText(/^Up to|^Less than/)).toBeInTheDocument());

    await user.click(read);
    expect(await within(section).findByText(/^Dates read\./)).toBeInTheDocument();
    // The new AI proposal, labelled like every AI output.
    const proposals = await screen.findByRole("region", { name: "Proposed dates" });
    expect(
      within(proposals).getByText(/^AI-generated · OpenAI · gpt-6-luna · /),
    ).toBeInTheDocument();
    // Asked before the run, not after it.
    expect(within(section).queryByRole("region")).toBeNull();
  });

  it("shows who reads it and the stage, and Stop ends it without changes", async () => {
    const api = await mockApi();
    let finish: (error: unknown) => void = () => {};
    api.readCourseCalendar = vi.fn(async (_c, id, _o, onEvent: (e: GenEvent) => void) => {
      onEvent({
        type: "started",
        generation_id: id,
        backend_label: "OpenAI",
        model: "gpt-6-luna",
        on_device: false,
      });
      onEvent({ type: "stage", stage: "waiting_for_model" });
      return new Promise<never>((_, reject) => {
        finish = reject;
      });
    });
    const cancel = vi.spyOn(api, "cancelGeneration");
    const { user, section } = await openReading(FITTED, api);

    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    expect(
      await within(section).findByText("Reading with OpenAI · gpt-6-luna"),
    ).toBeInTheDocument();
    expect(within(section).getByText("Waiting for the model…")).toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: "Read the syllabus with AI" })).toBeNull();

    await user.click(within(section).getByRole("button", { name: "Stop" }));
    expect(cancel).toHaveBeenCalledWith(expect.any(String));
    expect(within(section).getByRole("button", { name: "Stopping…" })).toBeInTheDocument();
    await act(async () => finish(new ApiError("cancelled", "Stopped")));
    expect(await within(section).findByText("Stopped. Nothing was changed.")).toBeInTheDocument();
    expect(
      within(section).getByRole("button", { name: "Read the syllabus with AI" }),
    ).toBeVisible();
  });

  it("says why the provider failed the reading (the mock's own failure)", async () => {
    const api = await mockApi("ai-errors");
    const { user, section } = await openReading(DEMO101, api);
    await user.click(await within(section).findByRole("button", { name: "Use it anyway" }));
    const read = within(section).getByRole("button", { name: "Read the syllabus with AI" });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(await within(section).findByRole("alert")).toHaveTextContent(/limiting requests/);
  });

  it("reads with a model a server here runs in the cloud: its note, then its price", async () => {
    const api = await mockApi();
    const ollama = { kind: "provider", provider_id: "ollama" } as const;
    await api.addModelProvider("ollama", "http://127.0.0.1:11434", null);
    const own = (await api.aiStatus()).backends.find((b) => b.label === "Ollama");
    if (!own) throw new Error("no Ollama");
    await api.acknowledgeAiDisclosure(ollama, own.disclosure.version);
    await api.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const { user, section } = await openReading(UNLABELLED, api);
    await user.click(await within(section).findByRole("button", { name: "Read it now" }));
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses Ollama" });
    await user.click(within(sheet).getByRole("button", { name: "Use gpt-oss:120b-cloud" }));
    await user.click(await within(section).findByRole("button", { name: "Use it anyway" }));
    const read = await within(section).findByRole("button", { name: "Read the syllabus with AI" });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(await within(section).findByText(/^Dates read\./)).toBeInTheDocument();
  });

  it("keeps the note open when the reading changes under it, and focus in the section", async () => {
    const api = await mockApi();
    const ollama = { kind: "provider", provider_id: "ollama" } as const;
    await api.addModelProvider("ollama", "http://127.0.0.1:11434", null);
    const own = (await api.aiStatus()).backends.find((b) => b.label === "Ollama");
    if (!own) throw new Error("no Ollama");
    await api.acknowledgeAiDisclosure(ollama, own.disclosure.version);
    await api.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const { user, section, queryClient } = await openReading(UNLABELLED, api);
    await user.click(await within(section).findByRole("button", { name: "Read it now" }));
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses Ollama" });

    // Asked again meanwhile, the estimate now refuses the course: Generate makes way.
    const estimate = api.estimateGeneration;
    vi.spyOn(api, "estimateGeneration").mockImplementation(async (request) => ({
      ...(await estimate(request)),
      would_block: "material_sharing_not_allowed",
    }));
    await act(() => queryClient.invalidateQueries());
    expect(
      await within(section).findByRole("region", { name: NOT_WITH_CLOUD }),
    ).toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: "Read it now" })).toBeNull();
    // The note is still there to finish, and focus then stays in the section.
    await user.click(within(sheet).getByRole("button", { name: "Use gpt-oss:120b-cloud" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 3, name: "Read with AI" })).toHaveFocus(),
    );
  });

  it("keeps focus in the section when Generate goes after a step settled there", async () => {
    const api = await mockApi();
    const openai = { kind: "provider", provider_id: "openai" } as const;
    await api.setFeatureModel("course_calendar", {
      backend: openai,
      model: "gpt-6-preview-0929",
      effort: "lowest",
    });
    // Once the price is accepted, the estimate asked again refuses the course.
    const estimate = api.estimateGeneration;
    let accepted = false;
    const acknowledge = api.acknowledgeUnpricedModel;
    vi.spyOn(api, "acknowledgeUnpricedModel").mockImplementation(async (backend, model) => {
      await acknowledge(backend, model);
      accepted = true;
    });
    vi.spyOn(api, "estimateGeneration").mockImplementation(async (request) => {
      const real = await estimate(request);
      return accepted ? { ...real, would_block: "material_sharing_not_allowed" } : real;
    });
    const { user, section } = await openReading(UNLABELLED, api);
    await user.click(await within(section).findByRole("button", { name: "Use it anyway" }));
    expect(
      await within(section).findByRole("region", { name: NOT_WITH_CLOUD }),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 3, name: "Read with AI" })).toHaveFocus(),
    );
  });

  it("says why it can't run for a No AI course, and respects question (b)", async () => {
    const api = await mockApi();
    await api.setCoursePolicy(FITTED, "prohibited", null);
    const first = await openReading(FITTED, api);
    expect(within(first.section).getByText(/^This course is marked “No AI”/)).toBeInTheDocument();
    expect(within(first.section).queryByRole("button", { name: /Read the syllabus/ })).toBeNull();
    first.unmount();

    const other = await mockApi();
    await other.setCourseMaterialSharing(UNLABELLED, "not_allowed");
    const second = await openReading(UNLABELLED, other);
    expect(
      await within(second.section).findByRole("region", { name: NOT_WITH_CLOUD }),
    ).toBeInTheDocument();
    expect(within(second.section).queryByRole("button", { name: /Read the syllabus/ })).toBeNull();
  });

  const NO_OUTLINE =
    "There's no readable outline or schedule yet. On its Timeline tab, under “Materials to read dates from”, download the outline file or tick a material.";

  it("says there's no outline to read, not that a week has no materials", async () => {
    const api = await mockApi();
    // A model whose note isn't read yet, and the outline not downloaded yet.
    await api.addModelProvider("ollama", "http://127.0.0.1:11434", null);
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "qwen3.5:9b",
      effort: "lowest",
    });
    const { candidates } = await api.courseCalendar(UNLABELLED);
    expect(candidates.some((c) => c.downloadable)).toBe(true);
    const readable = candidates.filter((c) => c.included).map((c) => c.material_id);
    await api.setCalendarSources(UNLABELLED, [], readable);
    // Both say what no model could read before the model's own note.
    expect((await api.courseCalendar(UNLABELLED)).blocked).toBe("no_readable_materials");
    const estimate = await api.estimateGeneration({
      feature: "course_calendar",
      courses: [UNLABELLED],
    });
    expect(estimate.would_block).toBe("no_readable_materials");

    const { section } = await openReading(UNLABELLED, api);
    expect(await within(section).findByText(NO_OUTLINE)).toBeInTheDocument();
    // No model can read it, so there is no Generate, and nothing for the scan either.
    expect(within(section).queryByRole("button", { name: "Read the syllabus with AI" })).toBeNull();
    expect(screen.getByRole("button", { name: "Find dates without AI" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(within(section).queryByText(/This week/)).toBeNull();
  });

  it("says so too when the outline went between the estimate and the run", async () => {
    const api = await mockApi();
    api.readCourseCalendar = vi.fn(async () => {
      throw new ApiError("blocked", "No readable outline.", { blocked: "no_readable_materials" });
    });
    const { user, section } = await openReading(FITTED, api);
    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    const alert = await within(section).findByRole("alert");
    expect(alert).toHaveTextContent(NO_OUTLINE);
    expect(alert).not.toHaveTextContent(/This week/);
  });

  it("says that nothing is there to read, and not where to tick it", async () => {
    const api = await mockApi();
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => ({
      ...(await real(id)),
      candidates: [],
      blocked: "no_readable_materials",
    }));
    const { section } = await openReading(UNLABELLED, api);
    expect(
      await within(section).findByText(/ has no outline or schedule of this course yet/),
    ).toHaveTextContent(/enter the dates yourself, under “Course dates”/);
    expect(within(section).queryByText(NO_OUTLINE)).toBeNull();
  });

  it.each<[string, ApiError, RegExp]>([
    [
      "found no dates",
      new ApiError("model", "No dates.", { model_error: "bad_output" }),
      /^The syllabus couldn't be readNo dates found: .*enter the dates yourself\.$/,
    ],
    [
      "is refused beside another one",
      new ApiError("busy", "Being read already."),
      /This course's syllabus is being read already, or \S+ is installing an update\./,
    ],
  ])("says in its own words that a reading %s", async (_, error, text) => {
    const api = await mockApi();
    api.readCourseCalendar = vi.fn(async () => {
      throw error;
    });
    const { user, section } = await openReading(FITTED, api);
    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    const alert = await within(section).findByRole("alert");
    expect(alert).toHaveTextContent(text);
    expect(alert).not.toHaveTextContent(/expected shape|sync/);
  });

  it("is still there, with Stop, when the student comes back to the page", async () => {
    const api = await mockApi();
    let finish = () => {};
    const real = api.readCourseCalendar.bind(api);
    const start = vi.fn<typeof real>(async (course, id, options, onEvent) => {
      onEvent({ type: "stage", stage: "waiting_for_model" });
      await new Promise<void>((resolve) => {
        finish = resolve;
      });
      return real(course, id, options, onEvent);
    });
    api.readCourseCalendar = start;
    const cancel = vi.spyOn(api, "cancelGeneration");
    const { user, section, router } = await openReading(UNLABELLED, api);
    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    expect(await within(section).findByText("Waiting for the model…")).toBeInTheDocument();

    const page = `${paths.course(UNLABELLED)}?tab=timeline`;
    const back = async () => {
      await act(() => router.navigate(page));
      return within(await screen.findByRole("region", { name: "Read with AI" }));
    };
    const leave = async () => {
      await act(() => router.navigate(paths.sources));
      await waitFor(() =>
        expect(screen.queryByRole("region", { name: "Read with AI" })).toBeNull(),
      );
    };
    await leave();
    const again = await back();
    expect(again.getByText("Waiting for the model…")).toBeInTheDocument();
    expect(again.queryByRole("button", { name: "Read the syllabus with AI" })).toBeNull();
    expect(again.getByRole("button", { name: "Stop" })).toBeInTheDocument();
    expect(start).toHaveBeenCalledTimes(1);

    // It ends while the student is elsewhere, and is told once.
    await leave();
    await act(async () => finish());
    const done = await back();
    expect(await done.findByText(/^Dates read\./)).toBeInTheDocument();
    await leave();
    expect((await back()).queryByText(/^Dates read\./)).toBeNull();
    expect(cancel).not.toHaveBeenCalled();
  });

  it("tells how it ended although another tab of the course was open then", async () => {
    const api = await mockApi();
    let fail: (error: unknown) => void = () => {};
    api.readCourseCalendar = vi.fn(
      () =>
        new Promise<never>((_, reject) => {
          fail = reject;
        }),
    );
    const { user, section, router } = await openReading(UNLABELLED, api);
    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    await user.click(screen.getByRole("tab", { name: "This week" }));
    await act(async () =>
      fail(new ApiError("model", "No credit.", { model_error: "billing_or_quota" })),
    );
    await act(() => router.navigate(paths.sources));
    const back = async () => {
      await act(() => router.navigate(`${paths.course(UNLABELLED)}?tab=timeline`));
      return within(await screen.findByRole("region", { name: "Read with AI" }));
    };
    expect((await back()).getByRole("alert")).toHaveTextContent(en.modelError.billing_or_quota);
    // Told: forgotten once the student leaves.
    await act(() => router.navigate(paths.sources));
    expect((await back()).queryByRole("alert")).toBeNull();
  });

  it("finds dates without AI, or says there's nothing new", async () => {
    const { user } = await openReading(FITTED);
    await user.click(screen.getByRole("button", { name: "Find dates without AI" }));
    expect(await screen.findByText(/^Found dates\./)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Find dates without AI" }));
    expect(await screen.findByText("No new dates found in these materials.")).toBeInTheDocument();
  });
});

describe("Read the syllabus with AI: setup and staleness", () => {
  it("without a model, offers the setup and nothing more (and no batch on the home screen)", async () => {
    const api = await mockApi();
    await api.setFeatureModel("course_calendar", null);
    const { section, unmount } = await openReading(UNLABELLED, api);
    const setUp = await within(section).findByRole("link", { name: "Set up AI to read syllabi" });
    expect(setUp).toHaveAttribute("href", "/settings");
    expect(within(section).queryByRole("button", { name: /Read the syllabus/ })).toBeNull();
    unmount();

    // Nor for a moment, while PageLamp doesn't know yet that there is no model.
    const real = api.estimateGeneration;
    let answer: () => void = () => {};
    // Only the calendar reading's estimate waits: other cards on the page ask for theirs.
    const calendar = vi.fn(async (request: EstimateRequest) => {
      await new Promise<void>((resolve) => {
        answer = resolve;
      });
      return real(request);
    });
    api.estimateGeneration = (request) =>
      request.feature === "course_calendar" ? calendar(request) : real(request);
    const { queryClient } = renderRoute("/courses", { api });
    await screen.findByRole("heading", { level: 2, name: "This week" });
    const batch = () => screen.queryByRole("region", { name: "Read syllabi with AI" });
    await waitFor(() => expect(calendar).toHaveBeenCalledTimes(1));
    expect(batch()).toBeNull();
    await act(async () => answer());
    await waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(batch()).toBeNull();
  });

  it("says when the reading stays on this computer", async () => {
    const api = await mockApi();
    api.readCourseCalendar = vi.fn(async (_c, id, _o, onEvent: (e: GenEvent) => void) => {
      onEvent({
        type: "started",
        generation_id: id,
        backend_label: "Ollama",
        model: "qwen3.5:9b",
        on_device: true,
      });
      return new Promise<never>(() => {});
    });
    const { user, section } = await openReading(FITTED, api);
    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    expect(
      await within(section).findByText("Reading on this computer with Ollama · qwen3.5:9b"),
    ).toBeInTheDocument();
  });

  it('takes a stale calendar\'s "read again" to the reading section', async () => {
    const { user } = await openCourse(LEGACY, { query: "tab=timeline", scenario: "proposals" });
    await user.click(await screen.findByRole("button", { name: "Read the syllabus again" }));
    expect(screen.getByRole("heading", { level: 3, name: "Read with AI" })).toHaveFocus();
  });
});

type Row = ReturnType<typeof within>;

describe("Read syllabi for N courses", () => {
  /** Two courses are offered, FITTED then UNLABELLED: neither has dates of its own or a proposal. */
  const batchApi = () => mockApi("sharing-allowed");

  /** The courses' rows (a row has lists of its own). */
  function rowsOf(region: HTMLElement): HTMLElement[] {
    const list = within(region).getAllByRole("list")[0] as HTMLElement;
    return [...list.children] as HTMLElement[];
  }

  /** Reads every offered course and waits for the list. */
  async function readAll(api: Awaited<ReturnType<typeof mockApi>>) {
    const { user, queryClient } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    await within(region).findByText(/^Done:/);
    const rows = () => rowsOf(region);
    return { user, queryClient, region, rows };
  }

  it("is there when the estimate fails, and stays while it is asked again", async () => {
    const api = await batchApi();
    const real = api.estimateGeneration;
    let answer: () => void = () => {};
    // Only the calendar reading's estimate: other cards on the page ask for theirs.
    const calendar = vi
      .fn<typeof real>()
      .mockRejectedValueOnce(new ApiError("internal", "Synthetic failure"))
      .mockImplementation(async (request) => {
        await new Promise<void>((resolve) => {
          answer = resolve;
        });
        return real(request);
      });
    api.estimateGeneration = (request) =>
      request.feature === "course_calendar" ? calendar(request) : real(request);
    renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = within(region).getByRole("button", { name: /^Read syllabi for/ });
    expect(read).toHaveAttribute("aria-disabled", "true");
    // The button in it asks once more as it comes.
    await waitFor(() => expect(calendar).toHaveBeenCalledTimes(2));
    expect(region).toBeInTheDocument();
    await act(async () => answer());
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
  });

  it("reads each offered course and shows its dates; none is ticked or accepted unseen", async () => {
    const api = await batchApi();
    const offers = await api.syllabusReadingOffers();
    expect(offers.length).toBeGreaterThan(1);
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", {
      name: `Read syllabi for ${offers.length} courses`,
    });
    await waitFor(() => expect(within(region).getByText(/^Up to|^Less than/)).toBeInTheDocument());

    await user.click(read);
    expect(
      await within(region).findByText(
        new RegExp(`^Done: ${offers.length} courses have dates to check\\.$`),
      ),
    ).toBeInTheDocument();
    const boxes = await within(region).findAllByRole("checkbox");
    await waitFor(() =>
      expect(within(region).getAllByRole("checkbox")).toHaveLength(offers.length),
    );
    for (const box of boxes) expect(box).not.toBeChecked();
    expect(within(region).queryByText(/every check/)).toBeNull();

    const accepted = vi.spyOn(api, "acceptPassingProposals");
    const accept = within(region).getByRole("button", { name: "Accept the ticked ones" });
    expect(accept).toHaveAttribute("aria-disabled", "true");
    expect(accept).toHaveAccessibleDescription(/^Tick the courses whose dates match/);
    await user.click(accept);
    expect(accepted).not.toHaveBeenCalled();
  });

  it("shows each course's first and last class with weekdays, its breaks and today's week", async () => {
    const api = await batchApi();
    const { rows } = await readAll(api);
    const row = rows()[0] as HTMLElement;
    expect(within(row).getByRole("link")).toHaveAttribute(
      "href",
      expect.stringContaining("tab=timeline"),
    );
    const box = await within(row).findByRole("checkbox", {
      name: /: these dates match the outline$/,
    });
    expect(within(row).getByText("Dates found. Compare them with your outline.")).toBeVisible();
    const said = (name: string) => within(row).getByText(name).nextElementSibling?.textContent;
    const day = /^(Mon|Tue|Wed|Thu|Fri|Sat|Sun), \w{3} \d+$/;
    expect(said("First class")).toMatch(day);
    expect(said("Last class")).toMatch(day);
    expect(said("Breaks")).toMatch(/^Reading week: \w{3}, \w{3} \d+ – \w{3}, \w{3} \d+/);
    expect(said("Exam period")).toMatch(/^\w{3}, \w{3} \d+ – \w{3}, \w{3} \d+$/);
    expect(within(row).queryByText("Final exam")).toBeNull();
    expect(said("Today")).toBe("Week 4");
    // The box is described by the dates it is about.
    expect(box).toHaveAccessibleDescription(/First class.*Exam period/);
  });

  it("shows every date that accepting puts in force: the exams too", async () => {
    const api = await batchApi();
    const real = api.courseCalendar.bind(api);
    api.courseCalendar = vi.fn(async (id) => {
      const view = await real(id);
      const exams =
        id === FITTED ? { exam_period: null } : { final_exam_on: "2026-12-14" as string };
      const proposals = view.proposals.map((p) => ({
        ...p,
        calendar: { ...p.calendar, ...exams },
      }));
      return { ...view, proposals };
    });
    const { rows } = await readAll(api);
    const [without, with_] = rows() as [HTMLElement, HTMLElement];
    const said = async (row: HTMLElement, name: string) =>
      (await within(row).findByText(name)).nextElementSibling?.textContent;
    expect(await said(without, "Exam period")).toBe("not found");
    expect(await said(with_, "Exam period")).toMatch(/ – /);
    expect(await said(with_, "Final exam")).toBe("Mon, Dec 14");
  });

  it("says in the list that a reading week is the school calendar's", async () => {
    const api = await batchApi();
    const real = api.courseCalendar.bind(api);
    vi.spyOn(api, "courseCalendar").mockImplementation(async (id) => {
      const view = await real(id);
      const proposals = view.proposals.map((p) => ({
        ...p,
        dates: p.dates.map((d) =>
          d.kind === "break_span" ? { ...d, evidence: [], from_institution: true } : d,
        ),
      }));
      return { ...view, proposals };
    });
    const { rows } = await readAll(api);
    const row = within(rows()[0] as HTMLElement);
    await row.findByRole("checkbox");
    expect(row.getByText("Breaks").nextElementSibling).toHaveTextContent(
      /^Reading week: .*, from the university's calendar$/,
    );
  });

  it("accepts only the ticked courses", async () => {
    const api = await batchApi();
    const accepted = vi.spyOn(api, "acceptPassingProposals");
    const { user, region, rows } = await readAll(api);
    const row = rows()[1] as HTMLElement;
    await user.click(await within(row).findByRole("checkbox"));
    // Ticked by mistake: taken back.
    const first = await within(rows()[0] as HTMLElement).findByRole("checkbox");
    await user.click(first);
    await user.click(first);
    await user.click(within(region).getByRole("button", { name: "Accept the ticked ones" }));
    expect(await within(region).findByText("Dates accepted for 1 course.")).toBeInTheDocument();
    expect(accepted).toHaveBeenCalledTimes(1);
    expect(accepted.mock.calls[0]?.[0]).toHaveLength(1);
    expect(within(row).getByText("Dates accepted")).toBeInTheDocument();
    expect(within(row).queryByRole("checkbox")).toBeNull();
    expect(within(rows()[0] as HTMLElement).getByRole("checkbox")).not.toBeChecked();
  });

  it("says what an outline doesn't show, and gives that course no box", async () => {
    const api = await batchApi();
    const real = api.courseCalendar;
    const offers = await api.syllabusReadingOffers();
    const open = offers[0]?.course_id as string;
    api.courseCalendar = vi.fn(async (id) => {
      const view = await real(id);
      if (id !== open) return view;
      const what = { code: "final_exam" as const, segment: 0, date: "2026-12-14", evidence: [] };
      const proposals = view.proposals.map((p) => ({ ...p, passing: false, not_shown: [what] }));
      return { ...view, proposals };
    });
    const { rows } = await readAll(api);
    const row = rows()[0] as HTMLElement;
    expect(
      await within(row).findByText("The outline doesn't show that Dec 14, 2026 is the final exam."),
    ).toBeInTheDocument();
    expect(within(row).getByText(/^Dates found, but the outline doesn't show all/)).toBeVisible();
    expect(within(row).getByText("First class")).toBeInTheDocument();
    expect(within(row).queryByRole("checkbox")).toBeNull();
    expect(await within(rows()[1] as HTMLElement).findByRole("checkbox")).toBeInTheDocument();
  });

  it("says which material lost the words of a course's dates, and gives it no box", async () => {
    const api = await batchApi();
    const { rows, queryClient } = await readAll(api);
    const row = rows()[0] as HTMLElement;
    expect(await within(row).findByRole("checkbox")).toBeInTheDocument();
    // The outline is changed while the list is open.
    const real = api.courseCalendar;
    api.courseCalendar = vi.fn(async (id) => {
      const view = await real(id);
      if (id !== FITTED) return view;
      const lost = { passing: false, lost_quotes_in: ["Course outline"] };
      return { ...view, proposals: view.proposals.map((p) => ({ ...p, ...lost })) };
    });
    await act(() => queryClient.invalidateQueries());
    expect(
      await within(row).findByText(
        "Some quoted words can't be found in Course outline any more, so these dates may be out of date.",
      ),
    ).toBeInTheDocument();
    expect(within(row).queryByRole("checkbox")).toBeNull();
    expect(within(rows()[1] as HTMLElement).getByRole("checkbox")).toBeInTheDocument();
  });

  it("says in the list that a question waits, and what isn't one", async () => {
    const quoted = { material_id: "note", title: "No exam", quote: "There is no final exam." };
    const api = await batchApi();
    const real = api.courseCalendar;
    api.courseCalendar = vi.fn(async (id) => {
      const view = await real(id);
      const proposals = view.proposals.map((p) => {
        const [first, ...others] = p.dates;
        if (!first) return p;
        const other = { date: "2026-12-16", label: "", evidence: [] };
        const asked: DateKind = "final_exam";
        const dates = [...p.dates, { ...first, kind: asked, alternatives: [other] }];
        // Materials that agree on when the exams end: their first day is no question.
        const exams = [first, ...others].map((d) =>
          d.kind === "exam_period" ? { ...d, alternatives: [{ ...d, date: d.end ?? d.date }] } : d,
        );
        const no_final_exam = id === FITTED ? [] : [{ ...quoted, derived: false }];
        const calendar = { ...p.calendar, final_exam_on: "2026-12-14" };
        return {
          ...p,
          calendar,
          passing: false,
          dates: id === FITTED ? dates : exams,
          no_final_exam,
        };
      });
      return { ...view, proposals };
    });
    const { rows } = await readAll(api);
    const [open, exam] = rows().map((row) => within(row)) as [Row, Row];
    const question = "The materials give different dates: there is a question to answer.";
    expect(await open.findByText(question)).toBeInTheDocument();
    expect(
      await exam.findByText(/^Exam period: The materials give different first days for this, and /),
    ).toBeInTheDocument();
    expect(exam.queryByText(question)).toBeNull();
    const none = "An announcement says that this course has no final exam.";
    expect(exam.getByText(none)).toBeInTheDocument();
    expect(open.queryByText(none)).toBeNull();
    // Which day the exam is on is what the open one asks.
    expect(exam.getByText("Final exam")).toBeInTheDocument();
    expect(open.queryByText("Final exam")).toBeNull();
  });

  it.each([
    ["is replaced", { id: 9001 }],
    ["stops passing", { passing: false }],
  ])("leaves out a ticked proposal that %s while the list is open", async (_, change) => {
    const api = await batchApi();
    const accepted = vi.spyOn(api, "acceptPassingProposals");
    const { user, region, rows, queryClient } = await readAll(api);
    const [first, second] = rows() as [HTMLElement, HTMLElement];
    await user.click(await within(first).findByRole("checkbox"));
    const button = within(region).getByRole("button", { name: "Accept the ticked ones" });
    expect(button).not.toHaveAttribute("aria-disabled");

    const real = api.courseCalendar;
    api.courseCalendar = vi.fn(async (id) => {
      const view = await real(id);
      if (id !== FITTED) return view;
      return { ...view, proposals: view.proposals.map((p) => ({ ...p, ...change })) };
    });
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(within(first).queryByRole("checkbox")).toBeNull());

    // Nothing that can be seen is ticked.
    expect(button).toHaveAttribute("aria-disabled", "true");
    await user.click(button);
    expect(accepted).not.toHaveBeenCalled();
    await user.click(within(second).getByRole("checkbox"));
    await user.click(button);
    expect(await within(region).findByText("Dates accepted for 1 course.")).toBeInTheDocument();
    expect(accepted.mock.calls.map(([ids]) => ids.length)).toEqual([1]);
    expect(within(second).getByText("Dates accepted")).toBeInTheDocument();
    expect(within(region).queryByRole("alert")).toBeNull();
  });

  it("goes away for two weeks with Not now, and focus moves to the heading", async () => {
    const api = await mockApi();
    const snooze = vi.spyOn(api, "snoozeCalendarOffers");
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    await user.click(
      within(region).getByRole("button", { name: "Not now: reading syllabi with AI" }),
    );
    expect(await screen.findByText("We'll offer it again in two weeks.")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "Read syllabi with AI" })).toBeNull(),
    );
    expect(screen.getByRole("heading", { level: 1 })).toHaveFocus();
    expect(snooze).toHaveBeenCalledTimes(1);
    // The facade offers none of them now, on the card and at startup alike.
    expect(await api.syllabusReadingOffers()).toEqual([]);
    expect((await api.startupTasks()).calendar_offers_total).toBe(0);
  });

  it("stops the rest when asked", async () => {
    const api = await batchApi();
    const offers = await api.syllabusReadingOffers();
    const real = api.readCourseCalendars;
    let release = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    api.readCourseCalendars = vi.fn(async (ids, batchId, options, onEvent) => {
      onEvent({ type: "course_started", course_id: ids[0] as string, index: 0, total: ids.length });
      await gate;
      return real(ids, batchId, options, onEvent);
    });
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(
      await within(region).findByText(new RegExp(`^Reading 1 of ${offers.length} · `)),
    ).toBeInTheDocument();

    await user.click(within(region).getByRole("button", { name: "Stop the rest" }));
    release();
    expect(await within(region).findByText(/^Stopped\. 0 courses have dates/)).toBeInTheDocument();
  });

  it("isn't stopped by one course whose own reading was", async () => {
    const api = await batchApi();
    const offers = await api.syllabusReadingOffers();
    const real = api.readCourseCalendars;
    // Its AI access goes off while it is read: only its own reading ends.
    const read = vi.fn<typeof real>(async (ids, batchId, options, onEvent) => {
      let turnedOff: Promise<unknown> | null = null;
      const outcomes = await real(ids, batchId, options, (event) => {
        if (event.type === "gen" && event.event.type === "started" && !turnedOff) {
          turnedOff = api.setCourseAiAccess(event.course_id, false);
        }
        onEvent(event);
      });
      await turnedOff;
      return outcomes;
    });
    api.readCourseCalendars = read;
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const start = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
    await user.click(start);

    expect(
      await within(region).findByText(new RegExp(`^Done: ${offers.length - 1} courses? ha`)),
    ).toBeInTheDocument();
    const rows = rowsOf(region);
    expect(rows).toHaveLength(offers.length);
    expect(rows.map((row) => /Stopped before it was done$/.test(row.textContent ?? ""))).toEqual(
      offers.map((_, index) => index === 0),
    );
    expect(within(region).queryByText(/^Stopped\./)).toBeNull();
  });

  it("is stopped when the last course's reading is the one stopped", async () => {
    const api = await batchApi();
    const real = api.readCourseCalendars;
    let release = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    api.readCourseCalendars = vi.fn<typeof real>(async (ids) => {
      await gate;
      return ids.map((course_id) => ({ course_id, passing: false, error: "cancelled" }));
    });
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const start = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
    await user.click(start);
    await user.click(await within(region).findByRole("button", { name: "Stop the rest" }));
    release();
    expect(await within(region).findByText(/^Stopped\. 0 courses/)).toBeInTheDocument();
  });

  it("goes on past a course whose answer changed as it was started, and says so", async () => {
    const api = await batchApi();
    const offers = await api.syllabusReadingOffers();
    const real = api.readCourseCalendars;
    // Taken back elsewhere after the card was shown: the gate holds it.
    api.readCourseCalendars = vi.fn<typeof real>(async (...args) => {
      await api.setCourseMaterialSharing(UNLABELLED, "unanswered");
      return real(...args);
    });
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(
      await within(region).findByText(new RegExp(`^Done: ${offers.length - 1} courses? ha`)),
    ).toBeInTheDocument();
    const held = within(region)
      .getAllByRole("listitem")
      .filter((row) => /^.*You haven't said whether this course's/.test(row.textContent ?? ""));
    expect(held.map((row) => within(row).getByRole("link").textContent)).toEqual([
      expect.stringMatching(/^DEM240/),
    ]);
  });

  it("says when the batch itself failed", async () => {
    const api = await batchApi();
    api.readCourseCalendars = vi.fn(async (ids, _batchId, _options, onEvent) => {
      const course = ids[0] as string;
      onEvent({ type: "course_started", course_id: course, index: 0, total: ids.length });
      throw new ApiError("internal", "The store is busy.");
    });
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(await within(region).findByText("The syllabi couldn't be read")).toBeInTheDocument();
    expect(within(region).getByRole("alert")).toHaveTextContent("Something unexpected went wrong.");

    // Back to what it offers.
    within(region).getByRole("button", { name: "Start over" }).focus();
    await user.keyboard("{Enter}");
    expect(within(region).queryByRole("alert")).toBeNull();
    expect(within(region).getByRole("heading", { name: "Read syllabi with AI" })).toHaveFocus();
    expect(
      await within(region).findByRole("button", { name: /^Read syllabi for/ }),
    ).toBeInTheDocument();
  });

  /** Reads both courses with these ends instead of the mock's own. */
  async function ended(...ends: Partial<CalendarRunOutcome>[]) {
    const api = await batchApi();
    api.readCourseCalendars = vi.fn(async (ids: string[]) =>
      ids.map((course_id, i) => ({ course_id, passing: false, ...ends[i] })),
    );
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    await within(region).findByRole("button", { name: "Done" });
    return { region, said: rowsOf(region).map((row) => row.querySelector("p")?.textContent) };
  }

  it("says once why a batch ended early, and which courses it didn't try", async () => {
    const { region, said } = await ended(
      { error: "model", model_error: "auth_rejected" },
      { not_tried: true },
    );
    // The first one was tried.
    expect(
      within(region).getByText(
        "Ended early. 0 courses have dates to check; not every course was tried.",
      ),
    ).toBeInTheDocument();
    const { modelError } = en;
    expect(within(region).getAllByText(modelError.auth_rejected)).toHaveLength(1);
    expect(said).toEqual(["Couldn't be read", "Not tried"]);
  });

  it("says on each course why it wasn't read", async () => {
    const { region, said } = await ended(
      { error: "model", model_error: "rate_limited", retry_after_secs: 20 },
      { error: "model", model_error: "bad_output" },
    );
    expect(within(region).getByText(/^Done: 0 courses have dates/)).toBeInTheDocument();
    expect(said).toEqual([
      "Couldn't be read. The provider is limiting requests. Try again in 20 s.",
      expect.stringMatching(/^No dates found: /),
    ]);
  });

  it("goes on while the student is on another page, and keeps its list and its ticks", async () => {
    const api = await batchApi();
    let finish = () => {};
    const real = api.readCourseCalendars.bind(api);
    const start = vi.fn<typeof real>(async (ids, batchId, options, onEvent) => {
      onEvent({ type: "course_started", course_id: FITTED, index: 0, total: ids.length });
      await new Promise<void>((resolve) => {
        finish = resolve;
      });
      return real(ids, batchId, options, onEvent);
    });
    api.readCourseCalendars = start;
    const { user, router } = renderRoute(paths.courses, { api });
    const card = async () =>
      within(await screen.findByRole("region", { name: "Read syllabi with AI" }));
    const read = await (await card()).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);

    // The page of a course in it says so, instead of reading it a second time.
    const timeline = async (courseId: string) => {
      await act(() => router.navigate(`${paths.course(courseId)}?tab=timeline`));
      return within(await screen.findByRole("region", { name: "Read with AI" }));
    };
    const one = await timeline(UNLABELLED);
    expect(
      one.getByText(/^This course is part of the reading you started on the Courses page\./),
    ).toBeVisible();
    expect(one.queryByRole("button", { name: "Read the syllabus with AI" })).toBeNull();
    await user.click(one.getByRole("link", { name: "See how far it is" }));
    expect((await card()).getByText(/^Reading 1 of 2 · DEM332/)).toBeInTheDocument();
    expect((await card()).getByRole("button", { name: "Stop the rest" })).toBeInTheDocument();
    expect((await card()).queryByRole("button", { name: /^Read syllabi for/ })).toBeNull();

    await timeline(FITTED);
    await act(async () => finish());
    await act(() => router.navigate(paths.courses));
    expect(await (await card()).findByText(/^Done: 2 courses/)).toBeInTheDocument();
    await user.click((await (await card()).findAllByRole("checkbox"))[1] as HTMLElement);

    // One is accepted and the other dismissed on its own page; the list knows it.
    await timeline(FITTED);
    await user.click(await screen.findByRole("button", { name: "Accept" }));
    await screen.findByText("Dates accepted");
    await act(() => router.navigate(paths.courses));
    const list = async () => rowsOf(await screen.findByRole("region", { name: /^Read syllabi/ }));
    await waitFor(async () =>
      expect(within((await list())[0] as HTMLElement).getByText("Dates accepted")).toBeVisible(),
    );
    const second = within((await list())[1] as HTMLElement);
    expect(await second.findByRole("checkbox")).toBeChecked();
    await timeline(UNLABELLED);
    await user.click(await screen.findByRole("button", { name: "Dismiss" }));
    await act(() => router.navigate(paths.courses));
    await waitFor(async () =>
      expect(
        within((await list())[1] as HTMLElement).getByText(/^These dates aren't waiting any more/),
      ).toBeVisible(),
    );
    expect((await card()).queryByRole("checkbox")).toBeNull();
    expect((await card()).queryByRole("button", { name: "Accept the ticked ones" })).toBeNull();
    expect(start).toHaveBeenCalledTimes(1);

    (await card()).getByRole("button", { name: "Done" }).focus();
    await user.keyboard("{Enter}");
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Done" })).not.toBeInTheDocument(),
    );
    expect(document.activeElement).not.toBe(document.body);
  });

  /** A promise that ends when it is told to. */
  function gate() {
    let open = () => {};
    const opened = new Promise<void>((resolve) => {
      open = resolve;
    });
    return { open: () => open(), opened };
  }

  /** Starts the batch from the Courses page, and opens the Timeline tab of its first course. */
  async function startAndOpenFirst(api: Awaited<ReturnType<typeof mockApi>>) {
    const opened = renderRoute(paths.courses, { api });
    const { user, router } = opened;
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    await act(() => router.navigate(`${paths.course(FITTED)}?tab=timeline`));
    const section = within(await screen.findByRole("region", { name: "Read with AI" }));
    return { ...opened, section };
  }

  const IN_BATCH = /^This course is part of the reading you started on the Courses page\./;

  /** Each course of the batch is read once its gate is open. */
  function gatedReadings(api: Awaited<ReturnType<typeof mockApi>>) {
    const [first, second] = [gate(), gate()];
    const real = api.readCourseCalendars.bind(api);
    api.readCourseCalendars = async (ids, batchId, options, onEvent) => {
      onEvent({ type: "course_started", course_id: FITTED, index: 0, total: ids.length });
      await first.opened;
      const [done] = await real([FITTED], batchId, options, onEvent);
      onEvent({ type: "course_started", course_id: UNLABELLED, index: 1, total: ids.length });
      await second.opened;
      return [
        done,
        ...(await real([UNLABELLED], batchId, options, onEvent)),
      ] as CalendarRunOutcome[];
    };
    return { first, second };
  }

  it("shows a course's dates on its open page before it offers the reading there again", async () => {
    const api = await batchApi();
    const { first, second } = gatedReadings(api);
    const { router, section } = await startAndOpenFirst(api);
    expect(section.getByText(IN_BATCH)).toBeVisible();
    expect(screen.queryByRole("region", { name: "Proposed dates" })).toBeNull();

    // It is done, and the batch goes on with the second: what was found takes its time.
    const calendar = api.courseCalendar.bind(api);
    const shown = gate();
    const asked = vi.fn(calendar).mockImplementation(async (id) => {
      const view = await calendar(id);
      await shown.opened;
      return view;
    });
    api.courseCalendar = asked;
    await act(async () => first.open());
    await waitFor(() => expect(asked).toHaveBeenCalledWith(FITTED));
    expect(section.getByText(IN_BATCH)).toBeVisible();
    expect(section.queryByRole("button", { name: "Read the syllabus with AI" })).toBeNull();

    await act(async () => shown.open());
    const proposals = await screen.findByRole("region", { name: "Proposed dates" });
    expect(within(proposals).getByText("Dates read from the syllabus by AI")).toBeInTheDocument();
    await waitFor(() => expect(section.queryByText(IN_BATCH)).toBeNull());

    // The batch still runs, and ends with both.
    await act(() => router.navigate(paths.courses));
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    expect(within(region).getByText(/^Reading 2 of 2 · DEM240/)).toBeInTheDocument();
    await act(async () => second.open());
    expect(await within(region).findByText(/^Done: 2 courses/)).toBeInTheDocument();
    expect(rowsOf(region)).toHaveLength(2);
  });

  it("doesn't offer the reading again while the dates it found can't be shown", async () => {
    const api = await batchApi();
    const { first, second } = gatedReadings(api);
    const { queryClient, section } = await startAndOpenFirst(api);
    const calendar = api.courseCalendar;
    api.courseCalendar = async () => {
      throw new ApiError("internal", "The store is busy.");
    };
    await act(async () => first.open());
    const shown = () => queryClient.getQueryState(proposalKeys.courseCalendar(FITTED))?.status;
    await waitFor(() => expect(shown()).toBe("error"));
    await act(async () => {});
    expect(section.getByText(IN_BATCH)).toBeVisible();
    expect(section.queryByRole("button", { name: "Read the syllabus with AI" })).toBeNull();

    // The end of the batch asks for them once more.
    api.courseCalendar = calendar;
    await act(async () => second.open());
    expect(await screen.findByRole("region", { name: "Proposed dates" })).toBeInTheDocument();
    await waitFor(() => expect(section.queryByText(IN_BATCH)).toBeNull());
  });

  it("gives a late answer to no later batch, and keeps what a stopped one had read", async () => {
    const api = await batchApi();
    const [done, failed, stopped] = [gate(), gate(), gate()];
    const runs: string[] = [];
    api.readCourseCalendars = async (ids, batchId, _options, onEvent) => {
      const again = runs.push(batchId) > 1;
      onEvent({ type: "course_started", course_id: FITTED, index: 0, total: ids.length });
      await (again ? stopped : done).opened;
      onEvent({ type: "course_finished", outcome: { course_id: FITTED, passing: false } });
      if (again) throw new ApiError("cancelled", "Stopped");
      await failed.opened;
      throw new ApiError("internal", "The store is busy.");
    };
    const { user, router } = await startAndOpenFirst(api);
    // What the page asks for when its course is done comes after that batch has failed.
    const calendar = api.courseCalendar.bind(api);
    const shown = gate();
    const asked = vi.fn(async (id: string) => {
      await shown.opened;
      return calendar(id);
    });
    api.courseCalendar = asked;
    await act(async () => done.open());
    await waitFor(() => expect(asked).toHaveBeenCalledWith(FITTED));
    await act(() => router.navigate(paths.courses));
    await act(async () => failed.open());
    const region = within(await screen.findByRole("region", { name: "Read syllabi with AI" }));
    await user.click(await region.findByRole("button", { name: "Start over" }));
    const read = await region.findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(runs).toHaveLength(2);
    await act(async () => shown.open());
    const batch = () => useCalendarReadings.getState().batch;
    expect(batch()).toMatchObject({ phase: "running", id: runs[1], outcomes: [] });

    await act(async () => stopped.open());
    expect(await region.findByText(/^Stopped\./)).toBeInTheDocument();
    expect(batch()).toMatchObject({ phase: "finished", outcomes: [{ course_id: FITTED }] });
  });

  it("forgets how an earlier reading of a course ended once the batch reads it", async () => {
    const api = await batchApi();
    const single = gate();
    api.readCourseCalendar = async () => {
      await single.opened;
      throw new ApiError("model", "Too late.", { model_error: "timeout" });
    };
    const { user, section, router } = await openReading(FITTED, api);
    await user.click(within(section).getByRole("button", { name: "Read the syllabus with AI" }));
    // It fails while the student is elsewhere.
    await act(() => router.navigate(paths.courses));
    await act(async () => single.open());
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: "Read syllabi for 2 courses" });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    expect(useCalendarReadings.getState().single[FITTED]?.phase).toBe("failed");
    await user.click(read);
    await within(region).findByText(/^Done: 2 courses/);

    await act(() => router.navigate(`${paths.course(FITTED)}?tab=timeline`));
    const page = within(await screen.findByRole("region", { name: "Read with AI" }));
    expect(await screen.findByRole("region", { name: "Proposed dates" })).toBeInTheDocument();
    expect(page.queryByRole("alert")).toBeNull();
    expect(page.queryByText("The syllabus couldn't be read")).toBeNull();
  });

  it("still lists a course that was removed meanwhile, and accepts the others", async () => {
    const api = await batchApi();
    const { user, queryClient, region, rows } = await readAll(api);
    for (const box of await within(region).findAllByRole("checkbox")) await user.click(box);
    const real = api.courseCalendar.bind(api);
    const gone = new ApiError("not_found", "No such course.");
    const courses = await api.listCourses();
    api.courseCalendar = async (id) => {
      if (id === FITTED) throw gone;
      return real(id);
    };
    api.listCourses = async () => courses.filter((c) => c.course.id !== FITTED);
    const accepted = vi.spyOn(api, "acceptPassingProposals");
    await act(() => queryClient.invalidateQueries());

    const first = rows()[0] as HTMLElement;
    expect(await within(first).findByText("This course was removed.")).toBeInTheDocument();
    expect(first).toHaveTextContent(/^DEM332/);
    expect(within(first).queryByRole("link")).toBeNull();
    expect(within(first).queryByRole("checkbox")).toBeNull();
    await user.click(within(region).getByRole("button", { name: "Accept the ticked ones" }));
    expect(await within(region).findByText("Dates accepted for 1 course.")).toBeInTheDocument();
    expect(accepted.mock.calls.map(([ids]) => ids.length)).toEqual([1]);
  });

  it("says that a course without dates was removed, too", async () => {
    const api = await batchApi();
    const read = api.readCourseCalendars.bind(api);
    api.readCourseCalendars = async (...args) =>
      (await read(...args)).map((o) =>
        o.course_id === FITTED ? { ...o, proposal_id: null, error: "cancelled" as const } : o,
      );
    const { queryClient, rows } = await readAll(api);
    const first = within(rows()[0] as HTMLElement);
    expect(first.getByRole("link", { name: /^DEM332/ })).toBeInTheDocument();
    const courses = await api.listCourses();
    api.listCourses = async () => courses.filter((c) => c.course.id !== FITTED);
    await act(() => queryClient.invalidateQueries());
    expect(await first.findByText("This course was removed.")).toBeInTheDocument();
    expect(first.queryByRole("link")).toBeNull();
  });

  it("doesn't take a course's dates from before the batch for what became of them", async () => {
    const api = await batchApi();
    const { user, router } = renderRoute(`${paths.course(FITTED)}?tab=timeline`, { api });
    await screen.findByRole("region", { name: "Read with AI" });
    await act(() => router.navigate(paths.courses));
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    // What the course says now takes its time.
    api.courseCalendar = () => new Promise(() => {});
    await user.click(read);
    await within(region).findByText(/^Done:/);
    const found = "Dates found. Compare them with your outline.";
    expect(within(rowsOf(region)[0] as HTMLElement).getByText(found)).toBeInTheDocument();
  });

  it("keeps the dates in its list when the computer's clock is set back", async () => {
    const api = await batchApi();
    const { queryClient, region } = await readAll(api);
    expect(await within(region).findAllByRole("checkbox")).toHaveLength(2);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockImplementation(() => now - 3_600_000);
    await act(() => queryClient.invalidateQueries());
    clock.mockRestore();
    expect(within(region).getAllByRole("checkbox")).toHaveLength(2);
  });
});
