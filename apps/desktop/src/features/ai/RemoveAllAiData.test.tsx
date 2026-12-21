import { screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { GenEvent } from "@/api/ai";
import { aiKeys } from "@/api/ai-queries";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import type { MockScenario } from "@/api/mock/fixtures";
import { renderRoute } from "@/test/render";

const DEMO101 = "folder:demo-courses/course/DEMO101";

async function openDialog(scenario: MockScenario) {
  const api = createMockApi({ latencyMs: 0, scenario });
  const { user, queryClient } = renderRoute("/settings", { api });
  const button = await screen.findByRole("button", { name: "Remove all AI data" });
  // The dialog's words follow the ChatGPT sign-in: wait until it has been read.
  await waitFor(() => expect(queryClient.getQueryData(aiKeys.codex())).toBeDefined());
  await user.click(button);
  const dialog = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
  return { dialog, user, api };
}

describe("Remove all AI data", () => {
  // Deleted for good, and the only way back to the version before: said wherever it is asked.
  it.each(["ai-key", "codex-plus"] as const)(
    "says that the copy from before the last update goes too (%s)",
    async (scenario) => {
      const { dialog } = await openDialog(scenario);
      expect(dialog).toHaveTextContent(
        "The copy of your data that PageLamp made before its last update goes too, if there is one: it can hold AI text, and you can't go back to the earlier version with it then.",
      );
      // The line beside the button, behind the dialog.
      expect(
        screen.getByText(
          /The copy of your data from before the last update goes too, if there is one\.$/,
        ),
      ).toBeInTheDocument();
    },
  );

  it("names the ChatGPT sign-out when there is one to undo", async () => {
    const { dialog } = await openDialog("codex-plus");
    expect(within(dialog).getByText(/signs PageLamp's Codex out of ChatGPT/)).toBeInTheDocument();
    expect(within(dialog).getByText(/what PageLamp's AI features wrote/)).toBeInTheDocument();
    expect(
      within(dialog).getByText(/calendar you accepted .* stays, with its AI label/),
    ).toBeInTheDocument();
  });

  it.each(["ai-key", "codex-signed-out"] as const)(
    "doesn't mention ChatGPT without a ChatGPT sign-in (%s)",
    async (scenario) => {
      const { dialog } = await openDialog(scenario);
      expect(within(dialog).getByText(/what PageLamp's AI features wrote\./)).toBeInTheDocument();
      expect(within(dialog).getByText(/stays, with its AI label/)).toBeInTheDocument();
      expect(within(dialog).queryByText(/ChatGPT|Codex/)).toBeNull();
      expect(within(dialog).queryByText(/every plan and explanation/)).toBeNull();
    },
  );

  it("never says all was removed when the keychain keeps a key, and shows what stayed", async () => {
    const { dialog, user } = await openDialog("ai-keychain-locked");
    await user.click(within(dialog).getByRole("button", { name: "Remove all" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Something unexpected went wrong.",
    );
    await user.click(
      within(dialog).getByRole("button", { name: "Technical details for Remove all AI data" }),
    );
    expect(
      within(dialog).getByText(/delete the API key of openai: it is still there \(`llm:openai`\)/),
    ).toBeInTheDocument();
    expect(screen.queryByText("All AI data removed")).toBeNull();
    // Behind it, Settings shows what is left: the provider whose key stayed, its note to read.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    const row = (await screen.findByRole("heading", { name: "OpenAI" })).closest("li");
    if (!row) throw new Error("no OpenAI row");
    await waitFor(() => expect(within(row).getByText("Not turned on yet")).toBeInTheDocument());
    expect(screen.queryByRole("heading", { name: "Anthropic" })).toBeNull();
    // A new try starts without the earlier error.
    await user.click(screen.getByRole("button", { name: "Remove all AI data" }));
    const again = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
    expect(within(again).queryByRole("alert")).toBeNull();
  });

  it("keeps the dialog and its error when Settings can't be read again after it", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "ai-keychain-locked" });
    const { user, queryClient } = renderRoute("/settings", { api });
    const button = await screen.findByRole("button", { name: "Remove all AI data" });
    await waitFor(() => expect(queryClient.getQueryData(aiKeys.codex())).toBeDefined());
    await user.click(button);
    const dialog = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
    // The key that stayed can't be read either: reading the AI settings again fails.
    const remove = api.removeAllAiData;
    vi.spyOn(api, "removeAllAiData").mockImplementation(async () => {
      vi.spyOn(api, "aiStatus").mockRejectedValue(new Error("Synthetic failure"));
      return remove();
    });
    await user.click(within(dialog).getByRole("button", { name: "Remove all" }));
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument();
    expect(await screen.findByText(/^Couldn't load the AI settings\./)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: /^Technical details/ })).toBeInTheDocument();
    expect(screen.getByRole("alertdialog", { name: "Remove all AI data?" })).toBe(dialog);
  });

  it("says a provider added meanwhile stays, not that a sync runs, when it ends busy", async () => {
    const { dialog, user, api } = await openDialog("ai-key");
    vi.spyOn(api, "removeAllAiData").mockRejectedValue(
      new ApiError(
        "busy",
        "Removed 1 provider(s), 0 usage record(s) and 0 generated text(s), but openai was added while this ran and stays, with its key. Run this again to remove it.",
      ),
    );
    await user.click(within(dialog).getByRole("button", { name: "Remove all" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "A model provider was added while this ran, so it stays; the rest was removed. Run it again to remove it too.",
    );
    expect(within(dialog).queryByText(/sync is already running/)).toBeNull();
    expect(screen.queryByText("All AI data removed")).toBeNull();
  });

  const CODEX_BUSY =
    "Codex is running, or a model provider was added while this ran: not everything was removed. Run it again once Codex has stopped.";

  it("says Codex is running while it reads a syllabus, and works once it has finished", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 100, scenario: "codex-plus" });
    const { user, queryClient } = renderRoute("/settings", { api });
    const button = await screen.findByRole("button", { name: "Remove all AI data" });
    await waitFor(() => expect(queryClient.getQueryData(aiKeys.codex())).toBeDefined());
    await user.click(button);
    const dialog = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
    const events: GenEvent[] = [];
    const options = { override_budget: false };
    const reading = api.readCourseCalendar(DEMO101, "gen-1", options, (e) => events.push(e));
    await waitFor(() => expect(events.map((e) => e.type)).toContain("started"));
    await user.click(within(dialog).getByRole("button", { name: "Remove all" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(CODEX_BUSY);
    await reading;
    await user.click(within(dialog).getByRole("button", { name: "Remove all" }));
    expect(await screen.findByText("All AI data removed")).toBeInTheDocument();
  });

  it.each([
    // Signing in elsewhere keeps Codex busy, and its sign-in reads as signed out meanwhile.
    ["reads as signed out", "codex-signed-out"],
    // The facade's codex_status waits for a reading of this app to finish: the error doesn't.
    ["waits for a reading", "codex-plus"],
  ] as const)(
    "says at once that Codex may be running when its sign-in %s",
    async (how, scenario) => {
      const api = createMockApi({ latencyMs: 0, scenario });
      if (how === "waits for a reading") {
        vi.spyOn(api, "codexStatus").mockImplementation(() => new Promise(() => {}));
      }
      vi.spyOn(api, "removeAllAiData").mockRejectedValue(
        new ApiError("busy", "Codex is in use by another PageLamp window or command."),
      );
      const { user } = renderRoute("/settings", { api });
      await user.click(await screen.findByRole("button", { name: "Remove all AI data" }));
      const dialog = await screen.findByRole("alertdialog", { name: "Remove all AI data?" });
      await user.click(within(dialog).getByRole("button", { name: "Remove all" }));
      expect(await within(dialog).findByRole("alert")).toHaveTextContent(CODEX_BUSY);
    },
  );
});
