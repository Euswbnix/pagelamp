import { useSyncExternalStore } from "react";
import { todayIso } from "./format";
import { subscribeToMinutes } from "./useMinute";

/**
 * Today's local date ("YYYY-MM-DD"), so "Today"/"Tomorrow" labels and day windows stay right when
 * the app is left open overnight or waits in the tray for days. The date is read once a minute and
 * as the window comes back, never awaited with a timer to midnight: such a timer stands still while
 * the computer sleeps, and knows nothing of a clock that was set. Draws again only on a new date.
 */
export function useToday(): string {
  return useSyncExternalStore(subscribeToMinutes, todayIso);
}
