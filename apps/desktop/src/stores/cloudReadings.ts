// The runs this window has going that send a course's materials to a model in the cloud (syllabus
// readings and explanations), by course, and the ones cut short. The sharing question on the AI
// policy tab says from it what another answer stops and that it did (D37), while the run itself is
// on the Timeline or the Explain tab, or the Courses page. The facade does the stopping; this only
// knows what to say.

import { create } from "zustand";

interface CloudReadings {
  /** Run id → course id. */
  running: Readonly<Record<string, string>>;
  /** Courses whose last such run was stopped before it was done. */
  cutShort: readonly string[];
  started: (runId: string, courseId: string) => void;
  /** `cutShort`: it was stopped, by a change to the course's settings or the student. */
  ended: (runId: string, cutShort?: boolean) => void;
  /** Said, or the answer is about to change: what is said next is about the next stop. */
  forget: (courseId: string) => void;
}

const without = (courses: readonly string[], courseId: string) =>
  courses.filter((id) => id !== courseId);

export const useCloudReadings = create<CloudReadings>()((set) => ({
  running: {},
  cutShort: [],
  started: (runId, courseId) => set((s) => ({ running: { ...s.running, [runId]: courseId } })),
  ended: (runId, cutShort = false) =>
    set((s) => {
      const { [runId]: courseId, ...running } = s.running;
      if (courseId === undefined) return s;
      const rest = without(s.cutShort, courseId);
      return { running, cutShort: cutShort ? [...rest, courseId] : rest };
    }),
  forget: (courseId) => set((s) => ({ cutShort: without(s.cutShort, courseId) })),
}));

/** Whether a model in the cloud is reading this course now, or the last such run was cut short. */
export function useCloudReading(courseId: string): "running" | "cut_short" | null {
  return useCloudReadings((s) =>
    Object.values(s.running).includes(courseId)
      ? "running"
      : s.cutShort.includes(courseId)
        ? "cut_short"
        : null,
  );
}
