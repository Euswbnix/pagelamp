import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { CalendarProposal, DateEvidence, NotShown } from "@/api/types";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { QuoteCard } from "./QuoteCard";

/** The text of a reason: some codes say more where they know a date or a week. */
function reasonKey(what: NotShown, parts: number) {
  switch (what.code) {
    case "last_class":
      if (what.date) return "last_class_date";
      if (parts < 2) return "last_class";
      return what.segment > 0 ? "last_class_second" : "last_class_first";
    case "week_after_break":
      return what.week == null ? "after_break" : "week_after_break";
    case "dates_dont_fit":
      return what.date ? "date_doesnt_fit" : "dates_dont_fit";
    default:
      return what.code;
  }
}

/**
 * What the materials don't show of a proposal, and that it is worth comparing with the outline.
 * Nothing to answer: it can be accepted as it is.
 */
export function NotShownList({
  proposal,
  when,
}: {
  proposal: CalendarProposal;
  when: (d: { date: string; end?: string | null }) => string;
}) {
  const { t } = useTranslation("proposals");
  // Places of one kind are one line with their quotes.
  const lines = new Map<string, DateEvidence[]>();
  for (const what of proposal.not_shown ?? []) {
    const text = t(`notShown.${reasonKey(what, proposal.calendar.segments.length)}`, {
      when: what.date ? when({ date: what.date, end: what.end }) : "",
      week: what.week ?? "",
    });
    lines.set(text, [...(lines.get(text) ?? []), ...what.evidence]);
  }
  if (lines.size === 0) return null;
  return (
    <Alert role="status">
      <TriangleAlert aria-hidden />
      <AlertDescription>
        <p>{t("card.compare")}</p>
        <ul className="list-disc space-y-1.5 pl-5">
          {[...lines].map(([text, evidence]) => (
            <li key={text} className="space-y-1.5">
              <p>{text}</p>
              {evidence.map((e) => (
                <QuoteCard key={`${e.material_id}-${e.quote}`} evidence={e} />
              ))}
            </li>
          ))}
        </ul>
        <p>{t("card.compareEstimate")}</p>
      </AlertDescription>
    </Alert>
  );
}
