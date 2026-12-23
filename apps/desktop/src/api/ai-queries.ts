// TanStack Query hooks for the AI setup (M1), kept apart from queries.ts so that file stays
// readable. Same rules: screens read through these hooks, keys never hold a secret, and API keys
// travel only as mutation variables with `gcTime: 0` (dropped as soon as the call settles).

import {
  hashKey,
  matchQuery,
  type QueryClient,
  type QueryKey,
  useIsMutating,
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useSharingAnswer } from "@/stores/sharingAnswer";
import type { CodexSource } from "./ai";
import {
  type AiFeature,
  type AiStatus,
  type BackendRef,
  backendKey,
  type EstimateRequest,
  type MaterialSharing,
  type ModelChoice,
  mayListModels,
} from "./ai";
import { useApi } from "./context";
import { queryKeys } from "./queries";
import type { IsoDate } from "./types";

export const aiKeys = {
  all: [...queryKeys.all, "ai"] as const,
  status: () => [...aiKeys.all, "status"] as const,
  presets: () => [...aiKeys.all, "presets"] as const,
  localServers: () => [...aiKeys.all, "local-servers"] as const,
  // Deliberately outside `all`: asking for a list contacts the provider, with its key. A setting
  // saved, a sync or any other refresh of what is stored here mustn't do that.
  modelLists: ["model-lists"] as const,
  models: (backend: BackendRef) => [...aiKeys.modelLists, backendKey(backend)] as const,
  estimate: (req: EstimateRequest) => [...aiKeys.all, "estimate", req] as const,
  usage: (month: IsoDate | null) => [...aiKeys.all, "usage", month] as const,
  codex: () => [...aiKeys.all, "codex"] as const,
};

function useInvalidateAi() {
  const client = useQueryClient();
  return () => client.invalidateQueries({ queryKey: aiKeys.all });
}

/**
 * After a provider was added or removed: `queryKey` is asked again, and the model lists of what is
 * gone, or may no longer be asked, are dropped.
 *
 * The status also when no screen shows it now. Settings opens with the status it finds and asks
 * every provider ready in it, so the one from before would ask a provider whose note isn't
 * accepted any more. The lists only after that, by what it says: one dropped while its provider
 * still shows would be asked for anew. (A status that can't be read is still the one before, so
 * all of its lists stay.)
 */
async function refreshProviders(client: QueryClient, queryKey: QueryKey) {
  const status = { queryKey: aiKeys.status() };
  const others = client.invalidateQueries({
    queryKey,
    predicate: (query) => !matchQuery(status, query),
  });
  await client.invalidateQueries({ ...status, refetchType: "all" });
  const known = client.getQueryData<AiStatus>(status.queryKey);
  if (known) {
    const kept = known.backends.filter(mayListModels).map((b) => hashKey(aiKeys.models(b.backend)));
    client.removeQueries({
      queryKey: aiKeys.modelLists,
      predicate: (query) => !kept.includes(query.queryHash),
    });
  }
  await others;
}

// ----- reads ----------------------------------------------------------------------------------

export function useAiStatus() {
  const api = useApi();
  return useQuery({ queryKey: aiKeys.status(), queryFn: () => api.aiStatus() });
}

export function useModelProviderPresets() {
  const api = useApi();
  return useQuery({
    queryKey: aiKeys.presets(),
    queryFn: () => api.modelProviderPresets(),
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/** Ollama / LM Studio on this computer; asked again whenever a screen that shows them mounts. */
export function useLocalServers() {
  const api = useApi();
  return useQuery({
    queryKey: aiKeys.localServers(),
    queryFn: () => api.detectLocalServers(),
    refetchOnMount: "always",
  });
}

/**
 * The live model list of a backend (a network call, with the provider's key): no automatic
 * retries, show the error. Only for a backend that may be asked (`mayListModels`). Asked again
 * after 5 minutes when a screen that shows it opens, and once the provider's key was replaced.
 */
export function useModels(backend: BackendRef | null) {
  const api = useApi();
  return useQuery({
    // Nothing to ask: not under the lists, which "Remove all AI data" and a removed provider
    // clear (a screen still waiting for a choice, like the weekly note's settings, keeps it).
    queryKey: backend ? aiKeys.models(backend) : [...aiKeys.all, "no-model-list"],
    queryFn: () => api.listModels(backend as BackendRef),
    enabled: backend !== null,
    retry: false,
    staleTime: 5 * 60 * 1000,
  });
}

/** The model lists of several backends at once (one query each, same cache as useModels). */
export function useBackendModels(backends: BackendRef[]) {
  const api = useApi();
  return useQueries({
    queries: backends.map((backend) => ({
      queryKey: aiKeys.models(backend),
      queryFn: () => api.listModels(backend),
      retry: false,
      staleTime: 5 * 60 * 1000,
    })),
  });
}

/** `value`, once it stopped changing for `ms`. */
export function useDebouncedValue<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}

/**
 * "≈ $x" before Generate. Debounced (the request changes as the student edits the form), but for
 * the first request: nothing is on screen before it. The previous estimate stays on screen
 * meanwhile, and `settling` says it is still the previous request's: the request changed and its
 * own estimate hasn't arrived (a run must not start from it). A refetch of the same request keeps
 * its estimate and isn't settling. `req` null = nothing to estimate yet.
 */
export function useCostEstimate(req: EstimateRequest | null) {
  const api = useApi();
  // Keyed by content, so a new object with the same fields doesn't restart the debounce.
  const current = req ? JSON.stringify(req) : null;
  const settled = useDebouncedValue(current, 300) ?? current;
  const request = settled ? (JSON.parse(settled) as EstimateRequest) : null;
  const query = useQuery({
    queryKey: request ? aiKeys.estimate(request) : [...aiKeys.all, "estimate", null],
    queryFn: () => api.estimateGeneration(request as EstimateRequest),
    enabled: request !== null,
    placeholderData: (previous) => previous,
  });
  return { ...query, settling: current !== settled || query.isPlaceholderData };
}

/** `month` = the first day of a month; null = this month. */
export function useUsageSummary(month: IsoDate | null) {
  const api = useApi();
  return useQuery({
    queryKey: aiKeys.usage(month),
    queryFn: () => api.usageSummary(month),
    placeholderData: (previous) => previous,
  });
}

// ----- writes ---------------------------------------------------------------------------------

export function useAddModelProvider() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (v: { preset: string; baseUrl: string | null; apiKey: string | null }) =>
      api.addModelProvider(v.preset, v.baseUrl, v.apiKey),
    // Its note isn't accepted yet, so the list of an earlier provider with the same id goes too
    // (one removed from the command line, say).
    onSuccess: () => refreshProviders(client, aiKeys.all),
    gcTime: 0,
  });
}

export function useUpdateModelProviderKey() {
  const api = useApi();
  const client = useQueryClient();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (v: { providerId: string; apiKey: string }) =>
      api.updateModelProviderKey(v.providerId, v.apiKey),
    onSuccess: (_record, { providerId }) => {
      // Another key may offer other models. Cancelled first: a first list still on its way was
      // asked for with the key before, and would be taken for the answer to this one. Not waited
      // for: the key is stored, and the provider may take its time.
      const list = { queryKey: aiKeys.models({ kind: "provider", provider_id: providerId }) };
      void client.cancelQueries(list).then(() => client.invalidateQueries(list));
      return invalidate();
    },
    gcTime: 0,
  });
}

export function useRemoveModelProvider() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (providerId: string) => api.removeModelProvider(providerId),
    onSuccess: () => refreshProviders(client, aiKeys.all),
  });
}

/** "Test": a tiny real call to the model. Not cached; the result shows next to the button. */
export function useTestModel() {
  const api = useApi();
  return useMutation({
    mutationFn: (v: { backend: BackendRef; model: string }) => api.testModel(v.backend, v.model),
  });
}

export function useSetFeatureModel() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (v: { feature: AiFeature; choice: ModelChoice | null }) =>
      api.setFeatureModel(v.feature, v.choice),
    onSuccess: invalidate,
  });
}

export function useAcknowledgeAiDisclosure() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (v: { backend: BackendRef; version: number }) =>
      api.acknowledgeAiDisclosure(v.backend, v.version),
    onSuccess: invalidate,
  });
}

export function useAcknowledgeModelDisclosure() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (v: { backend: BackendRef; runsHere: boolean; version: number }) =>
      api.acknowledgeModelDisclosure(v.backend, v.runsHere, v.version),
    onSuccess: invalidate,
  });
}

export function useAcknowledgeUnpricedModel() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (v: { backend: BackendRef; model: string }) =>
      api.acknowledgeUnpricedModel(v.backend, v.model),
    onSuccess: invalidate,
  });
}

export function useSetMonthlyBudget() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (microUsd: number | null) => api.setMonthlyBudget(microUsd),
    onSuccess: invalidate,
  });
}

/**
 * Question (b). Changes the course views too, so it refreshes everything, and is done once that
 * is. Answers are saved one after the other, so the student's last one is the one that stays.
 * Codex's status is left out: no answer changes it, and it waits for a reading through the plan
 * to finish, so a "no" given next, which stops that reading, would wait for it too.
 */
export function useSetCourseMaterialSharing() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    scope: { id: "material-sharing" },
    mutationFn: (v: { courseId: string; answer: MaterialSharing }) =>
      api.setCourseMaterialSharing(v.courseId, v.answer),
    onSuccess: () =>
      client.invalidateQueries({
        queryKey: queryKeys.all,
        predicate: (query) => !matchQuery({ queryKey: aiKeys.codex() }, query),
      }),
  });
}

/**
 * Whether an answer to question (b) is still being saved, or chosen and about to be, here or on
 * another screen: until it is stored, a run would go by the answer before it.
 */
export function useSavingMaterialSharing(): boolean {
  const chosen = useSharingAnswer((s) => s.chosen);
  const saving = useIsMutating({ predicate: (m) => m.options.scope?.id === "material-sharing" });
  return chosen || saving > 0;
}

export function useRemoveAllAiData() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.removeAllAiData(),
    // Also when it fails: a key the keychain kept leaves its provider, the rest is gone. Not
    // waited for, so its end is said at once: `codex_status` waits for a Codex reading to finish,
    // and that reading is just why it can end as busy.
    onSettled: () => void refreshProviders(client, queryKeys.all),
  });
}

// ----- mode A: the ChatGPT plan through Codex (M2) --------------------------------------------
// Installing (progress that outlives the screen) lives in stores/codex.ts; signing in lives in
// its dialog, whose closing cancels it.

export function useCodexStatus() {
  const api = useApi();
  return useQuery({ queryKey: aiKeys.codex(), queryFn: () => api.codexStatus() });
}

export function useCodexLogout() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({ mutationFn: () => api.codexLogout(), onSuccess: invalidate });
}

export function useRemoveCodex() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({ mutationFn: () => api.removeCodex(), onSuccess: invalidate });
}

export function useSetCodexSource() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (source: CodexSource) => api.setCodexSource(source),
    onSuccess: invalidate,
  });
}

export function useSetModeAWeeklyCap() {
  const api = useApi();
  const invalidate = useInvalidateAi();
  return useMutation({
    mutationFn: (runs: number | null) => api.setModeAWeeklyCap(runs),
    onSuccess: invalidate,
  });
}
