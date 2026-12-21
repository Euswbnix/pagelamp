import { useQuery } from "@tanstack/react-query";
import { act, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { expect, it, vi } from "vitest";
import { DEMO101 } from "@/features/course/testing";
import { explainKeys } from "@/features/explain/useExplanation";
import { weeklyNoteKeys } from "@/features/weekly-note/useWeeklyNote";
import { calendarToInput } from "@/lib/calendarInput";
import { renderWithProviders } from "@/test/render";
import type { BackendRef } from "./ai";
import {
  aiKeys,
  useAiStatus,
  useCodexStatus,
  useCostEstimate,
  useLocalServers,
  useModels,
  useSetCourseMaterialSharing,
  useSetFeatureModel,
  useSetMonthlyBudget,
} from "./ai-queries";
import { useApi } from "./context";
import { createMockApi } from "./mock";
import {
  useCourseCalendar,
  useProposalPreview,
  useSetCalendarSources,
  useSyllabusReadingOffers,
} from "./proposalQueries";
import { queryKeys, useCourseOverview, useSessionCourses, useSetCoursePolicy } from "./queries";
import { useForgetRemovedCourse } from "./removalQueries";
import type { CourseDatesInput } from "./types";
import { useRefreshOnWindowFocus } from "./windowFocus";

// What a change or the student's return to the window asks again, and what it doesn't: Codex's
// status, which waits for a reading through the plan, and the calls to the model servers. A
// provider's model list (asked for with its key) has a key outside all the others.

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

async function show(ui = <Screen />) {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
  const rendered = renderWithProviders(ui, { api });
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

/** The same screen, and then one that shows nothing of it. */
function ScreenLeft() {
  useRefreshOnWindowFocus();
  const [shown, setShown] = useState(true);
  return shown ? (
    <>
      <Screen />
      <button type="button" onClick={() => setShown(false)}>
        Leave
      </button>
    </>
  ) : (
    <p>Another screen</p>
  );
}

it("asks for nothing and forgets the status when no screen shows the AI setup", async () => {
  // The next screen goes by the status it finds, also in what it asks a provider for.
  const { user, again, not, queryClient } = await show(<ScreenLeft />);
  await user.click(screen.getByRole("button", { name: "Leave" }));
  expect(screen.getByText("Another screen")).toBeInTheDocument();
  expect(queryClient.getQueryData(aiKeys.status())).toBeDefined();
  act(() => void window.dispatchEvent(new Event("focus")));
  await waitFor(() => expect(queryClient.isFetching()).toBe(0));
  expect(queryClient.getQueryData(aiKeys.status())).toBeUndefined();
  for (const call of [...again, ...not]) expect(call).not.toHaveBeenCalled();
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

/** A change of each file of hooks, and one of the AI setup's own that says nothing of a key. */
function Changes() {
  const list = useModels(OPENAI);
  const status = useAiStatus();
  const changes = {
    model: useSetFeatureModel(),
    budget: useSetMonthlyBudget(),
    sharing: useSetCourseMaterialSharing(),
    policy: useSetCoursePolicy(),
    materials: useSetCalendarSources(),
    forget: useForgetRemovedCourse(),
  };
  const { model, budget, sharing, policy, materials, forget } = changes;
  const buttons = {
    model: () => model.mutate({ feature: "course_calendar", choice: null }),
    budget: () => budget.mutate(1_000_000),
    sharing: () => sharing.mutate({ courseId: DEMO101, answer: "not_sure" }),
    policy: () => policy.mutate({ courseId: DEMO101, policy: "learning_aid", note: null }),
    materials: () => materials.mutate({ courseId: DEMO101, include: [], exclude: [] }),
    forget: () => forget.mutate({ removedId: "removed-1" }),
  };
  return (
    <>
      {Object.entries(buttons).map(([name, change]) => (
        <button key={name} type="button" onClick={change}>
          {name} {changes[name as keyof typeof changes].isSuccess ? "saved" : ""}
        </button>
      ))}
      <p>{list.isSuccess && status.isSuccess ? "All shown" : "Loading"}</p>
    </>
  );
}

it("asks a provider for its models again for no change, and for no sync", async () => {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "ai-key" });
  vi.spyOn(api, "forgetRemovedCourse").mockResolvedValue(undefined);
  const list = vi.spyOn(api, "listModels");
  const status = vi.spyOn(api, "aiStatus");
  const { user, queryClient } = renderWithProviders(<Changes />, { api });
  await screen.findByText("All shown");
  expect(list).toHaveBeenCalledTimes(1);

  for (const name of ["model", "budget", "sharing", "policy", "materials", "forget"]) {
    const before = status.mock.calls.length;
    await user.click(screen.getByRole("button", { name }));
    expect(await screen.findByRole("button", { name: `${name} saved` })).toBeInTheDocument();
    // It did refresh what is stored here.
    expect(status.mock.calls.length, name).toBeGreaterThan(before);
  }
  // The end of a sync, and "check again".
  await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
  await act(() => queryClient.invalidateQueries({ queryKey: aiKeys.all }));
  expect(list).toHaveBeenCalledTimes(1);
});
