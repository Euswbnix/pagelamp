import { useTranslation } from "react-i18next";
import type { AiFeature } from "@/api/ai";
import { toApiError } from "@/api/errors";
import { useKeychainWords } from "@/api/queries";
import { useBlockText } from "@/features/course/proposals/blockText";

/**
 * The explanation of a failed AI call, chosen by code (never by the message): the block reason,
 * the model error (with the retry delay when the provider gave one), else the shared wording.
 * `feature`: what was run; a syllabus reading has its own wording of the block reasons, of an
 * answer without dates, and of a second reading beside the first.
 */
export function useAiErrorText(feature?: AiFeature) {
  const { t } = useTranslation("ai");
  const calendarBlockText = useBlockText();
  const { t: tp } = useTranslation("proposals");
  const { t: tc } = useTranslation();
  const keychainWords = useKeychainWords();
  const reading = feature === "course_calendar";
  return (error: unknown): string => {
    const e = toApiError(error);
    // Not the shared wording, which is about a sync.
    if (e.kind === "busy") return reading ? tp("reading.busy") : t("busy");
    const fallback = tc(`errors.${e.kind}`);
    if (e.kind === "blocked" && e.blocked) {
      if (reading) return calendarBlockText(e.blocked);
      return t(`blocked.${e.blocked}`, {
        defaultValue: fallback,
        ...(e.blocked === "keychain_asks" ? keychainWords : {}),
      });
    }
    if (e.kind === "model" && e.model_error) {
      // The facade's word for an answer without a first day of classes it could check, too.
      if (reading && e.model_error === "bad_output") return tp("reading.noDates");
      if (e.model_error === "rate_limited" && e.retry_after_secs) {
        return t("modelError.rate_limited_after", { seconds: e.retry_after_secs });
      }
      return t(`modelError.${e.model_error}`, { defaultValue: fallback });
    }
    return fallback;
  };
}
