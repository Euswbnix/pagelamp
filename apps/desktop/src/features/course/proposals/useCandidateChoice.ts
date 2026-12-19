import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useSetCalendarSources } from "@/api/proposalQueries";
import type { CalendarCandidate } from "@/api/types";
import { useApiErrorText } from "@/lib/useApiErrorText";

/** Whether a candidate is read, and the student's tick or untick, saved at once (D46). */
export function useCandidateChoice(courseId: string, candidate: CalendarCandidate) {
  const { t } = useTranslation("proposals");
  const errorText = useApiErrorText();
  const setSources = useSetCalendarSources();
  const [pendingChoice, setPendingChoice] = useState<boolean | null>(null);

  async function toggle(include: boolean) {
    if (setSources.isPending) return;
    setPendingChoice(include);
    try {
      await setSources.mutateAsync({
        courseId,
        include: include ? [candidate.material_id] : [],
        exclude: include ? [] : [candidate.material_id],
      });
      toast.success(
        include
          ? t("sources.readded", { title: candidate.title })
          : t("sources.excluded", { title: candidate.title }),
      );
    } catch (error) {
      toast.error(errorText(error));
    } finally {
      setPendingChoice(null);
    }
  }

  return { checked: pendingChoice ?? candidate.included, toggle };
}
