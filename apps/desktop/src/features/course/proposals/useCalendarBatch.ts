import { useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";
import { useApi } from "@/api/context";
import { toApiError } from "@/api/errors";
import { proposalKeys } from "@/api/proposalQueries";
import { queryKeys } from "@/api/queries";
import type { CalendarRunOutcome } from "@/api/types";
import { type BatchState, type CourseNames, useCalendarReadings } from "@/stores/calendarReadings";
import { useCloudReadings } from "@/stores/cloudReadings";

/**
 * "Read syllabi for N courses" (calendar design §7.3): one course after another, each gated on
 * its own; progress per course, Stop for the rest, and every course's outcome at the end. Its
 * state is above the pages: it goes on while the student is on another one, and its list, with
 * what is ticked in it, stays until "Done".
 */
export function useCalendarBatch() {
  const api = useApi();
  const client = useQueryClient();
  const state = useCalendarReadings((s) => s.batch);

  const start = useCallback(
    async (courseIds: string[], names: CourseNames, overrideBudget: boolean) => {
      const { batch, setBatch, setSingle } = useCalendarReadings.getState();
      if (batch.phase === "running" || courseIds.length === 0) return;
      const id = crypto.randomUUID();
      const outcomes: CalendarRunOutcome[] = [];
      const update = (patch: Partial<Extract<BatchState, { phase: "running" }>>) =>
        setBatch((s) => (s.phase === "running" ? { ...s, ...patch } : s));
      /** One course is done. It may come late: the batch can have ended, and another one begun. */
      const told = (outcome: CalendarRunOutcome) =>
        setBatch((s) =>
          s.phase === "running" && s.id === id ? { ...s, outcomes: [...s.outcomes, outcome] } : s,
        );
      const finish = async (all: readonly CalendarRunOutcome[], stopped: boolean) => {
        // The courses' dates as they were shown before the batch say nothing about its outcomes.
        // One whose page is open is asked for again; the others are, once the list shows them.
        await Promise.all(
          courseIds.map(async (courseId) => {
            const queryKey = proposalKeys.courseCalendar(courseId);
            client.removeQueries({ queryKey, type: "inactive" });
            await client.invalidateQueries({ queryKey });
          }),
        );
        setBatch(() => ({ phase: "finished", outcomes: all, names, stopped, ticked: [] }));
      };
      setBatch(() => ({
        phase: "running",
        id,
        courses: courseIds,
        names,
        courseId: null,
        index: 0,
        total: courseIds.length,
        stage: null,
        stopping: false,
        outcomes: [],
      }));
      // How an earlier reading of one of them alone ended is past: this batch reads it again.
      for (const courseId of courseIds) {
        setSingle(courseId, (s) => (s.phase === "running" ? s : { phase: "idle" }));
      }
      try {
        const all = await api.readCourseCalendars(
          courseIds,
          id,
          { override_budget: overrideBudget },
          (event) => {
            if (event.type === "course_started") {
              const { course_id, index, total } = event;
              update({ courseId: course_id, index, total, stage: null });
            } else if (event.type === "gen" && event.event.type === "started") {
              // One course at a time: the batch's run is the course being read now.
              if (!event.event.on_device) {
                useCloudReadings.getState().started(id, event.course_id);
              }
            } else if (event.type === "gen" && event.event.type === "stage") {
              update({ stage: event.event.stage });
            } else if (event.type === "course_finished") {
              useCloudReadings.getState().ended(id, event.outcome.error === "cancelled");
              const { outcome } = event;
              outcomes.push(outcome);
              // Where its page is open, the dates are there before the course leaves the batch:
              // until then the page would offer the same reading, and its cost, a second time.
              // If they can't be read, it leaves with the others, after another try at the end.
              const queryKey = proposalKeys.courseCalendar(outcome.course_id);
              client.invalidateQueries({ queryKey }, { throwOnError: true }).then(
                () => told(outcome),
                () => {},
              );
            }
          },
        );
        const now = useCalendarReadings.getState().batch;
        const stopAsked = now.phase === "running" && now.stopping;
        // A course alone can end as cancelled too (its settings changed while it was read): the
        // batch goes on to the next one, so that is no stop of the batch.
        await finish(
          all,
          all.length < courseIds.length || (stopAsked && all.some((o) => o.error === "cancelled")),
        );
      } catch (error) {
        if (toApiError(error).kind === "cancelled") await finish(outcomes, true);
        else setBatch(() => ({ phase: "failed", error }));
      } finally {
        useCloudReadings.getState().ended(id);
        await client.invalidateQueries({ queryKey: queryKeys.all });
      }
    },
    [api, client],
  );

  const stop = useCallback(async () => {
    const { batch, setBatch } = useCalendarReadings.getState();
    if (batch.phase !== "running") return;
    setBatch((s) => (s.phase === "running" ? { ...s, stopping: true } : s));
    await api.cancelGeneration(batch.id);
  }, [api]);

  const tick = useCallback((proposalId: number, on: boolean) => {
    useCalendarReadings.getState().setBatch((s) => {
      if (s.phase !== "finished") return s;
      const others = s.ticked.filter((id) => id !== proposalId);
      return { ...s, ticked: on ? [...others, proposalId] : others };
    });
  }, []);

  /** Back to the offer: the list, or the failure, was seen. */
  const reset = useCallback(
    () => useCalendarReadings.getState().setBatch(() => ({ phase: "idle" })),
    [],
  );

  return { state, start, stop, tick, reset };
}
