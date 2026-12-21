// The syllabus readings this window started: one course's, by course, and the batch of the Courses
// page. They are kept above the pages: a reading goes on, and is paid for, when the student opens
// another page, so its progress, its Stop and how it ended have to be there on the way back. The
// hooks beside the screens start and stop them (useCalendarReading, useCalendarBatch).

import { create } from "zustand";
import type { GenStage } from "@/api/ai";
import type { CalendarProposal, CalendarRunOutcome } from "@/api/types";

export type ReadingState =
  | { phase: "idle" }
  | {
      phase: "running";
      /** The generation, to stop it by. */
      id: string;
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

/** Course id → what the batch calls it: a course removed meanwhile is still in its list. */
export type CourseNames = Readonly<Record<string, string>>;

export type BatchState =
  | { phase: "idle" }
  | {
      phase: "running";
      id: string;
      /** The courses it was started for, in the order they are read. */
      courses: readonly string[];
      names: CourseNames;
      courseId: string | null;
      index: number;
      total: number;
      stage: GenStage | null;
      /** The student pressed Stop. */
      stopping: boolean;
      /** Of the courses done so far, each once its open page shows what was found. */
      outcomes: readonly CalendarRunOutcome[];
    }
  | {
      phase: "finished";
      outcomes: readonly CalendarRunOutcome[];
      names: CourseNames;
      stopped: boolean;
      /** The proposals ticked so far: comparing one with its outline leads to another page. */
      ticked: readonly number[];
    }
  | { phase: "failed"; error: unknown };

const IDLE = { phase: "idle" } as const;

interface CalendarReadings {
  /** Course id → its last reading; none = idle. */
  single: Readonly<Record<string, ReadingState>>;
  batch: BatchState;
  setSingle: (courseId: string, next: (state: ReadingState) => ReadingState) => void;
  setBatch: (next: (state: BatchState) => BatchState) => void;
  reset: () => void;
}

export const useCalendarReadings = create<CalendarReadings>()((set) => ({
  single: {},
  batch: IDLE,
  setSingle: (courseId, next) =>
    set((s) => {
      const { [courseId]: before = IDLE, ...others } = s.single;
      const after = next(before);
      if (after === before) return s;
      return { single: after.phase === "idle" ? others : { ...others, [courseId]: after } };
    }),
  setBatch: (next) => set((s) => ({ batch: next(s.batch) })),
  reset: () => set({ single: {}, batch: IDLE }),
}));

export function useReadingState(courseId: string): ReadingState {
  return useCalendarReadings((s) => s.single[courseId] ?? IDLE);
}

/** Whether the running batch reads this course now, or still will. */
export function useInRunningBatch(courseId: string): boolean {
  return useCalendarReadings(
    ({ batch }) =>
      batch.phase === "running" &&
      batch.courses.includes(courseId) &&
      !batch.outcomes.some((o) => o.course_id === courseId),
  );
}
