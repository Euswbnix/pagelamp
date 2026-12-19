import { useTranslation } from "react-i18next";
import type { ProposalPreview } from "@/api/types";

/** "Week 4", or where the course would be today, once the proposal is accepted. */
export function useWeekAfter(): (
  after: Pick<ProposalPreview, "resulting_phase" | "resulting_week_today">,
) => string {
  const { t } = useTranslation("proposals");
  const { t: tcal } = useTranslation("calendar");
  return ({ resulting_phase: phase, resulting_week_today: week }) =>
    phase === "teaching" && week != null
      ? tcal("phase.teaching", { week })
      : t(`card.phase.${phase}`);
}
