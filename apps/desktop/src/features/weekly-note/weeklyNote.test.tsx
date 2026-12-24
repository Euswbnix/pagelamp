import { act, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { aiKeys } from "@/api/ai-queries";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { queryKeys } from "@/api/queries";
import { createQueryClient } from "@/app/Providers";
import { formatIsoDate, todayIso } from "@/lib/format";
import { paths } from "@/lib/routes";
import { renderRoute } from "@/test/render";
import { useNoteRunStore } from "./useWeeklyNote";

const MONDAY = new Date(2026, 8, 28, 10, 0); // Monday 2026-09-28
const TUESDAY = new Date(2026, 8, 29, 10, 0);

const isoDate = (day: Date) =>
  [day.getFullYear(), day.getMonth() + 1, day.getDate()]
    .map((part) => String(part).padStart(2, "0"))
    .join("-");

function mockApi(options: Parameters<typeof createMockApi>[0] = {}) {
  return createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key", ...options });
}

async function card() {
  return screen.findByRole("region", { name: "Weekly note" });
}

/** Write, once the estimate has come back. */
async function writeButton(name = "Write my weekly note") {
  const button = await within(await card()).findByRole("button", { name });
  await waitFor(() => expect(button).not.toHaveAttribute("aria-disabled"));
  return button;
}

/** OpenAI with a key, its disclosure read, chosen for the weekly note. */
async function withNoteModel(api: ReturnType<typeof createMockApi>, model = "gpt-5.4-mini") {
  const openai = { kind: "provider", provider_id: "openai" } as const;
  await api.addModelProvider("openai", null, "sk-demo-key-7731");
  const version = (await api.aiStatus()).backends[0]?.disclosure.version ?? 0;
  await api.acknowledgeAiDisclosure(openai, version);
  await api.setFeatureModel("weekly_note", {
    backend: openai,
    model,
    effort: "lowest",
  });
}

describe("Courses → Weekly note", () => {
  it("says before the click when there's nothing to write about", async () => {
    const api = mockApi({ scenario: "all-past", now: () => TUESDAY });
    await withNoteModel(api);
    const write = vi.spyOn(api, "writeWeeklyNote");
    renderRoute("/courses", { api });
    const region = await card();
    expect(await within(region).findByText(/nothing to write about yet/)).toBeInTheDocument();
    expect(within(region).getByRole("button", { name: "Write my weekly note" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    expect(within(region).queryByText(/Please check what you entered/)).toBeNull();
    expect(write).not.toHaveBeenCalled();
  });

  it("reads its estimate again when the window comes back (a sync elsewhere filled the days)", async () => {
    const api = mockApi({ scenario: "all-past", now: () => TUESDAY });
    await withNoteModel(api);
    renderRoute("/courses", { api });
    const region = await card();
    await within(region).findByText(/nothing to write about yet/);
    // Elsewhere, a course counts as current again.
    const [course] = await api.listCourses();
    if (!course) throw new Error("all-past has courses");
    await api.keepCourseCurrent(course.course.id, null);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(await writeButton()).toBeInTheDocument();
    expect(within(region).queryByText(/nothing to write about yet/)).toBeNull();
  });

  it("sits between the week's deadlines and the study plan", async () => {
    renderRoute("/courses", { api: mockApi({ now: () => TUESDAY }) });
    await card();
    const titles = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
    const week = titles.findIndex((t) => /This week/.test(t ?? ""));
    const note = titles.indexOf("Weekly note");
    const plan = titles.findIndex((t) => /study plan/i.test(t ?? ""));
    expect(week).toBeGreaterThanOrEqual(0);
    expect(note).toBeGreaterThan(week);
    expect(plan).toBeGreaterThan(note);
  });

  it("writes a note with ≈ $x first, Stop while it runs, then the note with its focus", async () => {
    const api = mockApi({ syncStepMs: 100, now: () => TUESDAY });
    const write = vi.spyOn(api, "writeWeeklyNote");
    const { user } = renderRoute("/courses", { api });
    const button = await writeButton();
    expect(button).toHaveAccessibleDescription(/≈/);
    await user.click(button);
    const stop = await screen.findByRole("button", { name: "Stop" });
    await waitFor(() => expect(stop).toHaveFocus());
    expect(stop).toHaveAccessibleDescription(/doesn't stop it/);
    const note = await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    await waitFor(() => expect(note).toHaveFocus());
    expect(write).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ automatic: false, override_budget: false, ui_language: "en" }),
      expect.any(Function),
    );
    expect(within(note).getByRole("heading", { name: "Focus on" })).toBeInTheDocument();
    expect(within(note).getAllByRole("listitem").length).toBeGreaterThan(0);
    expect(within(note).getByText(/^AI-generated · /)).toBeInTheDocument();
    expect(screen.getByText("Your weekly note is ready.")).toHaveAttribute("role", "status");
  });

  it("says Ollama here didn't answer when it isn't running", async () => {
    const api = mockApi({ scenario: "ai-local", now: () => TUESDAY });
    // The run asks Ollama where its model runs first, and Ollama doesn't answer.
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("model", "Couldn't reach Ollama.", { model_error: "network" }),
    );
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    expect(
      await within(await card()).findByText(
        "Ollama on this computer didn't answer. Is it running?",
      ),
    ).toBeInTheDocument();
  });

  it("says a failure as of the run, whatever the note's model is changed to after it", async () => {
    const api = mockApi({ scenario: "ai-local", now: () => TUESDAY });
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("model", "Couldn't reach Ollama.", { model_error: "network" }),
    );
    const { user, queryClient } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    const said = "Ollama on this computer didn't answer. Is it running?";
    expect(await within(await card()).findByText(said)).toBeInTheDocument();
    // The note's model moves to a provider in the cloud (in Settings): the failure stays Ollama's.
    await api.addModelProvider("openai", null, "sk-demo-000000000000007Qx2");
    const [facts] = await api.modelDisclosure({ kind: "provider", provider_id: "openai" }, false);
    await api.acknowledgeModelDisclosure(
      { kind: "provider", provider_id: "openai" },
      false,
      facts.version,
    );
    await api.setFeatureModel("weekly_note", {
      backend: { kind: "provider", provider_id: "openai" },
      model: "gpt-6-luna",
      effort: "lowest",
    });
    await act(() => queryClient.invalidateQueries());
    expect(within(await card()).getByText(said)).toBeInTheDocument();
  });

  it("names the server the run went to, though the note's model changed while it ran", async () => {
    const api = mockApi({ scenario: "ai-local", now: () => TUESDAY });
    let fail: (error: unknown) => void = () => {};
    const write = vi
      .spyOn(api, "writeWeeklyNote")
      .mockImplementation(() => new Promise((_, reject) => (fail = reject)));
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await waitFor(() => expect(write).toHaveBeenCalled());
    // Moved to a provider in the cloud (in Settings) while Ollama is asked.
    await api.addModelProvider("openai", null, "sk-demo-000000000000007Qx2");
    const [facts] = await api.modelDisclosure({ kind: "provider", provider_id: "openai" }, false);
    await api.acknowledgeModelDisclosure(
      { kind: "provider", provider_id: "openai" },
      false,
      facts.version,
    );
    await api.setFeatureModel("weekly_note", {
      backend: { kind: "provider", provider_id: "openai" },
      model: "gpt-6-luna",
      effort: "lowest",
    });
    act(() => fail(new ApiError("model", "Couldn't reach Ollama.", { model_error: "network" })));
    expect(
      await within(await card()).findByText(
        "Ollama on this computer didn't answer. Is it running?",
      ),
    ).toBeInTheDocument();
  });

  it("says a server here that was slow once the run started as slow, not as not running", async () => {
    const api = mockApi({ scenario: "ai-local", now: () => TUESDAY });
    vi.spyOn(api, "writeWeeklyNote").mockImplementation(async (id, _options, onEvent) => {
      onEvent({
        type: "started",
        generation_id: id,
        backend_label: "Ollama",
        model: "qwen3.5:9b",
        on_device: true,
      });
      throw new ApiError("model", "The model took too long.", { model_error: "timeout" });
    });
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    expect(
      await within(await card()).findByText("The model took too long to answer."),
    ).toBeInTheDocument();
  });

  it("keeps a note being read open when Monday's run takes Generate's place", async () => {
    const api = mockApi({ scenario: "ai-disclosure-changed", now: () => TUESDAY });
    const { user } = renderRoute("/courses", { api });
    await user.click(await within(await card()).findByRole("button", { name: "Read it now" }));
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses Anthropic" });
    // The app starts Monday's note meanwhile: its progress replaces Generate.
    act(() =>
      useNoteRunStore.getState().setRun({
        phase: "running",
        id: "monday",
        automatic: true,
        backend: null,
        model: null,
        stage: null,
        stopping: false,
      }),
    );
    const region = screen.getByRole("region", { name: "Weekly note", hidden: true });
    expect(within(region).queryByRole("button", { name: "Read it now", hidden: true })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Before PageLamp uses Anthropic" })).toBe(sheet);
    // Read and accepted: with Generate gone, focus goes back to the card's controls.
    for (const box of within(sheet).getAllByRole("checkbox")) await user.click(box);
    await user.click(within(sheet).getByRole("button", { name: "Turn on Anthropic" }));
    const stop = await screen.findByRole("button", { name: "Stop" });
    await waitFor(() => expect(stop.closest('[tabindex="-1"]')).toHaveFocus());
  });

  it("says a server here's other failures as they are", async () => {
    const api = mockApi({ scenario: "ai-local", now: () => TUESDAY });
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("model", "The answer had the wrong shape.", { model_error: "bad_output" }),
    );
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    expect(
      await within(await card()).findByText("The model's answer didn't have the expected shape."),
    ).toBeInTheDocument();
  });

  it("says a provider off this computer couldn't be reached as any run's failure", async () => {
    const api = mockApi({ now: () => TUESDAY });
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("model", "Couldn't reach the provider.", { model_error: "network" }),
    );
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    expect(
      await within(await card()).findByText(
        "Couldn't reach the provider. Check your connection and the address.",
      ),
    ).toBeInTheDocument();
  });

  it("keeps a run going when the student leaves the page; only Stop stops it", async () => {
    const api = mockApi({ syncStepMs: 150, now: () => TUESDAY });
    const cancel = vi.spyOn(api, "cancelGeneration");
    const { user, router } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await screen.findByRole("button", { name: "Stop" });
    await act(() => router.navigate(paths.settings));
    await act(() => router.navigate(paths.courses));
    expect(cancel).not.toHaveBeenCalled();
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    expect(await api.weeklyNotes()).toHaveLength(1);
  });

  it("a run that is no longer the app's run changes nothing when it ends", async () => {
    const api = mockApi({ syncStepMs: 100, now: () => TUESDAY });
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await screen.findByRole("button", { name: "Stop" });
    // The run store starts over (as it does between tests) while that run goes on.
    act(() => useNoteRunStore.setState({ run: { phase: "idle" }, automaticProblem: null }));
    // The run ends and its note is saved (the list shows it)...
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    // ...but it doesn't become the store's run again.
    expect(useNoteRunStore.getState().run).toEqual({ phase: "idle" });
    expect(screen.queryByText("Your weekly note is ready.")).toBeNull();
  });

  it("stops with Stop, says so, and saves nothing", async () => {
    const api = mockApi({ syncStepMs: 150, now: () => TUESDAY });
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await user.click(await screen.findByRole("button", { name: "Stop" }));
    expect(await screen.findByText("Stopped. Nothing was saved.")).toHaveFocus();
    expect(await api.weeklyNotes()).toEqual([]);
  });

  it("sends one cancel per Stop; a failed cancel lets Stop be pressed again", async () => {
    const api = mockApi({ syncStepMs: 300, now: () => TUESDAY });
    const realCancel = api.cancelGeneration.bind(api);
    const cancel = vi
      .spyOn(api, "cancelGeneration")
      .mockRejectedValueOnce(new ApiError("internal", "The cancel didn't get through."));
    const { user } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await user.click(await screen.findByRole("button", { name: "Stop" }));
    // The failed cancel: the run goes on, and Stop is back.
    const again = await screen.findByRole("button", { name: "Stop" });
    expect(cancel).toHaveBeenCalledTimes(1);
    let release = () => {};
    cancel.mockImplementationOnce(
      (id) =>
        new Promise<void>((resolve) => {
          release = () => void realCancel(id).then(resolve);
        }),
    );
    await user.click(again);
    const stopping = await screen.findByRole("button", { name: "Stopping…" });
    await user.click(stopping);
    expect(cancel).toHaveBeenCalledTimes(2);
    release();
    expect(await screen.findByText("Stopped. Nothing was saved.")).toBeInTheDocument();
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it("deletes a note after asking, and the focus goes on", async () => {
    const api = mockApi({ now: () => TUESDAY });
    await api.writeWeeklyNote("n-1", {}, () => {});
    const { user } = renderRoute("/courses", { api });
    const note = await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    await user.click(within(note).getByRole("button", { name: "Delete…" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete this note?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Note deleted.")).toBeInTheDocument();
    expect(await api.weeklyNotes()).toEqual([]);
    await waitFor(() =>
      expect(screen.queryByRole("article", { name: /^Weekly note for .+ to / })).toBeNull(),
    );
    // Nothing is left to show: the focus goes to Write's controls.
    const write = within(await card()).getByRole("button", { name: "Write my weekly note" });
    await waitFor(() => expect(document.activeElement).toContainElement(write));
    expect(document.activeElement).not.toBe(document.body);
  });

  // With the app's own query client: there an estimate stays as it is for 30 seconds, so nothing
  // but the run's end reads it again.
  it("offers to go over the budget at once when the budget held the run back", async () => {
    const api = mockApi({ now: () => TUESDAY });
    const before = await api.estimateGeneration({ feature: "weekly_note" });
    const estimate = vi.spyOn(api, "estimateGeneration").mockResolvedValue(before);
    vi.spyOn(api, "writeWeeklyNote").mockImplementation(() => {
      // Another run took what was left of the budget since the estimate.
      estimate.mockResolvedValue({ ...before, would_block: "budget_reached" });
      return Promise.reject(
        new ApiError("blocked", "The AI gate stopped this run.", { blocked: "budget_reached" }),
      );
    });
    const { user } = renderRoute("/courses", { api, queryClient: createQueryClient() });
    const tick = { name: "Go over the budget this time" };
    const button = await writeButton();
    expect(within(await card()).queryByRole("checkbox", tick)).toBeNull();
    await user.click(button);
    expect(await within(await card()).findByRole("checkbox", tick)).toBeInTheDocument();
  });

  it("reads what a run changed again when it ends, and asks no model server", async () => {
    const api = mockApi({ now: () => TUESDAY });
    const client = createQueryClient();
    const month = [...aiKeys.all, "usage", null];
    const asked = [aiKeys.localServers(), aiKeys.codex(), [...aiKeys.all, "models", "x"]];
    for (const queryKey of [month, aiKeys.status(), ...asked]) client.setQueryData(queryKey, {});
    const { user } = renderRoute("/courses", { api, queryClient: client });
    const estimate = vi.spyOn(api, "estimateGeneration");
    const button = await writeButton();
    const before = estimate.mock.calls.length;
    await user.click(button);
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    await waitFor(() => expect(estimate.mock.calls.length).toBeGreaterThan(before));
    const stale = (queryKey: readonly unknown[]) => client.getQueryState(queryKey)?.isInvalidated;
    expect(stale(month)).toBe(true);
    expect(asked.map(stale)).toEqual([false, false, false]);
  });

  it("copies the note with its focus list and the AI-generated label", async () => {
    const api = mockApi({ now: () => TUESDAY });
    const written = await api.writeWeeklyNote("n-1", {}, () => {});
    const { user } = renderRoute("/courses", { api });
    const note = await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    // user-event installs its own clipboard stub, so read it back.
    await user.click(within(note).getByRole("button", { name: "Copy" }));
    const copied = await navigator.clipboard.readText();
    expect(copied.startsWith(written.text)).toBe(true);
    expect(copied).toContain("Focus on\n1. ");
    expect(copied).toMatch(/AI-generated · /);
  });

  it("shows an earlier note from the list, and the focus goes to it", async () => {
    const api = mockApi({ now: () => TUESDAY });
    await api.writeWeeklyNote("n-1", {}, () => {});
    await api.writeWeeklyNote("n-2", {}, () => {});
    const { user } = renderRoute("/courses", { api });
    const earlier = await screen.findByRole("region", { name: "Earlier notes" });
    expect(within(earlier).getByText("Showing")).toBeInTheDocument();
    await user.click(within(earlier).getByRole("button", { name: /^Show / }));
    const note = screen.getByRole("article", { name: /^Weekly note for .+ to / });
    await waitFor(() => expect(note).toHaveFocus());
    // The other one can be shown again.
    expect(within(earlier).getByRole("button", { name: /^Show / })).toBeInTheDocument();
  });

  it("says when a note was left without graded work", async () => {
    const api = mockApi({ now: () => TUESDAY });
    const note = await api.writeWeeklyNote("n-1", {}, () => {});
    vi.spyOn(api, "weeklyNotes").mockResolvedValue([{ ...note, graded_work_left_out: 1 }]);
    renderRoute("/courses", { api });
    expect(
      await screen.findByText(
        "1 part of the note was left out because it looked like an answer to graded work.",
      ),
    ).toBeInTheDocument();
  });

  it("names the days a note covers, and says once the last of them is over", async () => {
    const today = new Date();
    const day = (offset: number) =>
      todayIso(new Date(today.getFullYear(), today.getMonth(), today.getDate() + offset));
    const over = "The days this note covers are over.";
    // Written today, and a week ago: today is its last day. Then one day longer ago.
    for (const [from, to, isOver] of [
      [day(0), day(7), false],
      [day(-7), day(0), false],
      [day(-8), day(-1), true],
    ] as const) {
      const api = mockApi();
      const note = await api.writeWeeklyNote("n-1", {}, () => {});
      vi.spyOn(api, "weeklyNotes").mockResolvedValue([{ ...note, from, to }]);
      const { unmount } = renderRoute("/courses", { api });
      const days = `${formatIsoDate(from, "en")} to ${formatIsoDate(to, "en")}`;
      await screen.findByRole("article", { name: `Weekly note for ${days}` });
      expect(screen.getByText(`For ${days}`)).toBeInTheDocument();
      expect({ from, over: screen.queryByText(over) !== null }).toEqual({ from, over: isOver });
      unmount();
    }
  });
});

describe("Monday's note (the opt-in)", () => {
  it("is prepared at launch, on its own: no focus moves, never over the budget", async () => {
    const api = mockApi({ scenario: "weekly-note-monday", syncStepMs: 100, now: () => MONDAY });
    const write = vi.spyOn(api, "writeWeeklyNote");
    renderRoute("/courses", { api });
    expect(await screen.findByText("Preparing Monday's note")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop" })).not.toHaveFocus();
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    expect(screen.getByText(/Prepared on Monday/)).toBeInTheDocument();
    expect(write).toHaveBeenCalledTimes(1);
    expect(write.mock.calls[0]?.[1]).toMatchObject({ automatic: true, override_budget: false });
  });

  it("runs again on the next Monday of the same launch (the tray keeps the app open)", async () => {
    let clock = MONDAY;
    const api = mockApi({ scenario: "ai-key", now: () => clock });
    await api.setPrepareWeeklyNoteOnMonday(true);
    const write = vi.spyOn(api, "writeWeeklyNote");
    const { queryClient } = renderRoute("/courses", { api });
    await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    // The hourly refetch on a Tuesday: nothing to do.
    clock = TUESDAY;
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    expect(write).toHaveBeenCalledTimes(1);
    clock = new Date(2026, 9, 5, 9, 0); // the next Monday
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    await waitFor(() => expect(write).toHaveBeenCalledTimes(2));
    expect(write.mock.calls[1]?.[1]).toMatchObject({ automatic: true });
  });

  it("doesn't start while a click's run is going", async () => {
    const clock = MONDAY;
    const api = mockApi({ scenario: "ai-key", syncStepMs: 200, now: () => clock });
    const write = vi.spyOn(api, "writeWeeklyNote");
    const { user, queryClient } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await screen.findByRole("button", { name: "Stop" });
    await api.setPrepareWeeklyNoteOnMonday(true);
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    await waitFor(async () => expect((await api.startupTasks()).prepare_weekly_note).toBe(true));
    expect(write).toHaveBeenCalledTimes(1);
    expect(write.mock.calls[0]?.[1]).toMatchObject({ automatic: false });
    // The click's run ends here, not during a later test.
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
  });

  it("says why when it was blocked, with no dialog; not due is silent", async () => {
    const api = mockApi({ scenario: "weekly-note-monday", now: () => MONDAY });
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("blocked", "The AI gate stopped this run.", { blocked: "budget_reached" }),
    );
    renderRoute("/courses", { api });
    expect(await screen.findByText(/^Monday's note wasn't prepared: /)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    // The normal button is there below it.
    expect(await writeButton()).toBeInTheDocument();
  });

  it("names Ollama here when Monday's note failed because it didn't answer", async () => {
    const api = mockApi({ scenario: "ai-local", now: () => MONDAY });
    await api.setPrepareWeeklyNoteOnMonday(true);
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("model", "Ollama took too long to list its models.", { model_error: "timeout" }),
    );
    renderRoute("/courses", { api });
    expect(
      await screen.findByText(
        "Monday's note wasn't prepared: Ollama on this computer didn't answer. Is it running?",
      ),
    ).toBeInTheDocument();
  });

  it("stays silent when the week had nothing to write about as it started", async () => {
    const api = mockApi({ scenario: "weekly-note-monday", now: () => MONDAY });
    const write = vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("blocked", "There is nothing to write about.", {
        blocked: "nothing_to_write",
      }),
    );
    renderRoute("/courses", { api });
    await waitFor(() => expect(write).toHaveBeenCalled());
    await writeButton();
    expect(screen.queryByText(/^Monday's note wasn't prepared/)).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("stays silent when it isn't due any more", async () => {
    const api = mockApi({ scenario: "weekly-note-monday", now: () => MONDAY });
    vi.spyOn(api, "writeWeeklyNote").mockRejectedValue(
      new ApiError("invalid", "The weekly note isn't due."),
    );
    renderRoute("/courses", { api });
    await writeButton();
    expect(screen.queryByText(/^Monday's note wasn't prepared/)).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("Monday's note, cut off as PageLamp was closed", () => {
  const LINE = "Monday's note was cut off when PageLamp closed. You can write it now.";

  it("says so with the button to write it, asks for none by itself, and goes with the note", async () => {
    const api = mockApi({ scenario: "weekly-note-cut-off" });
    const write = vi.spyOn(api, "writeWeeklyNote");
    const { user } = renderRoute("/courses", { api });
    expect(await screen.findByText(LINE)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    const button = await writeButton();
    expect(write).not.toHaveBeenCalled();
    await user.click(button);
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    expect(screen.queryByText(LINE)).toBeNull();
    expect((await api.weeklyNoteSettings()).cut_off_on).toBeNull();
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(screen.queryByText(LINE)).toBeNull();
  });

  it("isn't there while a note is being written", async () => {
    const api = mockApi({ scenario: "weekly-note-cut-off", syncStepMs: 100 });
    const { user } = renderRoute("/courses", { api });
    await screen.findByText(LINE);
    await user.click(await writeButton());
    await screen.findByRole("button", { name: "Stop" });
    expect(screen.queryByText(LINE)).toBeNull();
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
  });

  it("goes with the day, and isn't there on a Monday that ended otherwise", async () => {
    const api = mockApi();
    const real = await api.weeklyNoteSettings();
    const yesterday = isoDate(new Date(Date.now() - 24 * 3_600_000));
    const settings = vi.spyOn(api, "weeklyNoteSettings");
    for (const cut_off_on of [yesterday, null]) {
      settings.mockResolvedValue({ ...real, prepare_on_monday: true, cut_off_on });
      const page = renderRoute("/courses", { api });
      await writeButton();
      await waitFor(() => expect(settings).toHaveBeenCalled());
      expect(screen.queryByText(LINE)).toBeNull();
      page.unmount();
    }
    settings.mockResolvedValue({ ...real, prepare_on_monday: true, cut_off_on: todayIso() });
    renderRoute("/courses", { api });
    expect(await screen.findByText(LINE)).toBeInTheDocument();
  });
});

describe("Monday's note and the automatic sync", () => {
  const DUE = { unattended: true, attended: true };
  const NOT_DUE = { unattended: false, attended: false };

  /**
   * A Monday launch on which a sync is due too, until one has run. `syncAll` is held until
   * `release()`; while it runs the lock is taken, so `startup_tasks` says "not due".
   */
  function mondayWithSyncDue(end: "ok" | "refused" = "ok") {
    const api = mockApi({ scenario: "weekly-note-monday", now: () => MONDAY });
    let synced = false;
    let running = false;
    let open: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      open = resolve;
    });
    const tasks = api.startupTasks.bind(api);
    api.startupTasks = async () => ({
      ...(await tasks()),
      sync_due: synced || running ? NOT_DUE : DUE,
    });
    const sync = api.syncAll.bind(api);
    const syncAll = vi.fn(async (...args: Parameters<typeof sync>) => {
      running = true;
      try {
        await gate;
        if (end === "refused") throw new ApiError("busy", "Another sync is running.");
        return await sync(...args);
      } finally {
        running = false;
        synced = true;
      }
    });
    api.syncAll = syncAll;
    const write = vi.spyOn(api, "writeWeeklyNote");
    return { api, syncAll, write, release: () => open() };
  }

  it("is written after the sync that is due at the same launch, from what that sync leaves", async () => {
    const { api, syncAll, write, release } = mondayWithSyncDue();
    renderRoute("/courses", { api });
    await waitFor(() => expect(syncAll).toHaveBeenCalledTimes(1));
    expect(syncAll.mock.calls[0]?.[0]).toMatchObject({ automatic: "attended" });
    // The sync is still reading: no note yet, however long it takes.
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(write).not.toHaveBeenCalled();
    expect(screen.queryByText("Preparing Monday's note")).toBeNull();

    release();
    await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
    expect(write.mock.calls[0]?.[1]).toMatchObject({ automatic: true });
    expect(syncAll).toHaveBeenCalledTimes(1);
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
  });

  it("is written all the same when that sync is refused", async () => {
    const { api, syncAll, write, release } = mondayWithSyncDue("refused");
    renderRoute("/courses", { api });
    await waitFor(() => expect(syncAll).toHaveBeenCalledTimes(1));
    expect(write).not.toHaveBeenCalled();
    release();
    await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
  });

  it("doesn't wait for a sync that nobody is there to start", async () => {
    // A start at login: only the full sync is due, and it waits for the student. The note is
    // prepared in the meantime, as before.
    const api = mockApi({ scenario: "weekly-note-monday", now: () => MONDAY, startedHidden: true });
    const tasks = api.startupTasks.bind(api);
    api.startupTasks = async () => ({
      ...(await tasks()),
      sync_due: { unattended: false, attended: true },
    });
    const sync = vi.spyOn(api, "syncAll");
    const write = vi.spyOn(api, "writeWeeklyNote");
    renderRoute("/courses", { api });
    await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
    expect(sync).not.toHaveBeenCalled();
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
  });

  it("is tried again at the next answer when a click's run was in its way", async () => {
    const api = mockApi({ scenario: "ai-key", now: () => MONDAY });
    await api.setPrepareWeeklyNoteOnMonday(true);
    // The first answer comes before the note's model is chosen: nothing to prepare yet.
    const write = api.writeWeeklyNote.bind(api);
    let stopClick: () => void = () => {};
    const clicked = new Promise<never>((_, reject) => {
      stopClick = () => reject(new ApiError("cancelled", "The run was stopped."));
    });
    const calls: boolean[] = [];
    api.writeWeeklyNote = async (...args) => {
      calls.push(args[1]?.automatic === true);
      // The click's run is held, and ends stopped: no note is saved by it.
      return calls.length === 1 ? clicked : write(...args);
    };
    const tasks = api.startupTasks.bind(api);
    let prepare = false;
    api.startupTasks = async () => ({ ...(await tasks()), prepare_weekly_note: prepare });
    const { user, queryClient } = renderRoute("/courses", { api });
    await user.click(await writeButton());
    await waitFor(() => expect(calls).toEqual([false]));

    // The answer says to prepare Monday's note while the click's run is going: not now.
    prepare = true;
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(calls).toEqual([false]);

    // The run ends; the hourly answer says the same again, and nothing is in the way now.
    stopClick();
    await waitFor(() => expect(useNoteRunStore.getState().run.phase).not.toBe("running"));
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    await waitFor(() => expect(calls).toEqual([false, true]));
  });

  it("doesn't wait behind a dialog: the sync follows when the dialog closes", async () => {
    // A dialog can stay open for days in a window that sits in the tray.
    const { api, syncAll, write, release } = mondayWithSyncDue();
    release();
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.appendChild(dialog);
    try {
      renderRoute("/courses", { api });
      await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
      expect(syncAll).not.toHaveBeenCalled();
    } finally {
      dialog.remove();
    }
    await waitFor(() => expect(syncAll).toHaveBeenCalledTimes(1));
  });
});

describe("Settings → Weekly note", () => {
  /** Before what it costs: that no click starts it, and when it runs. */
  const WHEN =
    "PageLamp writes it by itself, once each Monday: when you open it, or within the hour if it's already open. Not if you wrote one that day.";
  const WHEN_ONLY = /^PageLamp writes it by itself, .* Not if you wrote one that day\.\s*$/;

  async function prepareSwitch() {
    return screen.findByRole("switch", {
      name: "Prepare my weekly note when I open PageLamp on Monday",
    });
  }

  it("says what it costs before it's turned on, and turns it on", async () => {
    const api = mockApi();
    const set = vi.spyOn(api, "setPrepareWeeklyNoteOnMonday");
    const { user } = renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    // Off until the student turns it on, and it says that no click starts it.
    expect(toggle).not.toBeChecked();
    expect(screen.getByText(WHEN)).toBeVisible();
    await waitFor(() =>
      expect(toggle).toHaveAccessibleDescription(/each Monday, counted toward your monthly budget/),
    );
    await user.click(toggle);
    expect(set).toHaveBeenCalledWith(true);
    await waitFor(() => expect(toggle).toBeChecked());
  });

  it('says the cost depends on the week, with no amount and no "no price", when there\'s nothing to write about', async () => {
    const api = mockApi({ scenario: "all-past" });
    await withNoteModel(api);
    renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    await waitFor(() =>
      expect(toggle).toHaveAccessibleDescription(
        `${WHEN} With OpenAI · gpt-5.4-mini, counted toward your monthly budget (what it costs depends on the week).`,
      ),
    );
  });

  it.each([
    ["in a week with something to write about", "demo"],
    ["in one with nothing", "all-past"],
  ] as const)(
    "says that nothing counts toward the budget for a model without a price, %s",
    async (_, scenario) => {
      const api = mockApi({ scenario });
      await withNoteModel(api, "gpt-6-preview-0929");
      renderRoute("/settings", { api });
      const toggle = await prepareSwitch();
      await waitFor(() =>
        expect(toggle).toHaveAccessibleDescription(
          `${WHEN} With OpenAI · gpt-6-preview-0929. PageLamp has no price for this model, so its cost can't be estimated beforehand and your monthly budget holds back none of its runs. It counts toward the budget only with OpenRouter, which says what it charged.`,
        ),
      );
    },
  );

  it("promises nothing about the budget in a week with nothing to write about, without the model's facts", async () => {
    const api = mockApi({ scenario: "all-past" });
    await withNoteModel(api, "gpt-6-preview-0929");
    const list = vi.spyOn(api, "listModels").mockRejectedValue(new ApiError("model", "Offline."));
    const estimate = vi.spyOn(api, "estimateGeneration");
    renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    await waitFor(() => {
      expect(list).toHaveBeenCalled();
      expect(estimate).toHaveBeenCalledWith({ feature: "weekly_note" });
    });
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(toggle).toHaveAccessibleDescription(WHEN_ONLY);
  });

  it("says a model Ollama runs here is on this computer, and one it runs in the cloud isn't", async () => {
    const api = mockApi({ scenario: "ai-local" });
    const first = renderRoute("/settings", { api });
    await waitFor(async () =>
      expect(await prepareSwitch()).toHaveAccessibleDescription(
        `${WHEN} With Ollama · qwen3.5:9b, on this computer.`,
      ),
    );
    first.unmount();
    await api.setFeatureModel("weekly_note", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const second = renderRoute("/settings", { api });
    await waitFor(async () =>
      expect(await prepareSwitch()).toHaveAccessibleDescription(
        `${WHEN} With Ollama · gpt-oss:120b-cloud, which may run in the cloud (no cost estimate).`,
      ),
    );
    second.unmount();
    // Without Ollama's list, the estimate decides: not free here.
    vi.spyOn(api, "listModels").mockRejectedValue(new ApiError("model", "Not running."));
    renderRoute("/settings", { api });
    await waitFor(async () =>
      expect(await prepareSwitch()).toHaveAccessibleDescription(
        `${WHEN} With Ollama · gpt-oss:120b-cloud, which may run in the cloud (no cost estimate).`,
      ),
    );
  });

  it.each([
    ["though the estimate is free", false],
    ["in a week with nothing to write about", true],
  ])("takes a model that Ollama's list doesn't have for the cloud, %s", async (_, weekEmpty) => {
    const api = mockApi({ scenario: "ai-local" });
    // Removed from Ollama since the estimate was made (by the list before).
    const free = await api.estimateGeneration({ feature: "weekly_note" });
    expect(free.micro_usd_upper).toBe(0);
    if (weekEmpty) {
      vi.spyOn(api, "estimateGeneration").mockResolvedValue({
        ...free,
        micro_usd_upper: null,
        price_known: false,
        would_block: "nothing_to_write",
      });
    }
    vi.spyOn(api, "listModels").mockResolvedValue([]);
    renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    // Once the estimate has come too.
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    await waitFor(() =>
      expect(toggle).toHaveAccessibleDescription(
        `${WHEN} With Ollama · qwen3.5:9b, which may run in the cloud (no cost estimate).`,
      ),
    );
  });

  it("follows a change of the note's model on the same page: paused without one", async () => {
    const api = mockApi();
    await api.setPrepareWeeklyNoteOnMonday(true);
    const { user } = renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    await waitFor(() => expect(toggle).toHaveAccessibleDescription(/≈.* each Monday, counted/));
    await user.click(await screen.findByRole("combobox", { name: "Model for Weekly notes" }));
    await user.click(await screen.findByRole("option", { name: "Not set" }));
    await waitFor(() => expect(toggle).toHaveAccessibleDescription(/^Paused: /));
    expect(toggle).toBeChecked();
  });

  it("is offered once the note's first model is chosen on the same page", async () => {
    const api = mockApi();
    await api.setFeatureModel("weekly_note", null);
    const { user } = renderRoute("/settings", { api });
    const model = await screen.findByRole("combobox", { name: "Model for Weekly notes" });
    expect(screen.queryByRole("switch", { name: /^Prepare my weekly note/ })).toBeNull();
    await user.click(model);
    await user.click(await screen.findByRole("option", { name: /gpt-6-luna/ }));
    expect(await prepareSwitch()).not.toBeChecked();
  });

  it("says nothing about the price from the estimate made before the note had a model", async () => {
    const api = mockApi();
    await api.setFeatureModel("weekly_note", null);
    // The note's card on Courses asks for an estimate: there is none without a model.
    const { user, router } = renderRoute("/courses", { api });
    expect(
      await within(await card()).findByText(/Choose a model for this in Settings/),
    ).toBeInTheDocument();
    await act(() => router.navigate("/settings"));
    const model = await screen.findByRole("combobox", { name: "Model for Weekly notes" });
    // The new one takes its time.
    let answer = () => {};
    const asked = new Promise<void>((resolve) => {
      answer = resolve;
    });
    const real = api.estimateGeneration;
    vi.spyOn(api, "estimateGeneration").mockImplementation(async (request) => {
      await asked;
      return real(request);
    });
    await user.click(model);
    await user.click(await screen.findByRole("option", { name: /gpt-5\.4-mini/ }));
    const toggle = await prepareSwitch();
    expect(toggle).toHaveAccessibleDescription(WHEN_ONLY);
    act(answer);
    await waitFor(() => expect(toggle).toHaveAccessibleDescription(/each Monday, counted toward/));
  });

  it("says a model here is on this computer in a week with nothing to write about", async () => {
    const api = mockApi({ scenario: "all-past" });
    const added = await api.addModelProvider("ollama", null, null);
    await api.setFeatureModel("weekly_note", {
      backend: { kind: "provider", provider_id: added.provider_id },
      model: "qwen3.5:9b",
      effort: "lowest",
    });
    // Ollama may list it with ":latest": the same model.
    const list = api.listModels;
    vi.spyOn(api, "listModels").mockImplementation(async (backend) =>
      (await list(backend)).map((m) => ({ ...m, id: `${m.id}:latest` })),
    );
    renderRoute("/settings", { api });
    await waitFor(async () =>
      expect(await prepareSwitch()).toHaveAccessibleDescription(
        `${WHEN} With Ollama · qwen3.5:9b, on this computer.`,
      ),
    );
  });

  it("doesn't take a missing list for the cloud in a week with nothing to write about", async () => {
    const choose = async (preset: string, model: string) => {
      const api = mockApi({ scenario: "all-past" });
      const added = await api.addModelProvider(preset, null, null);
      await api.setFeatureModel("weekly_note", {
        backend: { kind: "provider", provider_id: added.provider_id },
        model,
        effort: "lowest",
      });
      return api;
    };
    // LM Studio isn't open: it never runs a model anywhere else.
    const studio = await choose("lm_studio", "qwen3.5-4b");
    vi.spyOn(studio, "listModels").mockRejectedValue(new ApiError("model", "Not running."));
    const first = renderRoute("/settings", { api: studio });
    await waitFor(async () =>
      expect(await prepareSwitch()).toHaveAccessibleDescription(
        `${WHEN} With LM Studio · qwen3.5-4b, on this computer.`,
      ),
    );
    first.unmount();
    // Ollama isn't running: nothing says where its model runs, so nothing is said.
    const ollama = await choose("ollama", "qwen3.5:9b");
    const list = vi
      .spyOn(ollama, "listModels")
      .mockRejectedValue(new ApiError("model", "Not running."));
    const estimate = vi.spyOn(ollama, "estimateGeneration");
    const second = renderRoute("/settings", { api: ollama });
    const toggle = await prepareSwitch();
    await waitFor(() => {
      expect(list).toHaveBeenCalled();
      expect(estimate).toHaveBeenCalledWith({ feature: "weekly_note" });
    });
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(toggle).toHaveAccessibleDescription(WHEN_ONLY);
    second.unmount();
  });

  it("waits for the model list before it says a model here may run in the cloud", async () => {
    const api = mockApi({ scenario: "ai-local" });
    // A model no list has vouched for has no price yet.
    const real = api.estimateGeneration;
    const estimate = vi.spyOn(api, "estimateGeneration").mockImplementation(async (request) => ({
      ...(await real(request)),
      micro_usd_upper: null,
      price_known: false,
    }));
    const models = api.listModels;
    let answer = () => {};
    const asked = new Promise<void>((resolve) => {
      answer = resolve;
    });
    vi.spyOn(api, "listModels").mockImplementation(async (backend) => {
      await asked;
      return models(backend);
    });
    renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    await waitFor(() => expect(estimate).toHaveBeenCalledWith({ feature: "weekly_note" }));
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(toggle).toHaveAccessibleDescription(WHEN_ONLY);
    act(answer);
    await waitFor(() =>
      expect(toggle).toHaveAccessibleDescription(
        `${WHEN} With Ollama · qwen3.5:9b, on this computer.`,
      ),
    );
  });

  it("never says a custom server here runs its model on this computer", async () => {
    const api = mockApi({ scenario: "ai-local" });
    const added = await api.addModelProvider("custom", "http://127.0.0.1:8080/v1", null);
    await api.setFeatureModel("weekly_note", {
      backend: { kind: "provider", provider_id: added.provider_id },
      model: "demo-model-large",
      effort: "lowest",
    });
    renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    await waitFor(() =>
      expect(toggle).toHaveAccessibleDescription(
        /, which may run in the cloud \(no cost estimate\)\.$/,
      ),
    );
    expect(toggle).not.toHaveAccessibleDescription(/on this computer/);
  });

  it("is said where the note's model is picked, only while it is on", async () => {
    const api = mockApi();
    const { user } = renderRoute("/settings", { api });
    const LINE = "Also used for the note on Mondays.";
    const model = await screen.findByRole("combobox", { name: "Model for Weekly notes" });
    const toggle = await prepareSwitch();
    expect(screen.queryByText(LINE)).toBeNull();
    await user.click(toggle);
    // Once: beside the weekly note's model, no other's.
    expect(await screen.findByText(LINE)).toBeInTheDocument();
    expect(model).toHaveAccessibleDescription(LINE);
    expect(
      screen.getByRole("combobox", { name: "Model for Study plans" }),
    ).not.toHaveAccessibleDescription(LINE);
    // Also when it has none: the next one that is picked will write it.
    await user.click(model);
    await user.click(await screen.findByRole("option", { name: "Not set" }));
    await waitFor(() => expect(toggle).toHaveAccessibleDescription(/^Paused: /));
    expect(screen.getByText(LINE)).toBeInTheDocument();
    await user.click(toggle);
    await waitFor(() => expect(screen.queryByText(LINE)).toBeNull());
  });

  it("isn't offered with the ChatGPT plan", async () => {
    const api = mockApi({ scenario: "codex-plus" });
    const settings = vi.spyOn(api, "weeklyNoteSettings");
    renderRoute("/settings", { api });
    await waitFor(() => expect(settings).toHaveBeenCalled());
    await screen.findByRole("heading", { level: 2, name: "AI models" });
    expect(screen.queryByRole("switch", { name: /^Prepare my weekly note/ })).toBeNull();
  });

  it("stays, paused, when it's on and the note's model no longer allows it", async () => {
    const api = mockApi({ scenario: "codex-plus" });
    vi.spyOn(api, "weeklyNoteSettings").mockResolvedValue({
      prepare_on_monday: true,
      prepare_on_monday_allowed: false,
    });
    const set = vi.spyOn(api, "setPrepareWeeklyNoteOnMonday");
    const { user } = renderRoute("/settings", { api });
    const toggle = await prepareSwitch();
    expect(toggle).toHaveAccessibleDescription(/^Paused: /);
    // The plan's model never writes Monday's note, so nothing says it does.
    expect(screen.queryByText("Also used for the note on Mondays.")).toBeNull();
    await user.click(toggle);
    expect(set).toHaveBeenCalledWith(false);
  });
});
