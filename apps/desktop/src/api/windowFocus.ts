import { matchQuery, type QueryKey, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { aiKeys } from "./ai-queries";
import { useApi } from "./context";
import { queryKeys } from "./queries";

/**
 * Of the AI setup, what isn't asked again by itself: Codex, and the model servers on this
 * computer. (The providers' model lists aren't under `aiKeys.all` at all.)
 */
const ASKED_ON_PURPOSE: readonly QueryKey[] = [aiKeys.codex(), aiKeys.localServers()];

/**
 * The AI app saves study plans (and the CLI may sync, choose another model or answer for a
 * course) while PageLamp's window is in the background, so refresh what they change when the
 * student comes back to the window. Queries refetch only if something shows them. Mount once, in
 * the app shell.
 */
export function useRefreshOnWindowFocus() {
  const api = useApi();
  const client = useQueryClient();
  useEffect(
    () =>
      api.onWindowFocus(() => {
        for (const queryKey of [queryKeys.studyPlan(), queryKeys.courses(), queryKeys.status()]) {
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
