// Query hooks for the course lifecycle, removal and the dates form v2 (calendar design §8,
// §7.10; F2). Kept beside queries.ts so the course lane's additions stay in their own file;
// the keys live under `queryKeys.all`, so every sync and every mutation refreshes them.

import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "./context";
import { queryKeys, removingCourses } from "./queries";
import type { CourseDatesInput, RemoveOptions, RestoreOutcome, SnoozeKind } from "./types";

export const removalKeys = {
  lifecycleSummary: queryKeys.lifecycleSummary,
  removalPreview: (courseIds: string[]) =>
    [...queryKeys.all, "removal-preview", [...courseIds].sort()] as const,
  removedCourses: queryKeys.removedCourses,
};

export function useInvalidateAll() {
  const client = useQueryClient();
  return () => client.invalidateQueries({ queryKey: queryKeys.all });
}

// ----- reads ----------------------------------------------------------------------------------

export function useLifecycleSummary() {
  const api = useApi();
  return useQuery({
    queryKey: removalKeys.lifecycleSummary(),
    queryFn: () => api.lifecycleSummary(),
  });
}

/**
 * What removing `courseIds` would delete and keep. While ticking, the previous answer stays as
 * placeholder data (`isPlaceholderData`): it isn't about the current courses. Never fresh: files
 * can come into a course's folder without PageLamp, so each opening reads it again.
 */
export function useRemovalPreview(courseIds: string[], enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: removalKeys.removalPreview(courseIds),
    queryFn: () => api.removalPreview(courseIds),
    enabled: enabled && courseIds.length > 0,
    placeholderData: keepPreviousData,
    staleTime: 0,
  });
}

export function useRemovedCourses() {
  const api = useApi();
  return useQuery({
    queryKey: removalKeys.removedCourses(),
    queryFn: () => api.removedCourses(),
    // A restore changes this while it runs, and tells only the row that started it: whoever comes
    // back to the list reads it again.
    staleTime: 0,
  });
}

// ----- changes ----------------------------------------------------------------------------------

export function useSnoozeLifecycleBanner() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: () => api.snoozeLifecycleBanner(),
    onSuccess: invalidate,
  });
}

export function useSnoozeRemovalSuggestions() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseIds: string[]; kind: SnoozeKind }) =>
      api.snoozeRemovalSuggestions(v.courseIds, v.kind),
    onSuccess: invalidate,
  });
}

// These four refresh the lists after an error too: it may have come after a change, or because
// the list on screen was old.

/**
 * Ends with the answer, not with the lists being read again after it: until the caller has left
 * them, the dialog and the page of a removed course are about something that is gone.
 */
export function useRemoveCourses() {
  const api = useApi();
  const client = useQueryClient();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationKey: removingCourses,
    mutationFn: (v: { courseIds: string[]; options: RemoveOptions }) =>
      api.removeCourses(v.courseIds, v.options),
    onSettled: (report) => {
      const gone = new Set<unknown>(report?.removed.map((course) => course.course_id));
      // What was read about them would come back after an Undo as it is now: not found.
      client.removeQueries({ predicate: (query) => query.queryKey.some((part) => gone.has(part)) });
      void invalidate();
    },
  });
}

export function useRestoreCourse() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { removedId: string }) => api.restoreCourse(v.removedId),
    onSettled: invalidate,
  });
}

export function usePurgeRemovedCourses() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { removedIds: string[] | null; permanentIfNoTrash: boolean }) =>
      api.purgeRemovedCourses(v.removedIds, v.permanentIfNoTrash),
    onSettled: invalidate,
  });
}

export function useForgetRemovedCourse() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { removedId: string }) => api.forgetRemovedCourse(v.removedId),
    onSettled: invalidate,
  });
}

/** What undoing one removal came to: an answer (it can say "not restored") or an error. */
export type UndoResult = { removedId: string } & (
  | { outcome: RestoreOutcome; error?: undefined }
  | { outcome?: undefined; error: unknown }
);

/**
 * Undo for the "Removed" toast. The toast outlives the dialog (and, from a course page, the
 * page), so this calls the API directly rather than through a component's mutation. Each
 * course is undone on its own: one that can't be doesn't keep the others removed.
 */
export function useUndoRemoval() {
  const api = useApi();
  const client = useQueryClient();
  return async (removedIds: string[]): Promise<UndoResult[]> => {
    const results: UndoResult[] = [];
    for (const removedId of removedIds) {
      try {
        results.push({ removedId, outcome: await api.restoreCourse(removedId) });
      } catch (error) {
        results.push({ removedId, error });
      }
    }
    await client.invalidateQueries({ queryKey: queryKeys.all });
    return results;
  };
}

export function useSetCourseDates() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string; dates: CourseDatesInput | null }) =>
      api.setCourseDates(v.courseId, v.dates),
    onSuccess: invalidate,
  });
}
