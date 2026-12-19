import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useRef, useState } from "react";
import type { GenStage } from "@/api/ai";
import { useApi } from "@/api/context";
import { toApiError } from "@/api/errors";
import { queryKeys } from "@/api/queries";
import type { CalendarRunOutcome } from "@/api/types";
import { useCloudReadings } from "@/stores/cloudReadings";

export type BatchState =
  | { phase: "idle" }
  | {
      phase: "running";
      courseId: string | null;
      index: number;
      total: number;
      stage: GenStage | null;
      stopping: boolean;
      outcomes: CalendarRunOutcome[];
    }
  | { phase: "finished"; outcomes: CalendarRunOutcome[]; stopped: boolean }
  | { phase: "failed"; error: unknown };

/**
 * "Read syllabi for N courses" (calendar design §7.3): one course after another, each gated on
 * its own; progress per course, Stop for the rest, and every course's outcome at the end.
 */
export function useCalendarBatch() {
  const api = useApi();
  const client = useQueryClient();
  const [state, setState] = useState<BatchState>({ phase: "idle" });
  const batchId = useRef<string | null>(null);
  /** The student pressed Stop in the running batch. */
  const stopAsked = useRef(false);

  const start = useCallback(
    async (courseIds: string[], overrideBudget: boolean) => {
      if (batchId.current || courseIds.length === 0) return;
      const id = crypto.randomUUID();
      batchId.current = id;
      stopAsked.current = false;
      const outcomes: CalendarRunOutcome[] = [];
      setState({
        phase: "running",
        courseId: null,
        index: 0,
        total: courseIds.length,
        stage: null,
        stopping: false,
        outcomes,
      });
      try {
        const all = await api.readCourseCalendars(
          courseIds,
          id,
          { override_budget: overrideBudget },
          (event) => {
            if (event.type === "course_started") {
              const { course_id, index, total } = event;
              setState((s) =>
                s.phase === "running"
                  ? { ...s, courseId: course_id, index, total, stage: null }
                  : s,
              );
            } else if (event.type === "gen" && event.event.type === "started") {
              // One course at a time: the batch's run is the course being read now.
              if (!event.event.on_device) {
                useCloudReadings.getState().started(id, event.course_id);
              }
            } else if (event.type === "gen" && event.event.type === "stage") {
              const { stage } = event.event;
              setState((s) => (s.phase === "running" ? { ...s, stage } : s));
            } else if (event.type === "course_finished") {
              useCloudReadings.getState().ended(id, event.outcome.error === "cancelled");
              outcomes.push(event.outcome);
              setState((s) => (s.phase === "running" ? { ...s, outcomes: [...outcomes] } : s));
            }
          },
        );
        // A course alone can end as cancelled too (its settings changed while it was read): the
        // batch goes on to the next one, so that is no stop of the batch.
        const stopped =
          all.length < courseIds.length ||
          (stopAsked.current && all.some((o) => o.error === "cancelled"));
        setState({ phase: "finished", outcomes: all, stopped });
      } catch (error) {
        setState(
          toApiError(error).kind === "cancelled"
            ? { phase: "finished", outcomes, stopped: true }
            : { phase: "failed", error },
        );
      } finally {
        batchId.current = null;
        useCloudReadings.getState().ended(id);
        await client.invalidateQueries({ queryKey: queryKeys.all });
      }
    },
    [api, client],
  );

  const stop = useCallback(async () => {
    const id = batchId.current;
    if (!id) return;
    stopAsked.current = true;
    setState((s) => (s.phase === "running" ? { ...s, stopping: true } : s));
    await api.cancelGeneration(id);
  }, [api]);

  const reset = useCallback(() => setState({ phase: "idle" }), []);

  return { state, start, stop, reset };
}
