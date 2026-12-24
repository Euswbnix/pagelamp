// TanStack Query hooks — the way screens read and change data. Screens never call `useApi()`
// methods directly for reads; they use these hooks so caching and invalidation stay consistent.

import {
  focusManager,
  type QueryClient,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useApi } from "./context";
import type {
  AiPolicy,
  CalendarExportOptions,
  Deadline,
  DoneMark,
  IsoDate,
  StartupTasks,
  StoredStudyPlan,
  SyncPrefs,
  UpdatePrefs,
} from "./types";

export const queryKeys = {
  all: ["pagelamp"] as const,
  status: () => [...queryKeys.all, "status"] as const,
  activity: () => [...queryKeys.all, "activity"] as const,
  sources: () => [...queryKeys.all, "sources"] as const,
  courses: () => [...queryKeys.all, "courses"] as const,
  course: (courseId: string) => [...queryKeys.all, "course", courseId] as const,
  sessionCourses: (courseId: string) => [...queryKeys.all, "session-courses", courseId] as const,
  week: (courseId: string, week: number | null) =>
    [...queryKeys.all, "course", courseId, "week", week] as const,
  /** Every list of deadlines: This Week's, a course's, the Deadlines page's. */
  allDeadlines: () => [...queryKeys.all, "deadlines"] as const,
  deadlines: (courseId: string | null, daysAhead: number, daysBack: number) =>
    [...queryKeys.allDeadlines(), courseId, daysAhead, daysBack] as const,
  examsAhead: (withinDays: number) => [...queryKeys.all, "exams-ahead", withinDays] as const,
  studyPlan: () => [...queryKeys.all, "study-plan"] as const,
  planLimits: () => [...queryKeys.all, "plan-limits"] as const,
  lifecycleSummary: () => [...queryKeys.all, "lifecycle-summary"] as const,
  removedCourses: () => [...queryKeys.all, "removed-courses"] as const,
  // Outside `all`: the refresh after a removal would ask about a source that is gone.
  sourceRemovalPreview: (sourceId: string) => ["source-removal-preview", sourceId] as const,
  mcpConfigs: () => [...queryKeys.all, "mcp-configs"] as const,
  lastCrash: () => [...queryKeys.all, "last-crash"] as const,
  doctor: () => [...queryKeys.all, "doctor"] as const,
  // Deliberately outside `all`: a sync finishing (which invalidates `all`) must not swap the
  // text the student is reviewing before they copy it.
  diagnosticReport: () => ["diagnostic-report"] as const,
  updatePrefs: () => [...queryKeys.all, "update-prefs"] as const,
  syncPrefs: () => [...queryKeys.all, "sync-prefs"] as const,
  updateChannel: () => [...queryKeys.all, "update-channel"] as const,
  lastUpdateCheck: () => [...queryKeys.all, "last-update-check"] as const,
  // Once per launch, outside `all`: a sync finishing must not bring back "What's new" or start
  // another automatic check.
  startupTasks: () => ["startup-tasks"] as const,
  /** Reminders that were sent and may not have been seen. */
  unseenReminders: () => [...queryKeys.all, "reminders", "unseen"] as const,
  updaterStatus: () => ["updater-status"] as const,
};

/** `useRemoveCourses` while it runs. */
export const removingCourses = ["removing-courses"] as const;

// ----- reads ----------------------------------------------------------------------------------

/**
 * The client's own retry rule, except out of sight. There a retry waits until the window is
 * visible, and a poll's later ticks wait with it: so a read that fails there just fails, and
 * the next tick asks anew.
 */
function retryInSight(client: QueryClient) {
  const rule = client.getDefaultOptions().queries?.retry;
  return (failures: number, error: Error): boolean => {
    if (!focusManager.isFocused()) return false;
    if (typeof rule === "function") return rule(failures, error);
    if (typeof rule === "number") return failures < rule;
    // The library's own default: three retries.
    return rule ?? failures < 3;
  };
}

export function useStatus() {
  const api = useApi();
  const client = useQueryClient();
  return useQuery({
    queryKey: queryKeys.status(),
    queryFn: () => api.status(),
    // While another process (e.g. the CLI) is syncing, poll so "busy" clears by itself. Also
    // with the window out of sight (the tray): what waits for that sync to end waits here.
    refetchInterval: (query) => (query.state.data?.sync_in_progress ? 3000 : false),
    refetchIntervalInBackground: true,
    retry: retryInSight(client),
  });
}

/**
 * What the app is doing (App::activity), polled while `watching`: the install dialog, so
 * "Install and restart" comes back by itself when a reading or a Codex download ends.
 */
export function useActivity(watching: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.activity(),
    queryFn: () => api.activity(),
    enabled: watching,
    refetchInterval: watching ? 2000 : false,
  });
}

export function useSources() {
  const api = useApi();
  return useQuery({ queryKey: queryKeys.sources(), queryFn: () => api.listSources() });
}

/** All courses including hidden ones — filter on `course.hidden` in the UI. */
export function useCourses() {
  const api = useApi();
  return useQuery({ queryKey: queryKeys.courses(), queryFn: () => api.listCourses() });
}

export function useCourseOverview(courseId: string) {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.course(courseId),
    queryFn: () => api.courseOverview(courseId),
  });
}

/** `week` null = the course's current week. */
export function useWeekMaterials(courseId: string, week: number | null) {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.week(courseId, week),
    queryFn: () => api.weekMaterials(courseId, week),
    placeholderData: (previous) => previous,
  });
}

/**
 * `day` (e.g. from useToday) only keys the cache, so the window moves on at midnight. While another
 * window loads, a list keeps the rows it has (never another course's).
 */
export function useDeadlines(
  courseId: string | null,
  daysAhead: number,
  daysBack = 0,
  day?: string,
) {
  const api = useApi();
  return useQuery({
    queryKey: [...queryKeys.deadlines(courseId, daysAhead, daysBack), day ?? null],
    queryFn: () => api.listDeadlines(courseId, daysAhead, daysBack),
    placeholderData: (rows, query) => (query?.queryKey[2] === courseId ? rows : undefined),
  });
}

/**
 * Ticks a deadline done or open again. Every list shows it at once, whichever it was ticked in, and
 * all go back if saving fails. One at a time, in the order of the clicks (`scope`).
 */
export function useSetDeadlineDone() {
  const api = useApi();
  const client = useQueryClient();
  const lists = { queryKey: queryKeys.allDeadlines() };
  const mutationKey = ["set-deadline-done"] as const;
  const show = (eventId: string, done: DoneMark | null) =>
    client.setQueriesData<Deadline[]>(lists, (rows) =>
      rows?.map((row) => (row.id === eventId ? { ...row, done } : row)),
    );
  /** The row was clicked again since: then the lists show that click, not this one's answer. */
  const clickedAgain = (eventId: string) =>
    client.isMutating({
      mutationKey,
      predicate: ({ state }) => (state.variables as { eventId: string }).eventId === eventId,
    }) > 1;
  return useMutation({
    mutationKey,
    scope: { id: "set-deadline-done" },
    mutationFn: (v: { eventId: string; done: boolean }) => api.setDeadlineDone(v.eventId, v.done),
    onMutate: async ({ eventId, done }) => {
      // A list on its way would bring the old state back.
      await client.cancelQueries(lists);
      const rows = client.getQueriesData<Deadline[]>(lists).flatMap(([, list]) => list ?? []);
      const before = rows.find((row) => row.id === eventId)?.done ?? null;
      show(eventId, done ? { by: "student", at: new Date().toISOString() } : null);
      return { before };
    },
    // Unticking what Canvas says, and ticking it again, follows Canvas: the answer says who.
    onSuccess: (row) => {
      if (!clickedAgain(row.id)) show(row.id, row.done ?? null);
    },
    onError: (_error, { eventId }, context) => {
      if (!clickedAgain(eventId)) show(eventId, context?.before ?? null);
    },
    onSettled: () => {
      // The last of several clicks reads everything again: the counts and next deadlines too.
      if (client.isMutating({ mutationKey }) > 1) return;
      void client.invalidateQueries(lists);
      void client.invalidateQueries({ queryKey: queryKeys.courses() });
      void client.invalidateQueries({ queryKey: [...queryKeys.all, "course"] });
      void client.invalidateQueries({ queryKey: queryKeys.unseenReminders() });
      // A reminder that is waiting may be for this one.
      void client.invalidateQueries({ queryKey: queryKeys.startupTasks() });
    },
  });
}

/** `day` only keys the cache, as for `useDeadlines`. */
export function useExamsAhead(withinDays: number, day: string) {
  const api = useApi();
  return useQuery({
    queryKey: [...queryKeys.examsAhead(withinDays), day],
    queryFn: () => api.examsAhead(withinDays),
  });
}

/** Saves a calendar file; null when the student closes the save dialog. */
export function useExportCalendar() {
  const api = useApi();
  return useMutation({
    mutationFn: (options: CalendarExportOptions) => api.exportCalendarIcs(options),
  });
}

export function useStudyPlan() {
  const api = useApi();
  return useQuery({ queryKey: queryKeys.studyPlan(), queryFn: () => api.latestStudyPlan() });
}

/** The facade's limits on a study plan request (fixed for the app's life: asked once). */
export function usePlanLimits() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.planLimits(),
    queryFn: () => api.planLimits(),
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/** Ticks a plan item off or back on (M3), shown at once and put back if saving fails. */
export function useSetStudyPlanItemDone() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (v: { planId: number; itemIndex: number; done: boolean }) =>
      api.setStudyPlanItemDone(v.planId, v.itemIndex, v.done),
    onMutate: async ({ itemIndex, done }) => {
      await client.cancelQueries({ queryKey: queryKeys.studyPlan() });
      const previous = client.getQueryData<StoredStudyPlan | null>(queryKeys.studyPlan());
      if (previous) {
        const items = previous.plan.items.map((item, i) =>
          i === itemIndex ? { ...item, done } : item,
        );
        client.setQueryData(queryKeys.studyPlan(), {
          ...previous,
          plan: { ...previous.plan, items },
        });
      }
      return { previous };
    },
    onSuccess: (stored) => client.setQueryData(queryKeys.studyPlan(), stored),
    onError: (_error, _v, context) => client.setQueryData(queryKeys.studyPlan(), context?.previous),
  });
}

export function useMcpClientConfigs() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.mcpConfigs(),
    queryFn: () => api.mcpClientConfigs(),
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/** The setup check; refreshed after syncs (unreadable-file counts change). */
export function useDoctor() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.doctor(),
    queryFn: () => api.doctor(),
    staleTime: 60_000,
  });
}

/** What the panic hook recorded last time (null = nothing to report). */
export function useLastCrash() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.lastCrash(),
    queryFn: () => api.lastCrash(),
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/**
 * The diagnostic report, fetched while `enabled` (the preview is open). `gcTime: 0` drops it as
 * soon as the preview closes, so every preview shows a fresh report and none stays in memory.
 */
export function useDiagnosticReport(enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.diagnosticReport(),
    queryFn: () => api.diagnosticReport(),
    enabled,
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: 0,
  });
}

// ----- writes ---------------------------------------------------------------------------------
//
// Secrets (tokens, feed URLs) are passed straight through as mutation variables and are never
// put in a query key or cache. `gcTime: 0` drops the mutation (and its variables) from the
// mutation cache as soon as it settles.
//
// Every write invalidates all queries and awaits the refetch in onSuccess. If a component
// remounts on that refetch (e.g. a form keyed on saved values), per-call
// `mutate(vars, { onSuccess })` callbacks never fire — use `await mutateAsync(vars)` inside
// try/catch and show the toast afterwards.

function useInvalidateAll() {
  const client = useQueryClient();
  return () => client.invalidateQueries({ queryKey: queryKeys.all });
}

export function useAddCanvasSource() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { baseUrl: string; token: string }) => api.addCanvasSource(v.baseUrl, v.token),
    onSuccess: invalidate,
    gcTime: 0,
  });
}

export function useAddFolderSource() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { path: string; termStart: IsoDate | null; label: string | null }) =>
      api.addFolderSource(v.path, v.termStart, v.label),
    onSuccess: invalidate,
  });
}

export function useAddIcalSource() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { feedUrl: string; label: string | null }) =>
      api.addIcalSource(v.feedUrl, v.label),
    onSuccess: invalidate,
    gcTime: 0,
  });
}

export function useUpdateSourceSecret() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { sourceId: string; secret: string }) =>
      api.updateSourceSecret(v.sourceId, v.secret),
    onSuccess: invalidate,
    gcTime: 0,
  });
}

/** What removing a Canvas source does with its download folders, read again at each question. */
export function useSourceRemovalPreview(sourceId: string, enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.sourceRemovalPreview(sourceId),
    queryFn: () => api.sourceRemovalPreview(sourceId),
    enabled,
    staleTime: 0,
    gcTime: 0,
  });
}

/** Ends with the answer; the lists are read again after it, also after an error. */
export function useRemoveSource() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (sourceId: string) => api.removeSource(sourceId),
    onSettled: () => {
      void invalidate();
    },
  });
}

export function useSetCoursePolicy() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string; policy: AiPolicy; note: string | null }) =>
      api.setCoursePolicy(v.courseId, v.policy, v.note),
    onSuccess: invalidate,
  });
}

/** The other courses of this course's session, for "also use these dates in". */
export function useSessionCourses(courseId: string) {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.sessionCourses(courseId),
    queryFn: () => api.sessionCourses(courseId),
  });
}

/** "Also use these dates in": copies a course's own dates to the courses chosen. */
export function useApplyCourseDatesTo() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { from: string; to: string[] }) => api.applyCourseDatesTo(v.from, v.to),
    onSuccess: invalidate,
  });
}

export function useSetCourseAiAccess() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string; allowed: boolean }) =>
      api.setCourseAiAccess(v.courseId, v.allowed),
    onSuccess: invalidate,
  });
}

export function useSetCourseHidden() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string; hidden: boolean }) =>
      api.setCourseHidden(v.courseId, v.hidden),
    onSuccess: invalidate,
  });
}

/** "I'm still taking this" (`until` null = the facade's default date). */
export function useKeepCourseCurrent() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string; until: IsoDate | null }) =>
      api.keepCourseCurrent(v.courseId, v.until),
    onSuccess: invalidate,
  });
}

export function useClearKeepCourseCurrent() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string }) => api.clearKeepCourseCurrent(v.courseId),
    onSuccess: invalidate,
  });
}

/** "These dates are right" for dates kept from version 0.1. */
export function useConfirmCourseDates() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string }) => api.confirmCourseDates(v.courseId),
    onSuccess: invalidate,
  });
}

export function useClearLastCrash() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.clearLastCrash(),
    onSuccess: () => client.setQueryData(queryKeys.lastCrash(), null),
  });
}

// ----- updates (M0.4) ---------------------------------------------------------------------------

export function useUpdatePrefs() {
  const api = useApi();
  return useQuery({ queryKey: queryKeys.updatePrefs(), queryFn: () => api.updatePrefs() });
}

/** The channel actually used (the choice, else the default for this build). */
export function useEffectiveUpdateChannel() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.updateChannel(),
    queryFn: () => api.effectiveUpdateChannel(),
  });
}

export function useSetUpdatePrefs() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (prefs: UpdatePrefs) => api.setUpdatePrefs(prefs),
    onSuccess: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: queryKeys.updatePrefs() }),
        client.invalidateQueries({ queryKey: queryKeys.updateChannel() }),
      ]),
  });
}

/** How often PageLamp syncs by itself (Sources & sync, and the What's new row). */
export function useSyncPrefs() {
  const api = useApi();
  return useQuery({ queryKey: queryKeys.syncPrefs(), queryFn: () => api.syncPrefs() });
}

/**
 * Saves the choice and asks the facade again what is due, so turning automatic sync on can start
 * a due sync at once instead of up to an hour later. The status carries the setting too.
 */
export function useSetSyncPrefs() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (prefs: SyncPrefs) => api.setSyncPrefs(prefs),
    onSuccess: (_, prefs) => {
      client.setQueryData(queryKeys.syncPrefs(), prefs);
      return Promise.all([
        client.invalidateQueries({ queryKey: queryKeys.status() }),
        client.invalidateQueries({ queryKey: queryKeys.startupTasks() }),
      ]);
    },
  });
}

export function useLastUpdateCheck() {
  const api = useApi();
  return useQuery({ queryKey: queryKeys.lastUpdateCheck(), queryFn: () => api.lastUpdateCheck() });
}

/**
 * What to do now (the facade decides, the UI only renders): asked at launch, then hourly while
 * PageLamp runs, even with the window hidden (it may live in the tray for days), and again after
 * each acknowledgement.
 */
export function useStartupTasks() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.startupTasks(),
    queryFn: () => api.startupTasks(),
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: Number.POSITIVE_INFINITY,
    refetchInterval: 60 * 60 * 1000,
    refetchIntervalInBackground: true,
    retry: false,
  });
}

/**
 * The options of a text about a secret that the system asks about before PageLamp may read it. On
 * Linux that is a keyring that is locked, with words of its own (i18next's context: `…_linux`); on
 * a Mac, the question for the keychain's password.
 */
export function useKeychainWords(): { context?: "linux" } {
  return useUpdaterStatus().data?.platform === "linux" ? { context: "linux" } : {};
}

/** This build's version and how it updates; fixed for the whole launch. */
export function useUpdaterStatus() {
  const api = useApi();
  return useQuery({
    queryKey: queryKeys.updaterStatus(),
    queryFn: () => api.updaterStatus(),
    staleTime: Number.POSITIVE_INFINITY,
    retry: false,
  });
}

/**
 * The student has read "What's new": it's done for good (and so is the update disclosure). The
 * sheet closes at once; then the facade is asked again whether an update check is now due.
 */
export function useAcknowledgeWhatsNew() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.acknowledgeWhatsNew(),
    onSuccess: () => {
      client.setQueryData<StartupTasks>(queryKeys.startupTasks(), (tasks) =>
        tasks ? { ...tasks, whats_new: null } : tasks,
      );
      return client.invalidateQueries({ queryKey: queryKeys.startupTasks() });
    },
  });
}

export function useAcknowledgeUpdateDisclosure() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.acknowledgeUpdateDisclosure(),
    onSuccess: () => client.invalidateQueries({ queryKey: queryKeys.startupTasks() }),
  });
}
