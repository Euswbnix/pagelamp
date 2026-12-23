import { useState } from "react";
import { useSetDeadlineDone } from "@/api/queries";
import type { Deadline } from "@/api/types";
import { isDone } from "@/lib/deadlines";

/**
 * Ticking deadlines in one list. A row that was ticked here keeps its place until the list is opened
 * again: nothing jumps away under the pointer, and unticking it is the undo.
 */
export function useTick() {
  const save = useSetDeadlineDone();
  /** Done or not, as the row stood when it was first ticked here. */
  const [before, setBefore] = useState<ReadonlyMap<string, boolean>>(new Map());
  const [failed, setFailed] = useState<ReadonlySet<string>>(new Set());

  function toggle(row: Deadline, done: boolean) {
    setBefore((map) => (map.has(row.id) ? map : new Map(map).set(row.id, isDone(row))));
    setFailed((ids) => without(ids, row.id));
    save
      .mutateAsync({ eventId: row.id, done })
      .catch(() => setFailed((ids) => new Set(ids).add(row.id)));
  }

  return {
    toggle,
    /** Whether the row stands among the done ones in this list. */
    shownDone: (row: Deadline) => before.get(row.id) ?? isDone(row),
    /** Its last tick couldn't be saved. */
    failed: (row: Deadline) => failed.has(row.id),
  };
}

function without(ids: ReadonlySet<string>, id: string): ReadonlySet<string> {
  if (!ids.has(id)) return ids;
  const rest = new Set(ids);
  rest.delete(id);
  return rest;
}
