import { act, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DEMO101 } from "@/features/course/testing";
import { calendarToInput } from "@/lib/calendarInput";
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
import { createMockApi } from "./mock";
import { useCourseCalendar, useProposalPreview, useSyllabusReadingOffers } from "./proposalQueries";
import { useCourseOverview, useSessionCourses } from "./queries";
import type { CourseDatesInput } from "./types";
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

const PROPOSED = "canvas:canvas.demo.test/course/332"; // "proposals": an AI proposal waits

/** What the command line can change of a course's dates: an open course with a proposal answered. */
function Dates({ proposalId, edits }: { proposalId: number; edits: CourseDatesInput }) {
  useRefreshOnWindowFocus();
  const asked = [
    useCourseOverview(PROPOSED),
    useCourseCalendar(PROPOSED),
    useProposalPreview(proposalId, edits),
    useSyllabusReadingOffers(),
    useSessionCourses(PROPOSED),
  ];
  return <p>{asked.every((q) => q.isSuccess) ? "All shown" : "Loading"}</p>;
}

it("reads the course, its proposed dates and what they change again when the window is back", async () => {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "proposals" });
  const [proposal] = (await api.courseCalendar(PROPOSED)).proposals;
  if (!proposal) throw new Error("the course has a proposal");
  const edits = calendarToInput(proposal.calendar);
  renderWithProviders(<Dates proposalId={proposal.id} edits={edits} />, { api });
  await screen.findByText("All shown");
  const again = [
    vi.spyOn(api, "courseOverview"),
    vi.spyOn(api, "courseCalendar"),
    vi.spyOn(api, "previewCalendarProposal"),
    vi.spyOn(api, "syllabusReadingOffers"),
    vi.spyOn(api, "sessionCourses"),
  ];
  act(() => void window.dispatchEvent(new Event("focus")));
  await waitFor(() => {
    for (const call of again) expect(call).toHaveBeenCalledTimes(1);
  });
});

it("has saved a sharing answer without waiting for Codex's status", async () => {
  const { api, user, again } = await show();
  // As while a reading through the plan runs: it answers once that is done.
  vi.spyOn(api, "codexStatus").mockReturnValue(new Promise(() => {}));
  await user.click(screen.getByRole("button", { name: "No" }));
  expect(await screen.findByText("Saved")).toBeInTheDocument();
  for (const call of again) expect(call).toHaveBeenCalled();
});
