import { matchQuery, type QueryKey, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { aiKeys } from "./ai-queries";
import { useApi } from "./context";
import { queryKeys } from "./queries";

/** Of the AI setup, what isn't asked again by itself: Codex, and the calls to the model servers. */
const ASKED_ON_PURPOSE: readonly QueryKey[] = [
  aiKeys.codex(),
  [...aiKeys.all, "models"],
  aiKeys.localServers(),
];

/**
 * The AI app saves study plans (and the CLI may sync, choose another model or answer for a
 * course, set its dates or decide about the dates proposed for it) while PageLamp's window is in
 * the background, so refresh what they change when the student comes back to the window. Queries
 * refetch only if something shows them. Mount once, in the app shell.
 */
export function useRefreshOnWindowFocus() {
  const api = useApi();
  const client = useQueryClient();
  useEffect(
    () =>
      api.onWindowFocus(() => {
        for (const queryKey of [
          queryKeys.studyPlan(),
          queryKeys.courses(),
          queryKeys.status(),
          // The open course itself, with the week its dates give and the materials of that week.
          [...queryKeys.all, "course"],
          // Every open course's calendar with its proposals, what accepting one with the answers
          // given would change, the courses to read syllabi for, and the courses a course's dates
          // also serve.
          [...queryKeys.all, "course-calendar"],
          [...queryKeys.all, "calendar-preview"],
          [...queryKeys.all, "syllabus-offers"],
          [...queryKeys.all, "session-courses"],
        ]) {
          void client.invalidateQueries({ queryKey });
        }
        void client.invalidateQueries({
          queryKey: aiKeys.all,
          predicate: (query) =>
            !ASKED_ON_PURPOSE.some((queryKey) => matchQuery({ queryKey }, query)),
        });
      }),
    [api, client],
  );
}
