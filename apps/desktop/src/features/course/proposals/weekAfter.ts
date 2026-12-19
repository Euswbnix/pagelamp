import { useTranslation } from "react-i18next";
import type { CalendarProposal } from "@/api/types";

/** "Week 4", or where the course would be today, once the proposal is accepted. */
export function useWeekAfter(proposal: CalendarProposal): string {
  const { t } = useTranslation("proposals");
  const { t: tcal } = useTranslation("calendar");
  return proposal.resulting_phase === "teaching" && proposal.resulting_week_today
    ? tcal("phase.teaching", { week: proposal.resulting_week_today })
    : t(`card.phase.${proposal.resulting_phase}`);
}
