import { matchQuery, type QueryKey, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { aiKeys } from "./ai-queries";
import { useApi } from "./context";
import { queryKeys, removingCourses } from "./queries";

/** Of the AI setup, what isn't asked again by itself: Codex, and the calls to the model servers. */
const ASKED_ON_PURPOSE: readonly QueryKey[] = [
  aiKeys.codex(),
  [...aiKeys.all, "models"],
  aiKeys.localServers(),
];

/**
 * The AI app saves study plans (and the CLI may sync, remove or restore courses, write or delete
 * weekly notes and explanations, choose another model or answer for a course) while PageLamp's window is in the background, and the student may
 * have looked into a download folder, so refresh what that changes when the student comes back to
 * the window. Queries refetch only if something shows them. Mount once, in the app shell.
 */
export function useRefreshOnWindowFocus() {
  const api = useApi();
  const client = useQueryClient();
  useEffect(
    () =>
      api.onWindowFocus(() => {
        // A removal refreshes everything when it ends. Before that, the page that asked for it
        // would find its course gone, and take the dialog with it.
        if (client.isMutating({ mutationKey: removingCourses }) > 0) return;
        for (const queryKey of [
          queryKeys.studyPlan(),
          queryKeys.courses(),
          queryKeys.status(),
          queryKeys.lifecycleSummary(),
          queryKeys.removedCourses(),
          // Every window of deadlines, every open course with its weeks, and both questions
          // before a removal, which count the files on disk.
          [...queryKeys.all, "deadlines"],
          [...queryKeys.all, "course"],
          [...queryKeys.all, "removal-preview"],
          ["source-removal-preview"],
          [...queryKeys.all, "weekly-notes"],
          [...queryKeys.all, "explanations"],
          [...queryKeys.all, "explanation-materials"],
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
