import { create } from "zustand";
import type { GenStage } from "@/api/ai";
import type { WeeklyNote } from "@/api/weeklyNote";

// The weekly note's run, apart from its hooks: test/setup.ts resets it before each test without
// loading the switches in lib/features.ts (releaseScreens.test.tsx sets them for its own file).

export type NoteRunState =
  | { phase: "idle" }
  | {
      phase: "running";
      id: string;
      /** Monday's note, started by the app (no focus moves, no alert). */
      automatic: boolean;
      backend: string | null;
      model: string | null;
      stage: GenStage | null;
      stopping: boolean;
    }
  | { phase: "done"; note: WeeklyNote; automatic: boolean }
  | { phase: "stopped"; automatic: boolean }
  | ({ phase: "failed" } & NoteProblem);

/** Why a run failed or was blocked. */
export interface NoteProblem {
  error: unknown;
  /**
   * The model server on this computer the run went to (its name), when it didn't answer: not
   * reachable, or too slow to say where its model runs before the run started. Asked as the run
   * started, so a change of the note's model meanwhile or later doesn't change what is said.
   */
  server: string | null;
}

interface NoteRunStore {
  run: NoteRunState;
  /** Monday's note wasn't prepared (blocked or failed): the card says why, until the next run. */
  automaticProblem: NoteProblem | null;
  setRun: (run: NoteRunState | ((run: NoteRunState) => NoteRunState)) => void;
  setAutomaticProblem: (problem: NoteProblem | null) => void;
}

/**
 * The one weekly note run of the app, started by a click or by Monday's opt-in: the card shows
 * either, with its stages and Stop, wherever it's mounted. Leaving the page doesn't stop it (the
 * note is saved when it ends); only Stop does.
 */
export const useNoteRunStore = create<NoteRunStore>((set) => ({
  run: { phase: "idle" },
  automaticProblem: null,
  setRun: (run) => set((s) => ({ run: typeof run === "function" ? run(s.run) : run })),
  setAutomaticProblem: (automaticProblem) => set({ automaticProblem }),
}));

/** A note run is going (a click's or Monday's). */
export function noteRunInFlight(): boolean {
  return useNoteRunStore.getState().run.phase === "running";
}
