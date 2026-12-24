import { matchQuery, type QueryKey, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { aiKeys } from "./ai-queries";
import { useApi } from "./context";
import { queryKeys, removingCourses } from "./queries";

/**
 * Of the AI setup, what isn't asked again by itself: Codex, and the model servers on this
 * computer. (The providers' model lists aren't under `aiKeys.all` at all.)
 */
const ASKED_ON_PURPOSE: readonly QueryKey[] = [aiKeys.codex(), aiKeys.localServers()];

/**
 * The AI app saves study plans (and the CLI may sync, remove or restore courses, write or delete
 * weekly notes and explanations, choose another model or answer for a course, set its dates or
 * decide about the dates proposed for it) while PageLamp's window is in the background, and the
 * student may have looked into a download folder, so refresh what that changes when the student
 * comes back to the window. Queries refetch only if something shows them. Mount once, in the app
 * shell.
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
          // Every open course's calendar with its proposals, what accepting one with the answers
          // given would change, the courses to read syllabi for, and the courses a course's dates
          // also serve.
          [...queryKeys.all, "course-calendar"],
          [...queryKeys.all, "calendar-preview"],
          [...queryKeys.all, "syllabus-offers"],
          [...queryKeys.all, "session-courses"],
          // What was sent as a notification meanwhile.
          queryKeys.unseenReminders(),
        ]) {
          void client.invalidateQueries({ queryKey });
        }
        // A status that no screen shows now is dropped, not kept as an old one: Settings would
        // open with it and ask every provider ready in it for its models. One that was removed
        // and added again on the command line isn't ready any more.
        client.removeQueries({ queryKey: aiKeys.status(), type: "inactive" });
        void client.invalidateQueries({
          queryKey: aiKeys.all,
          predicate: (query) =>
            !ASKED_ON_PURPOSE.some((queryKey) => matchQuery({ queryKey }, query)),
        });
      }),
    [api, client],
  );
}
