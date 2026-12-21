// Query hooks for course calendar proposals, candidates and syllabus reading (calendar design
// §7; F3). Beside queries.ts so the course lane's additions stay in their own file; the keys
// live under `queryKeys.all`, so every sync and every mutation refreshes them.

import {
  keepPreviousData,
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useApi } from "./context";
import { toApiError } from "./errors";
import { queryKeys } from "./queries";
import type { CourseDatesInput, SyncEvent } from "./types";

export const proposalKeys = {
  courseCalendar: (courseId: string) => [...queryKeys.all, "course-calendar", courseId] as const,
  syllabusOffers: () => [...queryKeys.all, "syllabus-offers"] as const,
  preview: (proposalId: number, edits: CourseDatesInput | null) =>
    [...queryKeys.all, "calendar-preview", proposalId, edits] as const,
};

function useInvalidateAll() {
  const client = useQueryClient();
  return () => client.invalidateQueries({ queryKey: queryKeys.all });
}

/**
 * After a decision about a proposal. One that is no longer there was decided elsewhere (the
 * command line, a newer reading), so what the page shows is old: it is read again then too.
 */
function useDecided() {
  const invalidate = useInvalidateAll();
  return {
    onSuccess: invalidate,
    onError: async (error: unknown) => {
      if (toApiError(error).kind === "not_found") await invalidate();
    },
  };
}

export function useCourseCalendar(courseId: string) {
  const api = useApi();
  return useQuery({
    queryKey: proposalKeys.courseCalendar(courseId),
    queryFn: () => api.courseCalendar(courseId),
  });
}

/** The calendars of several courses at once (one query each, same cache as useCourseCalendar). */
export function useCourseCalendars(courseIds: string[]) {
  const api = useApi();
  return useQueries({
    queries: courseIds.map((courseId) => ({
      queryKey: proposalKeys.courseCalendar(courseId),
      queryFn: () => api.courseCalendar(courseId),
    })),
  });
}

/**
 * What accepting the proposal with the student's answers would put in force. `edits`: null while
 * nothing is chosen, which the proposal says itself.
 */
export function useProposalPreview(proposalId: number, edits: CourseDatesInput | null) {
  const api = useApi();
  return useQuery({
    queryKey: proposalKeys.preview(proposalId, edits),
    queryFn: () => api.previewCalendarProposal(proposalId, edits),
    enabled: edits !== null,
    // The last answer's until this one's is there, a moment later.
    placeholderData: keepPreviousData,
  });
}

export function useSyllabusReadingOffers(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: proposalKeys.syllabusOffers(),
    queryFn: () => api.syllabusReadingOffers(),
    enabled,
  });
}

/**
 * "Not now" on the syllabus reading offers: 14 days for the courses offered now, like the
 * lifecycle banner. The facade then offers none of them (the card and startup_tasks alike).
 */
export function useSnoozeCalendarOffers() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: () => api.snoozeCalendarOffers(),
    onSuccess: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: proposalKeys.syllabusOffers() }),
        client.invalidateQueries({ queryKey: queryKeys.startupTasks() }),
      ]),
  });
}

export function useSetCalendarSources() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string; include: string[]; exclude: string[] }) =>
      api.setCalendarSources(v.courseId, v.include, v.exclude),
    onSuccess: invalidate,
  });
}

export function useDownloadMaterialFiles() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: {
      courseId: string;
      materialIds: string[];
      onEvent?: (event: SyncEvent) => void;
    }) => api.downloadMaterialFiles(v.courseId, v.materialIds, v.onEvent ?? (() => {})),
    onSuccess: invalidate,
  });
}

export function useScanCourseCalendar() {
  const api = useApi();
  const invalidate = useInvalidateAll();
  return useMutation({
    mutationFn: (v: { courseId: string }) => api.scanCourseCalendar(v.courseId),
    onSuccess: invalidate,
  });
}

export function useAcceptCalendarProposal() {
  const api = useApi();
  const decided = useDecided();
  return useMutation({
    mutationFn: (v: { proposalId: number; edits: CourseDatesInput | null }) =>
      api.acceptCalendarProposal(v.proposalId, v.edits),
    ...decided,
  });
}

/** Accept a proposal with the dates saved in its form (the student's own). */
export function useSaveProposalDates() {
  const api = useApi();
  const decided = useDecided();
  return useMutation({
    mutationFn: (v: { proposalId: number; dates: CourseDatesInput }) =>
      api.saveProposalDates(v.proposalId, v.dates),
    ...decided,
  });
}

export function useAcceptPassingProposals() {
  const api = useApi();
  const decided = useDecided();
  return useMutation({
    mutationFn: (v: { proposalIds: number[] }) => api.acceptPassingProposals(v.proposalIds),
    ...decided,
  });
}

export function useDismissCalendarProposal() {
  const api = useApi();
  const decided = useDecided();
  return useMutation({
    mutationFn: (v: { proposalId: number }) => api.dismissCalendarProposal(v.proposalId),
    ...decided,
  });
}
