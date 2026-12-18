import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";
import { type GenStage, type MaterialSharing, materialSharing } from "@/api/ai";
import { useApi } from "@/api/context";
import { toApiError } from "@/api/errors";
import { queryKeys } from "@/api/queries";
import type { CalendarProposal } from "@/api/types";
import { useSharingReminders } from "@/stores/sharingReminders";

export type ReadingState =
  | { phase: "idle" }
  | {
      phase: "running";
      backend: string | null;
      model: string | null;
      /** An on-device model: nothing leaves this computer. */
      onDevice: boolean;
      stage: GenStage | null;
      stopping: boolean;
    }
  | { phase: "done"; proposal: CalendarProposal }
  | { phase: "stopped" }
  | { phase: "failed"; error: unknown };

/**
 * Adds a course's question (b) reminder, as a reading says it, and notes the answer it was said
 * with: read now, whatever screen is open. What a screen read before may be out of date (an
 * answer given outside the app), and would then close the reminder as if answered since.
 */
export function useAddSharingReminder() {
  const api = useApi();
  const add = useSharingReminders((s) => s.add);
  const see = useSharingReminders((s) => s.see);
  return useCallback<typeof add>(
    (courseId, reminder) => {
      add(courseId, reminder);
      api.courseOverview(courseId).then(
        ({ course }) => see(courseId, materialSharing(course)),
        // Not read: the first screen that reads the course again notes it.
        () => {},
      );
    },
    [api, add, see],
  );
}

/**
 * Closes a pending question (b) reminder once its course has been answered outside the app
 * (the CLI): a decided answer, or one other than it was said with. (An answer in the app closes
 * it as it is saved.) `readAt`: when `answers` were read (ms); read before a reminder was said,
 * they say nothing of it. A course not read yet is left as it is.
 */
export function useCloseAnsweredReminders(answers: Map<string, MaterialSharing>, readAt: number) {
  const pending = useSharingReminders((s) => s.pending);
  const see = useSharingReminders((s) => s.see);
  const settle = useSharingReminders((s) => s.settle);
  useEffect(() => {
    for (const [courseId, reminder] of Object.entries(pending)) {
      const answer = answers.get(courseId);
      if (answer === undefined || readAt < reminder.at) continue;
      if (answer === "allowed" || answer === "not_allowed") settle(courseId);
      else if (reminder.seen === undefined) see(courseId, answer);
      else if (reminder.seen !== answer) settle(courseId);
    }
  });
}

/**
 * One "Read the syllabus with AI" run (calendar design §7.3): its GenEvents as state, Stop
 * (cancel_generation), and a refresh of everything afterwards (the proposal, usage, the cap).
 */
export function useCalendarReading(courseId: string) {
  const api = useApi();
  const client = useQueryClient();
  const [state, setState] = useState<ReadingState>({ phase: "idle" });
  // The one-time question (b) reminder (D37 option 2) a run said, however it ended: kept apart
  // from the run (a new run doesn't drop it) and from this screen (it is said only once).
  const reminder = useSharingReminders((s) => s.pending[courseId] ?? null);
  const addReminder = useAddSharingReminder();
  const settleReminder = useSharingReminders((s) => s.settle);
  const runId = useRef<string | null>(null);

  const start = useCallback(
    async (overrideBudget: boolean) => {
      if (runId.current) return;
      const id = crypto.randomUUID();
      runId.current = id;
      let backend: string | null = null;
      let reminded = false;
      setState({
        phase: "running",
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
              backend = event.backend_label;
              const { backend_label, model, on_device } = event;
              setState((s) =>
                s.phase === "running"
                  ? { ...s, backend: backend_label, model, onDevice: on_device }
                  : s,
              );
            } else if (event.type === "stage") {
              const { stage } = event;
              setState((s) => (s.phase === "running" ? { ...s, stage } : s));
            } else if (event.type === "notice" && event.code === "material_sharing_reminder") {
              reminded = true;
            }
          },
        );
        if (reminded || proposal.sharing_reminder) {
          const service = backend ?? proposal.ai_label?.backend_label ?? "";
          addReminder(courseId, { service, batch: false });
        }
        setState({ phase: "done", proposal });
      } catch (error) {
        // The facade claims the reminder once the text went out, also on a run that then fails
        // or is stopped (the notice comes before it ends): it is shown then too.
        if (reminded) addReminder(courseId, { service: backend ?? "", batch: false });
        setState(
          toApiError(error).kind === "cancelled"
            ? { phase: "stopped" }
            : { phase: "failed", error },
        );
      } finally {
        runId.current = null;
        await client.invalidateQueries({ queryKey: queryKeys.all });
      }
    },
    [api, client, courseId, addReminder],
  );

  const stop = useCallback(async () => {
    const id = runId.current;
    if (!id) return;
    setState((s) => (s.phase === "running" ? { ...s, stopping: true } : s));
    await api.cancelGeneration(id);
  }, [api]);

  /** Close the reminder (answered or dismissed). */
  const settle = useCallback(() => settleReminder(courseId), [settleReminder, courseId]);

  return { state, reminder, start, stop, settle };
}
