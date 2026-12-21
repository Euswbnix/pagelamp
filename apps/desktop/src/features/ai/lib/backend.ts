// What the screens say of a backend's status: the facade's facts, nothing decided here.

import type { TFunction } from "i18next";
import { type AiBackendStatus, cloudNoteRead, ownNoteRead } from "@/api/ai";

/**
 * A backend's state in words. A server here with one of its two notes accepted isn't off as a
 * whole: only what the other note is about.
 */
export function stateText(status: AiBackendStatus, t: TFunction<"ai">): string {
  if (status.state === "needs_disclosure" && status.cloud_disclosure) {
    if (ownNoteRead(status)) return t("backend.partlyOn.cloudOff");
    if (cloudNoteRead(status)) return t("backend.partlyOn.hereOff");
  }
  return t(`backend.state.${status.state}`);
}

/** A provider used with an API key is set up: what the monthly budget is for. */
export function hasApiKey(backends: readonly AiBackendStatus[]): boolean {
  return backends.some((b) => b.kind === "api_key");
}
