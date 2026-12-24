import type { AppStatus, SourceErrorKind } from "@/api/types";

/**
 * Source id → why its last sync failed; only sources that are failing now. One that waits for the
 * student's answer to the keychain isn't: an error it still carries is older than the question, and
 * its fix (a new token) isn't what it needs.
 */
export function sourceErrors(status: AppStatus | undefined): Map<string, SourceErrorKind> {
  const waiting = new Set(status?.waits_for_keychain ?? []);
  const errors = new Map<string, SourceErrorKind>();
  for (const source of status?.sources ?? []) {
    if (source.last_error_kind && !waiting.has(source.id)) {
      errors.set(source.id, source.last_error_kind);
    }
  }
  return errors;
}
