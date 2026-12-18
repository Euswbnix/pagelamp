import { useTranslation } from "react-i18next";
import type { AiFeature } from "@/api/ai";
import { toApiError } from "@/api/errors";
import { useBlockText } from "@/features/course/proposals/blockText";

/**
 * The explanation of a failed AI call, chosen by code (never by the message): the block reason,
 * the model error (with the retry delay when the provider gave one), else the shared wording.
 * `feature`: what was run; a syllabus reading has its own wording of the block reasons.
 */
export function useAiErrorText(feature?: AiFeature) {
  const { t } = useTranslation("ai");
  const calendarBlockText = useBlockText();
  const { t: tc } = useTranslation();
  return (error: unknown): string => {
    const e = toApiError(error);
    const fallback = tc(`errors.${e.kind}`);
    if (e.kind === "blocked" && e.blocked) {
      if (feature === "course_calendar") return calendarBlockText(e.blocked);
      return t(`blocked.${e.blocked}`, { defaultValue: fallback });
    }
    if (e.kind === "model" && e.model_error) {
      if (e.model_error === "rate_limited" && e.retry_after_secs) {
        return t("modelError.rate_limited_after", { seconds: e.retry_after_secs });
      }
      return t(`modelError.${e.model_error}`, { defaultValue: fallback });
    }
    return fallback;
  };
}
