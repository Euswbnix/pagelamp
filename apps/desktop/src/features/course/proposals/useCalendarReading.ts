import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef } from "react";
import { useApi } from "@/api/context";
import { toApiError } from "@/api/errors";
import { queryKeys } from "@/api/queries";
import { type ReadingState, useCalendarReadings, useReadingState } from "@/stores/calendarReadings";
import { useCloudReadings } from "@/stores/cloudReadings";
import { useCourseTab } from "../useCourseParams";

/**
 * One "Read the syllabus with AI" run (calendar design §7.3): its GenEvents as state, Stop
 * (cancel_generation), and a refresh of everything afterwards (the proposal, usage, the cap).
 * The state is the course's, above the pages: another visit shows the same run. How it ended is
 * told once, and forgotten when the student leaves.
 */
export function useCalendarReading(courseId: string) {
  const api = useApi();
  const client = useQueryClient();
  const state = useReadingState(courseId);
  const [tab] = useCourseTab();
  useForgetWhenLeft(courseId, tab === "timeline");

  const start = useCallback(
    async (overrideBudget: boolean) => {
      const { single, setSingle } = useCalendarReadings.getState();
      if (single[courseId]?.phase === "running") return;
      const id = crypto.randomUUID();
      const set = (next: ReadingState) => setSingle(courseId, () => next);
      const update = (patch: Partial<Extract<ReadingState, { phase: "running" }>>) =>
        setSingle(courseId, (s) => (s.phase === "running" ? { ...s, ...patch } : s));
      set({
        phase: "running",
        id,
        backend: null,
        model: null,
        onDevice: false,
        stage: null,
        stopping: false,
      });
      try {
        const proposal = await api.readCourseCalendar(
          courseId,
          id,
          { override_budget: overrideBudget },
          (event) => {
            if (event.type === "started") {
              const { backend_label, model, on_device } = event;
              if (!on_device) useCloudReadings.getState().started(id, courseId);
              update({ backend: backend_label, model, onDevice: on_device });
            } else if (event.type === "stage") {
              update({ stage: event.stage });
            }
          },
        );
        set({ phase: "done", proposal });
      } catch (error) {
        const stopped = toApiError(error).kind === "cancelled";
        useCloudReadings.getState().ended(id, stopped);
        set(stopped ? { phase: "stopped" } : { phase: "failed", error });
      } finally {
        useCloudReadings.getState().ended(id);
        await client.invalidateQueries({ queryKey: queryKeys.all });
      }
    },
    [api, client, courseId],
  );

  const stop = useCallback(async () => {
    const { single, setSingle } = useCalendarReadings.getState();
    const running = single[courseId];
    if (running?.phase !== "running") return;
    setSingle(courseId, (s) => (s.phase === "running" ? { ...s, stopping: true } : s));
    await api.cancelGeneration(running.id);
  }, [api, courseId]);

  return { state, start, stop };
}

/**
 * Forget how the course's reading ended once the student leaves the Timeline tab; a running one
 * stays. `visible`: the tab is there, hidden, while another one is open, and tells nothing then.
 */
function useForgetWhenLeft(courseId: string, visible: boolean) {
  const shown = useRef<string | null>(null);
  useEffect(() => {
    if (!visible) return;
    shown.current = courseId;
    return () => {
      shown.current = null;
      const { single, setSingle } = useCalendarReadings.getState();
      const seen = single[courseId];
      if (!seen || seen.phase === "running") return;
      // After the turn: in development React leaves and comes back at once.
      setTimeout(() => {
        if (shown.current === courseId) return;
        setSingle(courseId, (s) => (s === seen ? { phase: "idle" } : s));
      });
    };
  }, [courseId, visible]);
}
