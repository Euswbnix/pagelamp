import { useQuery } from "@tanstack/react-query";
import { act, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DEMO101 } from "@/features/course/testing";
import { explainKeys } from "@/features/explain/useExplanation";
import { weeklyNoteKeys } from "@/features/weekly-note/useWeeklyNote";
import { renderWithProviders } from "@/test/render";
import type { BackendRef } from "./ai";
import {
  useAiStatus,
  useCodexStatus,
  useCostEstimate,
  useLocalServers,
  useModels,
  useSetCourseMaterialSharing,
} from "./ai-queries";
import { useApi } from "./context";
import { createMockApi } from "./mock";
import { useRefreshOnWindowFocus } from "./windowFocus";

// What a change or the student's return to the window asks again, and what it doesn't: Codex's
// status, which waits for a reading through the plan, and the calls to the model servers.

const OPENAI: BackendRef = { kind: "provider", provider_id: "openai" };

/** Everything of the AI setup that a screen can show, at once. */
function Screen() {
  useRefreshOnWindowFocus();
  const save = useSetCourseMaterialSharing();
  const asked = [
    useAiStatus(),
    useCostEstimate({ feature: "course_calendar", courses: [DEMO101] }),
    useCodexStatus(),
    useLocalServers(),
    useModels(OPENAI),
  ];
  return (
    <>
      <button
        type="button"
        onClick={() => save.mutate({ courseId: DEMO101, answer: "not_allowed" })}
      >
        No
      </button>
      <p>{asked.every((q) => q.isSuccess) ? "All shown" : "Loading"}</p>
      <p>{save.isSuccess ? "Saved" : "Not saved"}</p>
    </>
  );
}

async function show() {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
  const rendered = renderWithProviders(<Screen />, { api });
  await screen.findByText("All shown");
  return {
    ...rendered,
    again: [vi.spyOn(api, "aiStatus"), vi.spyOn(api, "estimateGeneration")],
    not: [
      vi.spyOn(api, "codexStatus"),
      vi.spyOn(api, "detectLocalServers"),
      vi.spyOn(api, "listModels"),
    ],
  };
}

it("asks for the AI setup again when the window is back, but for Codex and the servers", async () => {
  const { again, not } = await show();
  act(() => void window.dispatchEvent(new Event("focus")));
  await waitFor(() => {
    for (const call of again) expect(call).toHaveBeenCalledTimes(1);
  });
  for (const call of not) expect(call).not.toHaveBeenCalled();
});

it("has saved a sharing answer without waiting for Codex's status", async () => {
  const { api, user, again } = await show();
  // As while a reading through the plan runs: it answers once that is done.
  vi.spyOn(api, "codexStatus").mockReturnValue(new Promise(() => {}));
  await user.click(screen.getByRole("button", { name: "No" }));
  expect(await screen.findByText("Saved")).toBeInTheDocument();
  for (const call of again) expect(call).toHaveBeenCalled();
});

it("asks for notes and explanations again when the window is back: the CLI writes them too", async () => {
  function Notes() {
    useRefreshOnWindowFocus();
    const api = useApi();
    const asked = [
      useQuery({ queryKey: weeklyNoteKeys.notes(), queryFn: () => api.weeklyNotes() }),
      useQuery({
        queryKey: explainKeys.saved(DEMO101, null),
        queryFn: () => api.savedExplanations(DEMO101, null),
      }),
    ];
    return <p>{asked.every((q) => q.isSuccess) ? "All shown" : "Loading"}</p>;
  }
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
  renderWithProviders(<Notes />, { api });
  await screen.findByText("All shown");
  const again = [vi.spyOn(api, "weeklyNotes"), vi.spyOn(api, "savedExplanations")];
  act(() => void window.dispatchEvent(new Event("focus")));
  await waitFor(() => {
    for (const call of again) expect(call).toHaveBeenCalledTimes(1);
  });
});
