import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { GenEvent } from "@/api/ai";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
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
async function mockApi(scenario: "proposals" | "ai-errors" = "proposals") {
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
    "There's no readable outline or schedule yet. Download the outline file, or tick a material below.";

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

    renderRoute("/courses", { api });
    await screen.findByRole("heading", { level: 2, name: "This week" });
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "Read syllabi with AI" })).toBeNull(),
    );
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

describe("Read syllabi for N courses", () => {
  it("reads each offered course, lists the outcomes and accepts the passing ones", async () => {
    const api = await mockApi();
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
    const rows = within(region).getAllByRole("listitem");
    expect(rows).toHaveLength(offers.length);
    expect(within(rows[0] as HTMLElement).getByRole("link")).toHaveAttribute(
      "href",
      expect.stringContaining("tab=timeline"),
    );

    const accept = within(region).getByRole("button", { name: /^Accept the \d+ that passed/ });
    await user.click(accept);
    expect(await within(region).findByText(/^Dates accepted for \d+ course/)).toBeInTheDocument();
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
    const api = await mockApi();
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
    const api = await mockApi();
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
    const rows = within(region).getAllByRole("listitem");
    expect(rows).toHaveLength(offers.length);
    expect(rows.map((row) => /Stopped before it was done$/.test(row.textContent ?? ""))).toEqual(
      offers.map((_, index) => index === 0),
    );
    expect(within(region).queryByText(/^Stopped\./)).toBeNull();
  });

  it("is stopped when the last course's reading is the one stopped", async () => {
    const api = await mockApi();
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
    const api = await mockApi();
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
    const api = await mockApi();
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
  });
});
