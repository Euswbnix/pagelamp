import { act, screen, waitFor, within } from "@testing-library/react";
import type { UserEvent } from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AI_FEATURES, type BackendRef } from "@/api/ai";
import { aiKeys } from "@/api/ai-queries";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import en from "@/i18n/locales/en/ai.json";
import { useSyncStore } from "@/stores/sync";
import { useUiStore } from "@/stores/ui";
import { useUpdateStore } from "@/stores/updates";
import { renderRoute } from "@/test/render";

async function aiSection() {
  const heading = await screen.findByRole("heading", { level: 2, name: "AI models" });
  const region = heading.closest("section");
  if (!region) throw new Error("no AI models section");
  return region;
}

/** The data policy of Ollama with its cloud models in use. */
const HERE_AND_CLOUD =
  "Models on this computer: data stays here, free. Cloud models: data is sent on through Ollama, under its terms.";

afterEach(() => vi.restoreAllMocks());

/** Press Tab until `target` has focus (fails after a bounded number of stops). */
async function tabTo(user: UserEvent, target: HTMLElement) {
  for (let i = 0; i < 20 && document.activeElement !== target; i++) await user.tab();
  expect(target).toHaveFocus();
}

describe("Settings → AI models", () => {
  it("adds an API key, then asks to read the disclosure before turning it on", async () => {
    const { user } = renderRoute("/settings");
    const section = await aiSection();
    expect(await within(section).findByText(/No model set up yet/)).toBeInTheDocument();

    await user.click(within(section).getByRole("button", { name: "Add an API key" }));
    const dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    // The preset's data-policy line shows before any key is typed.
    expect(within(dialog).getByText(/Sent to OpenAI · not used for training/)).toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("API key"), "sk-demo-typed-key-7Qx2");
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));

    // Straight on to the disclosure sheet, with all of Canvas §2E's items.
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses OpenAI" });
    for (const heading of [
      "PageLamp uses generative AI",
      "What is sent, and to whom",
      "Training and storage",
      "Cost",
      "Age",
      "Limitations and risks",
      "Who owns the materials",
    ]) {
      expect(within(sheet).getByRole("heading", { name: heading })).toBeInTheDocument();
    }
    expect(within(sheet).getByText(/labelled AI-generated/)).toBeInTheDocument();
    expect(
      within(sheet).getByText("OpenAI doesn't use what PageLamp sends to train its models."),
    ).toBeInTheDocument();

    // The age confirmation (D16) comes first.
    const turnOn = within(sheet).getByRole("button", { name: "Turn on OpenAI" });
    expect(turnOn).toHaveAttribute("aria-disabled", "true");
    await user.click(turnOn);
    expect(screen.getByRole("dialog", { name: "Before PageLamp uses OpenAI" })).toBeInTheDocument();
    await user.click(within(sheet).getByLabelText("I meet OpenAI's age requirement."));
    await user.click(turnOn);

    const row = (await within(section).findByRole("heading", { level: 3, name: "OpenAI" })).closest(
      "li",
    );
    if (!row) throw new Error("no OpenAI row");
    expect(await within(row).findByText("Ready")).toBeInTheDocument();
    expect(within(row).getByText("Key ending in 7Qx2")).toBeInTheDocument();
  });

  it("works from the keyboard alone, and the sheet is read from the top", async () => {
    const { user } = renderRoute("/settings");
    const section = await aiSection();
    const add = await within(section).findByRole("button", { name: "Add an API key" });
    add.focus();
    await user.keyboard("{Enter}");
    const dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    await tabTo(user, within(dialog).getByLabelText("API key"));
    await user.keyboard("sk-demo-keyboard-only-1234{Enter}");

    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses OpenAI" });
    await waitFor(() => expect(sheet).toHaveFocus());
    const turnOn = within(sheet).getByRole("button", { name: "Turn on OpenAI" });
    expect(turnOn).toHaveAccessibleDescription("Tick the confirmation above to turn it on.");
    await tabTo(
      user,
      within(sheet).getByRole("checkbox", { name: "I meet OpenAI's age requirement." }),
    );
    await user.keyboard(" ");
    await tabTo(user, turnOn);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // Focus lands on the new backend's row, which now says it's ready.
    const row = within(section).getByRole("heading", { level: 3, name: "OpenAI" }).closest("li");
    await waitFor(() => expect(row).toHaveFocus());
    expect(within(row as HTMLElement).getByText("Ready")).toBeInTheDocument();
  });

  it("never keeps the key in query keys or caches, stores, storage, logs or the page", async () => {
    const logs = (["log", "info", "warn", "error", "debug"] as const).map((level) =>
      vi.spyOn(console, level),
    );
    const { user, queryClient } = renderRoute("/settings");
    const section = await aiSection();
    const key = "sk-demo-VERY-SECRET-kx93";

    // A rejected key first (the failure path), then an accepted one.
    await user.click(await within(section).findByRole("button", { name: "Add an API key" }));
    let dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    await user.type(within(dialog).getByLabelText("API key"), "sk-bad-SECRET-rejected");
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));
    expect(await within(dialog).findByText(/The provider rejected the key/)).toBeInTheDocument();
    await user.keyboard("{Escape}");

    await user.click(within(section).getByRole("button", { name: "Add an API key" }));
    dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    await user.type(within(dialog).getByLabelText("API key"), key);
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));
    await screen.findByRole("dialog", { name: "Before PageLamp uses OpenAI" });

    const everything = JSON.stringify({
      queryKeys: queryClient
        .getQueryCache()
        .getAll()
        .map((q) => q.queryKey),
      queryData: queryClient
        .getQueryCache()
        .getAll()
        .map((q) => q.state.data),
      mutations: queryClient
        .getMutationCache()
        .getAll()
        .map((m) => m.state),
      stores: [useUiStore.getState(), useSyncStore.getState(), useUpdateStore.getState()],
      localStorage: { ...localStorage },
      sessionStorage: { ...sessionStorage },
      logs: logs.map((spy) => spy.mock.calls),
      page: document.body.innerHTML,
    });
    for (const secret of ["VERY-SECRET", "SECRET-rejected"]) {
      expect(everything).not.toContain(secret);
    }
    expect(everything).toContain("kx93"); // the last 4 characters are the only part kept
  });

  it("refuses a coding-plan key and quotes the provider's terms", async () => {
    const { user } = renderRoute("/settings");
    const section = await aiSection();
    await user.click(await within(section).findByRole("button", { name: "Add an API key" }));
    const dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    await user.type(within(dialog).getByLabelText("API key"), "sk-sp-demo-coding");
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));
    expect(await within(dialog).findByText(/it's from a coding plan/)).toBeInTheDocument();
    expect(
      within(dialog).getByText(/only be used in the vendor's own coding tools/),
    ).toBeInTheDocument();
  });

  it("adds a custom server on this computer without a key, and asks one of any other", async () => {
    const OTHER = "Other (OpenAI-compatible)";
    const { user, api } = renderRoute("/settings");
    const add = vi.spyOn(api, "addModelProvider");
    const section = await aiSection();
    await user.click(await within(section).findByRole("button", { name: "Add an API key" }));
    const dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    await user.click(within(dialog).getByRole("combobox", { name: "Provider" }));
    await user.click(await screen.findByRole("option", { name: OTHER }));
    const address = within(dialog).getByLabelText("Address");
    // Elsewhere, the key is needed.
    await user.type(address, "https://llm.example.edu/v1");
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));
    expect(within(dialog).getByLabelText("API key")).toHaveAttribute("aria-invalid", "true");
    expect(add).not.toHaveBeenCalled();
    // On this computer, it may be left out.
    await user.clear(address);
    await user.type(address, "http://localhost:8080/v1");
    const key = within(dialog).getByLabelText("API key (optional)");
    expect(key).toHaveAccessibleDescription(/may not need a key/);
    // The key flagged as missing before isn't a mistake any more.
    expect(key).not.toHaveAttribute("aria-invalid");
    expect(within(dialog).queryByText("Please check what you entered.")).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));
    expect(add).toHaveBeenCalledWith("custom", "http://localhost:8080/v1", null);
    // Its models may run anywhere: the note to read is the one of its cloud models.
    const sheet = await screen.findByRole("dialog", {
      name: `Before PageLamp uses cloud models through ${OTHER}`,
    });
    expect(
      within(sheet).getByText(
        /^Other \(OpenAI-compatible\) runs on this computer, but PageLamp can't confirm that each of its models does/,
      ),
    ).toBeInTheDocument();
    expect(
      within(sheet).getByText(/^A model may run in the cloud through .+, not on this computer/),
    ).toBeInTheDocument();
    await user.click(
      within(sheet).getByRole("button", { name: `Allow cloud models through ${OTHER}` }),
    );
    // Set up without a key, and nothing says one is missing.
    const row = (await within(section).findByRole("heading", { name: OTHER })).closest("li");
    if (!row) throw new Error("no row");
    expect(within(row).queryByText(/key is missing/)).toBeNull();
    expect(within(row).getByText("Ready")).toBeInTheDocument();
    // Only the note of its cloud models: nothing says what it gets stays here.
    expect(
      within(row).getByRole("button", { name: "What its cloud models get" }),
    ).toBeInTheDocument();
    expect(within(row).queryByRole("button", { name: "What's shared" })).toBeNull();
    expect(within(row).queryByRole("button", { name: "Review and turn on" })).toBeNull();
    expect(within(row).queryByText(/Stays on this computer|doesn't leave/)).toBeNull();
    expect(within(row).getByText(/may run in the cloud/)).toBeInTheDocument();
    // A key can still be given later.
    await user.click(within(row).getByRole("button", { name: "Add a key" }));
    expect(
      await screen.findByRole("dialog", { name: `Add a key for ${OTHER}` }),
    ).toBeInTheDocument();
  });

  it("shows a server's note of its cloud models apart from its own, and turns them on", async () => {
    // Ollama's own note is read; one feature now uses a model it runs in the cloud.
    const mock = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-local" });
    await mock.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const { user, api } = renderRoute("/settings", { api: mock });
    const read = vi.spyOn(api, "acknowledgeModelDisclosure");
    const section = await aiSection();
    const row = (await within(section).findByRole("heading", { name: "Ollama" })).closest("li");
    if (!row) throw new Error("no Ollama row");
    // The model picked may run in the cloud: said so, never as a fact.
    expect(
      await within(section).findByText(
        "gpt-oss:120b-cloud may run in the cloud, not on this computer.",
      ),
    ).toBeInTheDocument();
    // Its own note stays as read; the cloud models' one is asked for, as the step to take.
    expect(within(row).getByRole("button", { name: "What's shared" })).toHaveAttribute(
      "data-variant",
      "outline",
    );
    // Only the cloud models aren't turned on, and the row says where each kind of model runs.
    expect(within(row).getByText("Cloud models not turned on yet")).toBeInTheDocument();
    expect(within(row).queryByText("Not turned on yet")).toBeNull();
    expect(within(row).getByText(HERE_AND_CLOUD)).toBeInTheDocument();
    expect(within(row).queryByText(/Stays on this computer/)).toBeNull();
    const allow = within(row).getByRole("button", { name: "Allow its cloud models" });
    expect(allow).toHaveAttribute("data-variant", "default");
    // A server that takes no key gets no key button.
    expect(within(row).queryByRole("button", { name: /key/ })).toBeNull();
    await user.click(allow);
    const sheet = await screen.findByRole("dialog", {
      name: "Before PageLamp uses cloud models through Ollama",
    });
    expect(
      within(sheet).getByText(/^A model may run in the cloud through Ollama/),
    ).toBeInTheDocument();
    expect(within(sheet).queryByText(/this model/)).toBeNull();
    await user.click(
      within(sheet).getByRole("button", { name: "Allow cloud models through Ollama" }),
    );
    expect(read).toHaveBeenCalledWith(
      { kind: "provider", provider_id: "ollama" },
      false,
      expect.any(Number),
    );
    expect(
      await within(row).findByRole("button", { name: "What its cloud models get" }),
    ).toBeInTheDocument();
    // Allowed, they still go elsewhere; also while a model of this computer is chosen.
    expect(within(row).getByText("Ready")).toBeInTheDocument();
    expect(within(row).getByText(HERE_AND_CLOUD)).toBeInTheDocument();
    await user.click(
      within(section).getByRole("combobox", { name: "Model for Reading course calendars" }),
    );
    await user.click(await screen.findByRole("option", { name: /^qwen3\.5:9b/ }));
    await waitFor(() =>
      expect(within(section).queryByText(/may run in the cloud, not/)).toBeNull(),
    );
    expect(within(row).getByText(HERE_AND_CLOUD)).toBeInTheDocument();
  });

  it("says that only the models on this computer wait, with the cloud ones allowed", async () => {
    const mock = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const { provider_id } = await mock.addModelProvider("ollama", null, null);
    const ollama: BackendRef = { kind: "provider", provider_id };
    const [cloud] = await mock.modelDisclosure(ollama, false);
    await mock.acknowledgeModelDisclosure(ollama, false, cloud.version);
    await mock.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "qwen3.5:9b",
      effort: "lowest",
    });
    renderRoute("/settings", { api: mock });
    const section = await aiSection();
    const row = (await within(section).findByRole("heading", { name: "Ollama" })).closest("li");
    if (!row) throw new Error("no Ollama row");
    expect(within(row).getByText("Models on this computer not turned on yet")).toBeInTheDocument();
    expect(within(row).getByText(HERE_AND_CLOUD)).toBeInTheDocument();
  });

  it("adds a running Ollama in one click; nothing leaves this computer", async () => {
    const { user } = renderRoute("/settings");
    const section = await aiSection();
    expect(await within(section).findByText(/Not running\. Start it/)).toBeInTheDocument();
    await user.click(await within(section).findByRole("button", { name: "Use Ollama" }));
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses Ollama" });
    expect(
      within(sheet).getByText("It goes to Ollama on this computer and doesn't leave it."),
    ).toBeInTheDocument();
    expect(within(sheet).queryByRole("heading", { name: "Age" })).toBeNull();
    await user.click(within(sheet).getByRole("button", { name: "Turn on Ollama" }));
    expect(await within(section).findByText("Added")).toBeInTheDocument();
    expect(within(section).getByText("Stays on this computer · free")).toBeInTheDocument();
  });

  it("says what question (b) changes in the notes about the cloud, not in an on-device one", async () => {
    const CLOUD_RULE =
      "The text of a course's materials is sent only if you answered “Yes, it's allowed” for the " +
      "course. Before you answer, or if you aren't sure, none of it is sent.";
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-local" });
    await api.addModelProvider("openai", null, "sk-demo-typed-key-7Qx2");
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const { user } = renderRoute("/settings", { api });
    const section = await aiSection();
    async function note(provider: string, button: string, title: string) {
      const row = (await within(section).findByRole("heading", { name: provider })).closest("li");
      if (!row) throw new Error(`no ${provider} row`);
      await user.click(await within(row).findByRole("button", { name: button }));
      const sheet = await screen.findByRole("dialog", { name: title });
      const text = sheet.textContent ?? "";
      // What is sent, and what is never sent, is in each.
      expect(text).toContain("Never from a course marked “No AI” or with AI access turned off.");
      const rule = within(sheet).queryByText(CLOUD_RULE);
      await user.keyboard("{Escape}");
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      return { text, rule };
    }

    const own = await note("Ollama", "What's shared", "Before PageLamp uses Ollama");
    expect(own.rule).toBeNull();
    expect(own.text).toContain("It goes to Ollama on this computer and doesn't leave it.");
    // Nothing of a cloud service, or of the answer that only such a service goes by.
    expect(own.text).not.toMatch(/cloud|it's allowed|Before you answer/);

    const cloudModels = await note(
      "Ollama",
      "Allow its cloud models",
      "Before PageLamp uses cloud models through Ollama",
    );
    expect(cloudModels.rule).not.toBeNull();
    const service = await note("OpenAI", "Review and turn on", "Before PageLamp uses OpenAI");
    expect(service.rule).not.toBeNull();
  });

  it("asks again when what a service receives changed", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-disclosure-changed" });
    const section = await aiSection();
    expect(await within(section).findByText("Not turned on yet")).toBeInTheDocument();
    expect(within(section).getByText(/has changed since you last read it/)).toBeInTheDocument();
    await user.click(within(section).getByRole("button", { name: "Review and turn on" }));
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses Anthropic" });
    expect(within(sheet).getByText("This changed since you last read it.")).toBeInTheDocument();
  });

  it("says which note changed: the one of a server's cloud models apart from its own", async () => {
    const mock = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-local" });
    const status = mock.aiStatus;
    // Its cloud models' note was accepted in an older version; its own is current.
    vi.spyOn(mock, "aiStatus").mockImplementation(async () => {
      const s = await status();
      return {
        ...s,
        backends: s.backends.map((b) =>
          b.label === "Ollama" && b.cloud_disclosure
            ? { ...b, cloud_disclosure_acknowledged: b.cloud_disclosure.version - 1 }
            : b,
        ),
      };
    });
    const { user } = renderRoute("/settings", { api: mock });
    const section = await aiSection();
    const row = (await within(section).findByRole("heading", { name: "Ollama" })).closest("li");
    if (!row) throw new Error("no Ollama row");
    await user.click(within(row).getByRole("button", { name: "What's shared" }));
    const own = await screen.findByRole("dialog", { name: "Before PageLamp uses Ollama" });
    expect(within(own).queryByText("This changed since you last read it.")).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(within(row).getByRole("button", { name: /cloud models/ }));
    const cloud = await screen.findByRole("dialog", {
      name: "Before PageLamp uses cloud models through Ollama",
    });
    expect(within(cloud).getByText("This changed since you last read it.")).toBeInTheDocument();
  });

  it("offers to replace a key missing from the keychain, not to add a first one", async () => {
    const mock = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
    const status = mock.aiStatus;
    vi.spyOn(mock, "aiStatus").mockImplementation(async () => {
      const s = await status();
      return {
        ...s,
        providers: s.providers.map((p) => ({ ...p, key_last4: null })),
        backends: s.backends.map((b) => ({ ...b, problems: ["key_missing" as const] })),
      };
    });
    const { user } = renderRoute("/settings", { api: mock });
    const section = await aiSection();
    const row = (await within(section).findByRole("heading", { name: "OpenAI" })).closest("li");
    if (!row) throw new Error("no OpenAI row");
    await user.click(await within(row).findByRole("button", { name: "Replace key" }));
    expect(within(row).queryByRole("button", { name: "Add a key" })).toBeNull();
    expect(
      await screen.findByRole("dialog", { name: "Replace the key for OpenAI" }),
    ).toBeInTheDocument();
  });

  it("says why a provider stays when the keychain keeps its key", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-keychain-locked" });
    const section = await aiSection();
    const row = (await within(section).findByRole("heading", { name: "OpenAI" })).closest("li");
    if (!row) throw new Error("no OpenAI row");
    await user.click(within(row).getByRole("button", { name: "Remove" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove OpenAI?" });
    await user.click(within(dialog).getByRole("button", { name: "Remove" }));
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Technical details for OpenAI" }));
    expect(within(dialog).getByText(/Nothing was removed/)).toBeInTheDocument();
    expect(screen.queryByText("OpenAI removed")).toBeNull();
    // A new try starts without the earlier error.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await user.click(within(row).getByRole("button", { name: "Remove" }));
    const again = await screen.findByRole("alertdialog", { name: "Remove OpenAI?" });
    expect(within(again).queryByRole("alert")).toBeNull();
  });

  it("offers no key for Ollama on another computer", async () => {
    const mock = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    await mock.addModelProvider("ollama", "https://gpu.example.edu:11434", null);
    renderRoute("/settings", { api: mock });
    const section = await aiSection();
    const row = (await within(section).findByRole("heading", { name: "Ollama" })).closest("li");
    if (!row) throw new Error("no Ollama row");
    // Its row lists its actions (Remove at least) once the presets are in.
    await within(row).findByRole("button", { name: "Remove" });
    await waitFor(() => expect(within(row).queryByRole("button", { name: /key/ })).toBeNull());
  });

  it("offers a model only for what this build does, whatever else is routed", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "ai-key" });
    const status = await api.aiStatus();
    const choice = status.features[0]?.choice;
    // As a status of every feature would have them, routed by a build that runs them.
    vi.spyOn(api, "aiStatus").mockResolvedValue({
      ...status,
      features: (
        ["study_plan", "weekly_explanation", "weekly_note", "course_calendar"] as const
      ).map((feature) => ({ feature, choice })),
    });
    renderRoute("/settings", { api });
    const section = await aiSection();
    const heading = await within(section).findByRole("heading", { name: "Which model does what" });
    const features = heading.closest("section");
    if (!features) throw new Error("no features");
    const models = within(features).getAllByRole("combobox", { name: /^Model for / });
    expect(models.map((m) => m.getAttribute("aria-label"))).toEqual(
      AI_FEATURES.map((feature) => `Model for ${en.features.name[feature]}`),
    );
  });

  it("chooses and tests a model per feature", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-key" });
    const section = await aiSection();
    const model = await within(section).findByRole("combobox", {
      name: "Model for Reading course calendars",
    });
    expect(model).toHaveTextContent("gpt-6-luna");
    const row = model.closest("li");
    if (!row) throw new Error("no calendar row");
    await user.click(within(row).getByRole("button", { name: "Test" }));
    expect(await within(row).findByText("Works, answered in 0.9 s")).toBeInTheDocument();

    await user.click(model);
    await user.click(await screen.findByRole("option", { name: /gpt-6-preview-0929/ }));
    expect(await within(row).findByText(/has no price for gpt-6-preview-0929/)).toBeInTheDocument();
  });

  it("marks a model for the features it is suggested for, at providers that have one", async () => {
    // Keys of two providers: OpenAI has a mark for course calendars alone.
    const { user } = renderRoute("/settings", { scenario: "ai-keychain-locked" });
    const section = await aiSection();
    const marked = {
      study_plan: ["claude-sonnet-5 (suggested)"],
      weekly_explanation: ["claude-sonnet-5 (suggested)"],
      weekly_note: ["claude-haiku-4-5 (suggested)"],
      course_calendar: ["gpt-6-luna (suggested)", "claude-haiku-4-5 (suggested)"],
    };
    for (const feature of AI_FEATURES) {
      const name = `Model for ${en.features.name[feature]}`;
      await user.click(await within(section).findByRole("combobox", { name }));
      await screen.findByRole("option", { name: /claude-opus-5-5/ });
      const options = screen.getAllByRole("option").map((option) => option.textContent ?? "");
      expect(options.length, feature).toBeGreaterThan(5);
      const suggested = options.filter((text) => text.includes("suggested"));
      expect(
        suggested.map((text) => text.replace(/\s*\(/, " (")),
        feature,
      ).toEqual(marked[feature]);
      await user.keyboard("{Escape}");
    }
  });

  it("shows the budget, warns near it, and can remove it", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-budget" });
    const section = await aiSection();
    expect(await within(section).findByText("$4.96 of $5.00 used this month")).toBeInTheDocument();
    expect(
      within(section).getByText("You've used 99% of this month's budget."),
    ).toBeInTheDocument();
    await user.click(within(section).getByLabelText("No budget"));
    await user.click(within(section).getByRole("button", { name: "Save budget" }));
    expect(await within(section).findByText("$4.96 used this month")).toBeInTheDocument();
  });

  it("explains model errors by code", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-errors" });
    const section = await aiSection();
    expect(await within(section).findByText(/Couldn't load the models from/)).toBeInTheDocument();
    const row = (
      await within(section).findByRole("combobox", { name: "Model for Reading course calendars" })
    ).closest("li");
    if (!row) throw new Error("no row");
    await user.click(within(row).getByRole("button", { name: "Test" }));
    expect(
      await within(row).findByText("The provider is limiting requests. Try again in a moment."),
    ).toBeInTheDocument();
  });

  it("removes all AI data after asking", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-key" });
    const section = await aiSection();
    await within(section).findByText("Key ending in 7Qx2");
    await user.click(within(section).getByRole("button", { name: "Remove all AI data" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
    // It can't be undone, so it names the copy that would be the way back.
    expect(
      within(confirm).getByText(
        /The copy of your data that PageLamp made before its last update goes too, if there is one: .* you can't go back to the earlier version with it then\./,
      ),
    ).toBeInTheDocument();
    expect(within(confirm).getByText(/answers about sharing materials stay/)).toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Remove all" }));
    expect(await within(section).findByText(/No model set up yet/)).toBeInTheDocument();
  });
});

describe("asking a provider for its models, which contacts it with the key", () => {
  const PICKER = { name: "Model for Reading course calendars" };
  const openai: BackendRef = { kind: "provider", provider_id: "openai" };
  const anthropic: BackendRef = { kind: "provider", provider_id: "anthropic" };

  /** Settings with both lists loaded: two providers, the note of each accepted. */
  async function withTwoLists() {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-keychain-locked" });
    const list = vi.spyOn(api, "listModels");
    const rendered = renderRoute("/settings", { api });
    const section = await aiSection();
    const { queryClient } = rendered;
    await waitFor(() => {
      for (const backend of [openai, anthropic]) {
        expect(queryClient.getQueryData(aiKeys.models(backend))).toBeDefined();
      }
    });
    expect(list).toHaveBeenCalledTimes(2);
    list.mockClear();
    return { ...rendered, section, list };
  }

  /** The Test button of the calendar reading's row: the other features have rows of their own. */
  async function calendarTest(section: HTMLElement) {
    const row = (await within(section).findByRole("combobox", PICKER)).closest("li");
    if (!row) throw new Error("no row of the calendar reading");
    return within(row).getByRole("button", { name: "Test" });
  }

  async function rowOf(section: HTMLElement, name: string) {
    const row = (await within(section).findByRole("heading", { level: 3, name })).closest("li");
    if (!row) throw new Error(`no ${name} row`);
    return row;
  }

  async function replaceKey(user: UserEvent, row: HTMLElement) {
    await user.click(within(row).getByRole("button", { name: "Replace key" }));
    const dialog = await screen.findByRole("dialog", { name: "Replace the key for OpenAI" });
    await user.type(within(dialog).getByLabelText("API key"), "sk-demo-another-key-9Rz4");
    await user.click(within(dialog).getByRole("button", { name: "Check and replace" }));
    expect(await within(row).findByText("Key ending in 9Rz4")).toBeInTheDocument();
  }

  /** Adds OpenAI with a key; its note is open then. */
  async function addOpenAi(user: UserEvent, section: HTMLElement) {
    await user.click(await within(section).findByRole("button", { name: "Add an API key" }));
    const dialog = await screen.findByRole("dialog", { name: "Add an API key" });
    await user.type(within(dialog).getByLabelText("API key"), "sk-demo-typed-key-7Qx2");
    await user.click(within(dialog).getByRole("button", { name: "Check and add" }));
    return screen.findByRole("dialog", { name: "Before PageLamp uses OpenAI" });
  }

  async function accept(user: UserEvent, sheet: HTMLElement) {
    await user.click(within(sheet).getByLabelText("I meet OpenAI's age requirement."));
    await user.click(within(sheet).getByRole("button", { name: "Turn on OpenAI" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  }

  async function removeAll(user: UserEvent, section: HTMLElement) {
    await user.click(within(section).getByRole("button", { name: "Remove all AI data" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove all" }));
    return confirm;
  }

  async function removeAnthropic(user: UserEvent, section: HTMLElement) {
    const row = await rowOf(section, "Anthropic");
    await user.click(within(row).getByRole("button", { name: "Remove" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Remove Anthropic?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    return confirm;
  }

  it("waits until its note is accepted, says so, and then loads them by itself", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const list = vi.spyOn(api, "listModels");
    const { user } = renderRoute("/settings", { api });
    const section = await aiSection();
    const sheet = await addOpenAi(user, section);
    await user.click(within(sheet).getByRole("button", { name: "Not now" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    const WAITS = "OpenAI's models appear here once you accept its note above.";
    const picker = within(section).getByRole("combobox", PICKER);
    expect(picker).toHaveAccessibleDescription(WAITS);
    await user.click(picker);
    const group = await screen.findByRole("group", { name: "OpenAI · Not turned on yet" });
    const options = within(group).getAllByRole("option");
    expect(options.map((o) => o.textContent)).toEqual([WAITS]);
    expect(options[0]).toHaveAttribute("aria-disabled", "true");
    await user.keyboard("{Escape}");
    expect(list).not.toHaveBeenCalled();

    await user.click(within(section).getByRole("button", { name: "Review and turn on" }));
    await accept(user, await screen.findByRole("dialog", { name: "Before PageLamp uses OpenAI" }));
    await user.click(picker);
    expect(await screen.findByRole("option", { name: /^gpt-5\.4-mini/ })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: WAITS })).toBeNull();
    expect(list.mock.calls).toEqual([[openai]]);
  });

  it("doesn't ask when Settings opens with a note to read again, and keeps the choice", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-disclosure-changed" });
    const list = vi.spyOn(api, "listModels");
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await aiSection();
    const picker = await within(section).findByRole("combobox", PICKER);
    expect(picker).toHaveTextContent("claude-haiku-4-5");
    await user.click(picker);
    const chosen = await screen.findByRole("option", { name: /^claude-haiku-4-5/ });
    expect(chosen).toBeEnabled();
    expect(chosen).toHaveAttribute("aria-selected", "true");
    expect(
      screen.getByRole("option", {
        name: "Anthropic's models appear here once you accept its note above.",
      }),
    ).toHaveAttribute("aria-disabled", "true");
    await waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(list).not.toHaveBeenCalled();
  });

  it("tests no model before its note is accepted, and says what to do first", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-disclosure-changed" });
    const probe = vi.spyOn(api, "testModel");
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await aiSection();
    const test = await calendarTest(section);
    // It can still be reached, so the reason is heard with it.
    expect(test).toHaveAttribute("aria-disabled", "true");
    expect(test).toBeEnabled();
    expect(test).toHaveAccessibleDescription(
      /^Reading course calendars You can test this model once you have read and accepted Anthropic's note above\.\s*$/,
    );
    await user.click(test);
    expect(test).toHaveFocus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(queryClient.isMutating()).toBe(0));
    expect(probe).not.toHaveBeenCalled();

    await user.click(within(section).getByRole("button", { name: "Review and turn on" }));
    const sheet = await screen.findByRole("dialog", { name: "Before PageLamp uses Anthropic" });
    for (const box of within(sheet).queryAllByRole("checkbox")) await user.click(box);
    await user.click(within(sheet).getByRole("button", { name: "Turn on Anthropic" }));
    await waitFor(() => expect(test).not.toHaveAttribute("aria-disabled"));
    expect(test).toHaveAccessibleDescription(/^Reading course calendars\s*$/);
    await user.click(test);
    expect(await within(section).findByText(/^Works, answered in/)).toBeInTheDocument();
    expect(probe.mock.calls).toEqual([[anthropic, "claude-haiku-4-5"]]);
  });

  it("tests no cloud model through a server here before the note about those is accepted", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-local" });
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const probe = vi.spyOn(api, "testModel");
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await aiSection();
    const test = await calendarTest(section);
    expect(test).toHaveAttribute("aria-disabled", "true");
    // Ollama's own note is accepted: not that one.
    expect(test).toHaveAccessibleDescription(
      /You can test this model once you have read and accepted the note about Ollama's cloud models above\.\s*$/,
    );
    await user.click(test);
    await waitFor(() => expect(queryClient.isMutating()).toBe(0));
    expect(probe).not.toHaveBeenCalled();

    // One on this computer needs no other note.
    await user.click(within(section).getByRole("combobox", PICKER));
    await user.click(await screen.findByRole("option", { name: /^qwen3\.5:9b/ }));
    await waitFor(() => expect(test).not.toHaveAttribute("aria-disabled"));
    expect(within(section).queryByText(/^You can test this model once/)).toBeNull();
    await user.click(test);
    expect(await within(section).findByText(/^Works, answered in/)).toBeInTheDocument();
  });

  it("names both notes of a server here while neither is accepted, and then the one left", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const { provider_id } = await api.addModelProvider("ollama", null, null);
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const probe = vi.spyOn(api, "testModel");
    const { user } = renderRoute("/settings", { api });
    const section = await aiSection();
    const test = await calendarTest(section);
    // Nothing says yet where the model runs, so nothing says which of the two it needs.
    expect(test).toHaveAttribute("aria-disabled", "true");
    expect(test).toHaveAccessibleDescription(
      /You can test this model once you have read and accepted the note for it above: Ollama has one for models on this computer and one for its cloud models\.\s*$/,
    );

    // The one that isn't its own: Test still waits, and names the other.
    await user.click(within(section).getByRole("button", { name: "Review and turn on" }));
    await user.click(await screen.findByRole("button", { name: "Turn on Ollama" }));
    await waitFor(() =>
      expect(test).toHaveAccessibleDescription(
        /once you have read and accepted the note about Ollama's cloud models above\.\s*$/,
      ),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(test);
    expect(probe).not.toHaveBeenCalled();

    await user.click(within(section).getByRole("button", { name: "Allow its cloud models" }));
    await user.click(
      await screen.findByRole("button", { name: "Allow cloud models through Ollama" }),
    );
    await waitFor(() => expect(test).not.toHaveAttribute("aria-disabled"));
  });

  it("names the server's own note for a model here, with its cloud models allowed", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const { provider_id } = await api.addModelProvider("ollama", null, null);
    const ollama: BackendRef = { kind: "provider", provider_id };
    const [cloud] = await api.modelDisclosure(ollama, false);
    await api.acknowledgeModelDisclosure(ollama, false, cloud.version);
    await api.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "qwen3.5:9b",
      effort: "lowest",
    });
    renderRoute("/settings", { api });
    const section = await aiSection();
    expect(await calendarTest(section)).toHaveAccessibleDescription(
      /You can test this model once you have read and accepted Ollama's note above\.\s*$/,
    );
  });

  it("names the one note that a custom server here has", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const { provider_id } = await api.addModelProvider("custom", "http://127.0.0.1:8080/v1", null);
    const custom: BackendRef = { kind: "provider", provider_id };
    const model = (await api.listModels(custom))[0]?.id ?? "";
    await api.setFeatureModel("course_calendar", { backend: custom, model, effort: "lowest" });
    renderRoute("/settings", { api });
    const section = await aiSection();
    const row = await rowOf(section, "Other (OpenAI-compatible)");
    expect(within(row).getByRole("button", { name: "Allow its cloud models" })).toBeInTheDocument();
    expect(within(row).queryByRole("button", { name: "Review and turn on" })).toBeNull();
    expect(await calendarTest(section)).toHaveAccessibleDescription(
      /accepted the note about Other \(OpenAI-compatible\)'s cloud models above\.\s*$/,
    );
  });

  it("tests no model of a provider whose key is missing, with another one ready", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-keychain-locked" });
    await api.setFeatureModel("course_calendar", {
      backend: anthropic,
      model: "claude-haiku-4-5",
      effort: "lowest",
    });
    const status = api.aiStatus;
    // As the facade says it: the missing key goes before the note, which isn't accepted either.
    vi.spyOn(api, "aiStatus").mockImplementation(async () => {
      const s = await status();
      return {
        ...s,
        backends: s.backends.map((b) =>
          b.label === "Anthropic"
            ? {
                ...b,
                state: "needs_setup" as const,
                problems: ["key_missing" as const, "disclosure_changed" as const],
                disclosure_acknowledged: b.disclosure.version - 1,
              }
            : b,
        ),
      };
    });
    const probe = vi.spyOn(api, "testModel");
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await aiSection();
    const test = await calendarTest(section);
    expect(test).toHaveAttribute("aria-disabled", "true");
    expect(test).toHaveAccessibleDescription(
      /You can test this model once Anthropic is set up\. See above what is missing\.\s*$/,
    );
    await user.click(test);
    await waitFor(() => expect(queryClient.isMutating()).toBe(0));
    expect(probe).not.toHaveBeenCalled();

    // Another provider is ready: its models can be tested.
    await user.click(within(section).getByRole("combobox", PICKER));
    await user.click(await screen.findByRole("option", { name: /^gpt-6-luna/ }));
    await waitFor(() => expect(test).not.toHaveAttribute("aria-disabled"));
    await user.click(test);
    expect(await within(section).findByText(/^Works, answered in/)).toBeInTheDocument();
    expect(probe.mock.calls).toEqual([[openai, "gpt-6-luna"]]);
  });

  it("says that the models are loading, and nothing to wait for once they are there", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
    const models = await api.listModels(openai);
    let answer = () => {};
    vi.spyOn(api, "listModels").mockImplementation(
      () =>
        new Promise((resolve) => {
          answer = () => resolve(models);
        }),
    );
    const { user } = renderRoute("/settings", { api });
    const section = await aiSection();
    const picker = await within(section).findByRole("combobox", PICKER);
    // Where a screen reader hears it: the arrow keys skip the option that says it.
    expect(picker).toHaveAccessibleDescription("Loading the models…");
    await user.click(picker);
    expect(await screen.findByRole("option", { name: "Loading the models…" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    answer();
    expect(await screen.findByRole("option", { name: /^gpt-5\.4-mini/ })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "Loading the models…" })).toBeNull();
    await user.keyboard("{Escape}");
    expect(picker).not.toHaveAccessibleDescription();
  });

  it("still lists a server's models here while the cloud model chosen waits for its note", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-local" });
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const { user } = renderRoute("/settings", { api });
    const section = await aiSection();
    await user.click(await within(section).findByRole("combobox", PICKER));
    const group = await screen.findByRole("group", {
      name: "Ollama · Cloud models not turned on yet",
    });
    // Back to one on this computer, without allowing the cloud ones first.
    await user.click(await within(group).findByRole("option", { name: /^qwen3\.5:9b/ }));
    const row = await rowOf(section, "Ollama");
    expect(await within(row).findByText("Ready")).toBeInTheDocument();
    expect(within(row).getByText("Stays on this computer · free")).toBeInTheDocument();
  });

  it("asks only the provider whose key was replaced", async () => {
    const { user, section, list } = await withTwoLists();
    await replaceKey(user, await rowOf(section, "OpenAI"));
    expect(list.mock.calls).toEqual([[openai]]);
  });

  it("asks again with the new key while the list for the one before is still on its way", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
    let failFirst = () => {};
    const list = vi.spyOn(api, "listModels").mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          failFirst = () =>
            reject(new ApiError("model", "Refused.", { model_error: "auth_rejected" }));
        }),
    );
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await aiSection();
    const row = await rowOf(section, "OpenAI");
    await waitFor(() => expect(list).toHaveBeenCalledTimes(1));
    await replaceKey(user, row);
    await waitFor(() => expect(list.mock.calls).toEqual([[openai], [openai]]));
    await waitFor(() => expect(queryClient.getQueryData(aiKeys.models(openai))).toBeDefined());
    // What the provider said of the old key is no news any more.
    await act(async () => failFirst());
    expect(within(section).queryByText(/Couldn't load the models/)).toBeNull();
    await user.click(within(section).getByRole("combobox", PICKER));
    expect(await screen.findByRole("option", { name: /^gpt-5\.4-mini/ })).toBeInTheDocument();
  });

  it("forgets the list of a provider removed, and asks no other", async () => {
    const { user, section, list, queryClient } = await withTwoLists();
    await removeAnthropic(user, section);
    await waitFor(() =>
      expect(within(section).queryByRole("heading", { name: "Anthropic" })).toBeNull(),
    );
    await waitFor(() => expect(queryClient.getQueryData(aiKeys.models(anthropic))).toBeUndefined());
    expect(queryClient.getQueryData(aiKeys.models(openai))).toBeDefined();
    expect(list).not.toHaveBeenCalled();
  });

  it("forgets every list with all AI data, also when a provider stays", async () => {
    const { user, section, list, queryClient } = await withTwoLists();
    const confirm = await removeAll(user, section);
    // OpenAI's key stays in the keychain; its note is to be accepted again.
    expect(await within(confirm).findByRole("alert")).toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    const row = await rowOf(section, "OpenAI");
    await waitFor(() => expect(within(row).getByText("Not turned on yet")).toBeInTheDocument());
    await waitFor(() =>
      expect(queryClient.getQueryCache().findAll({ queryKey: aiKeys.modelLists })).toEqual([]),
    );
    expect(list).not.toHaveBeenCalled();
  });

  it.each([
    {
      what: "all AI data",
      mayAsk: [],
      start: removeAll,
      hold: (api: PageLampApi, until: Promise<void>) => {
        const remove = api.removeAllAiData;
        // OpenAI's key stays in the keychain, and its note is to be accepted again.
        vi.spyOn(api, "removeAllAiData").mockImplementation(() => until.then(remove));
      },
    },
    {
      what: "Anthropic",
      mayAsk: [[openai]],
      start: removeAnthropic,
      hold: (api: PageLampApi, until: Promise<void>) => {
        const remove = api.removeModelProvider;
        vi.spyOn(api, "removeModelProvider").mockImplementation((id) =>
          until.then(() => remove(id)),
        );
      },
    },
  ])(
    "asks none that a removal took away or left without its note, also if it ended elsewhere ($what)",
    async ({ start, hold, mayAsk }) => {
      const { api, user, router, section, list, queryClient } = await withTwoLists();
      let goOn = () => {};
      hold(
        api,
        new Promise((resolve) => {
          goOn = resolve;
        }),
      );
      const confirm = await start(user, section);
      await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
      // A page that shows nothing of the AI setup.
      await act(() => router.navigate("/connect"));
      await waitFor(() => expect(section).not.toBeInTheDocument());
      expect(queryClient.isMutating()).toBe(1);
      await act(async () => goOn());
      await waitFor(() => expect(queryClient.isMutating() + queryClient.isFetching()).toBe(0));

      // Late enough for every list to be asked for again, by the status Settings opens with.
      vi.spyOn(Date, "now").mockReturnValue(Date.now() + 6 * 60_000);
      await act(() => router.navigate("/settings"));
      const again = await aiSection();
      await rowOf(again, "OpenAI");
      await waitFor(() =>
        expect(within(again).queryByRole("heading", { name: "Anthropic" })).toBeNull(),
      );
      await waitFor(() => expect(queryClient.isFetching()).toBe(0));
      expect(list.mock.calls).toEqual(mayAsk);
    },
  );

  it("asks once more for a provider that was removed outside the app and added again", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
    const list = vi.spyOn(api, "listModels");
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await aiSection();
    await waitFor(() => expect(queryClient.getQueryData(aiKeys.models(openai))).toBeDefined());
    await api.removeModelProvider("openai");
    act(() => void window.dispatchEvent(new Event("focus")));
    expect(await within(section).findByText(/No model set up yet/)).toBeInTheDocument();
    expect(list).toHaveBeenCalledTimes(1);

    // Another key: the list it had doesn't count.
    const sheet = await addOpenAi(user, section);
    await waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(list).toHaveBeenCalledTimes(1);
    await accept(user, sheet);
    await waitFor(() => expect(list.mock.calls).toEqual([[openai], [openai]]));
  });

  it.each(["read at once", "slow to read", "not readable at first"] as const)(
    "asks none that was removed and added again outside the app while another page showed (status %s)",
    async (how) => {
      const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
      const list = vi.spyOn(api, "listModels");
      const { router, queryClient } = renderRoute("/settings", { api });
      const section = await aiSection();
      await waitFor(() => expect(queryClient.getQueryData(aiKeys.models(openai))).toBeDefined());
      list.mockClear();
      // A page that shows nothing of the AI setup.
      await act(() => router.navigate("/connect"));
      await waitFor(() => expect(section).not.toBeInTheDocument());

      await api.removeModelProvider("openai");
      await api.addModelProvider("openai", null, "sk-demo-typed-key-7Qx2");
      await api.setFeatureModel("course_calendar", {
        backend: openai,
        model: "gpt-6-luna",
        effort: "lowest",
      });
      // Late enough for the list to be asked for again, by the status Settings opens with.
      vi.spyOn(Date, "now").mockReturnValue(Date.now() + 6 * 60_000);
      const read = api.aiStatus;
      const status = vi.spyOn(api, "aiStatus");
      if (how === "slow to read") {
        status.mockImplementation(async () => {
          await new Promise((resolve) => setTimeout(resolve, 100));
          return read();
        });
      } else if (how === "not readable at first") {
        status.mockRejectedValue(new Error("Synthetic failure"));
      }
      act(() => void window.dispatchEvent(new Event("focus")));
      // Settings opens at once, or after what the return to the window asks for.
      if (how !== "slow to read") {
        await waitFor(() => expect(queryClient.isFetching()).toBe(0));
        status.mockImplementation(read);
      }

      await act(() => router.navigate("/settings"));
      const row = await rowOf(await aiSection(), "OpenAI");
      expect(await within(row).findByText("Not turned on yet")).toBeInTheDocument();
      await waitFor(() => expect(queryClient.isFetching()).toBe(0));
      expect(list).not.toHaveBeenCalled();
    },
  );

  it("asks no provider because the AI settings can't be read after a removal", async () => {
    const { api, user, section, list, queryClient } = await withTwoLists();
    const remove = api.removeModelProvider;
    const status = vi.spyOn(api, "aiStatus");
    vi.spyOn(api, "removeModelProvider").mockImplementation(async (id) => {
      status.mockRejectedValue(new Error("Synthetic failure"));
      return remove(id);
    });
    await removeAnthropic(user, section);
    expect(
      await within(section).findByText(/^Couldn't load the AI settings\./),
    ).toBeInTheDocument();
    await waitFor(() => expect(queryClient.isMutating() + queryClient.isFetching()).toBe(0));
    // Both still show, as they were read before. Something redraws them: a model is tried.
    const test = within(section).getAllByRole("button", { name: "Test" })[0];
    if (!test) throw new Error("no Test button");
    await user.click(test);
    await waitFor(() => expect(queryClient.isMutating()).toBe(0));
    expect(list).not.toHaveBeenCalled();

    status.mockRestore();
    act(() => void window.dispatchEvent(new Event("focus")));
    await waitFor(() =>
      expect(within(section).queryByRole("heading", { name: "Anthropic" })).toBeNull(),
    );
    await waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(list).not.toHaveBeenCalled();
  });

  describe("when Remove all fails and the provider stays ready", () => {
    function failing(api: PageLampApi) {
      vi.spyOn(api, "removeAllAiData").mockRejectedValue(new ApiError("busy", "Nothing removed."));
    }

    async function tryToRemoveAll(user: UserEvent, section: HTMLElement) {
      const confirm = await removeAll(user, section);
      expect(await within(confirm).findByRole("alert")).toBeInTheDocument();
      await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    }

    it("keeps its list, so no other change asks for it again", async () => {
      const { api, user, section, list, queryClient } = await withTwoLists();
      failing(api);
      await tryToRemoveAll(user, section);
      await user.click(within(section).getByLabelText("No budget"));
      await user.click(within(section).getByRole("button", { name: "Save budget" }));
      expect(await screen.findByText("Budget saved")).toBeInTheDocument();
      await waitFor(() => expect(queryClient.isFetching()).toBe(0));
      expect(list).not.toHaveBeenCalled();
    });

    it("still shows a list that was on its way", async () => {
      const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
      failing(api);
      const models = await api.listModels(openai);
      let answer = () => {};
      const list = vi.spyOn(api, "listModels").mockImplementation(
        () =>
          new Promise((resolve) => {
            answer = () => resolve(models);
          }),
      );
      const { user, queryClient } = renderRoute("/settings", { api });
      const section = await aiSection();
      await waitFor(() => expect(list).toHaveBeenCalledTimes(1));
      await tryToRemoveAll(user, section);
      await act(async () => answer());
      await waitFor(() => expect(queryClient.isFetching()).toBe(0));
      await user.click(within(section).getByRole("combobox", PICKER));
      expect(await screen.findByRole("option", { name: /^gpt-5\.4-mini/ })).toBeInTheDocument();
      expect(screen.queryByRole("option", { name: "Loading the models…" })).toBeNull();
      expect(list).toHaveBeenCalledTimes(1);
    });
  });

  it("asks again when Settings opens after 5 minutes, not before", async () => {
    const { router, section, list } = await withTwoLists();
    async function reopen() {
      await act(() => router.navigate("/courses"));
      await waitFor(() => expect(section).not.toBeInTheDocument());
      await act(() => router.navigate("/settings"));
      await within(await aiSection()).findByRole("combobox", PICKER);
    }
    const opened = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(opened + 4 * 60_000);
    await reopen();
    expect(list).not.toHaveBeenCalled();
    clock.mockReturnValue(opened + 6 * 60_000);
    await reopen();
    await waitFor(() => expect(list.mock.calls).toEqual([[openai], [anthropic]]));
  });
});
