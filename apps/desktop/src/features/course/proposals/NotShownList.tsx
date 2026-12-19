import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { CalendarProposal, DateEvidence, NotShown } from "@/api/types";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { formatIsoDate } from "@/lib/format";
import { translateWithText } from "../timeline/evidence";
import { QuoteCard } from "./QuoteCard";
import { type Notice, noticesOf, questionsOf } from "./questions";

/** The text of a reason: some codes say more where they know a date or a week. */
function reasonKey(what: NotShown, parts: number) {
  switch (what.code) {
    case "last_class":
      if (what.date) return "last_class_date";
      if (parts < 2) return "last_class";
      return what.segment > 0 ? "last_class_second" : "last_class_first";
    case "week_after_break":
      return what.week == null ? "after_break" : "week_after_break";
    case "week_does_not_fit":
      return what.date ? "week_does_not_fit" : "week_after_the_end";
    case "dates_dont_fit":
      return what.date ? "date_doesnt_fit" : "dates_dont_fit";
    default:
      return what.code;
  }
}

/**
 * What the materials don't show, or no longer show, as text; places of one kind are one line with
 * their quotes.
 */
function useNotShown(proposal: CalendarProposal): Map<string, DateEvidence[]> {
  const { t, i18n } = useTranslation("proposals");
  const date = (iso: string) => formatIsoDate(iso, i18n.language);
  const when = ({ date: from, end }: NotShown) => {
    if (!from) return "";
    return end ? t("card.span", { start: date(from), end: date(end) }) : date(from);
  };
  const lines = new Map<string, DateEvidence[]>();
  const lost = proposal.lost_quotes_in ?? [];
  if (lost.length > 0) {
    const list = new Intl.ListFormat(i18n.language, { type: "conjunction" });
    // Material titles come from the source: plain text, never interpolated.
    lines.set(translateWithText(t, "stale.proposed", {}, { materials: list.format(lost) }), []);
  }
  for (const what of proposal.not_shown ?? []) {
    const text = t(`notShown.${reasonKey(what, proposal.calendar.segments.length)}`, {
      when: when(what),
      week: what.week ?? "",
    });
    lines.set(text, [...(lines.get(text) ?? []), ...what.evidence]);
  }
  return lines;
}

/** What becomes of a date that the materials differ about and that isn't asked about. */
export function useDatesDiffer() {
  const { t, i18n } = useTranslation("proposals");
  return ({ kind, options: [own] }: Notice) =>
    kind === "exam_period" && own
      ? t("card.examStartDiffers", { date: formatIsoDate(own.date, i18n.language) })
      : t("card.finalExamDiffers");
}

/** Only the texts, for a list of several courses, with whether there is a question to answer. */
export function NotShownTexts({ proposal }: { proposal: CalendarProposal }) {
  const { t } = useTranslation("proposals");
  const datesDiffer = useDatesDiffer();
  const lines = new Set(useNotShown(proposal).keys());
  if (questionsOf(proposal).length > 0) lines.add(t("batch.question"));
  for (const notice of noticesOf(proposal)) {
    const { code, kind } = notice;
    lines.add(code ? t(`conflict.${code}`) : `${t(`card.kind.${kind}`)}: ${datesDiffer(notice)}`);
  }
  return (
    <ul className="list-disc pl-5 text-muted-foreground">
      {[...lines].map((text) => (
        <li key={text}>{text}</li>
      ))}
    </ul>
  );
}

/**
 * What the materials don't show of a proposal, and that it is worth comparing with the outline.
 * Nothing to answer: it can be accepted as it is.
 */
export function NotShownList({ proposal }: { proposal: CalendarProposal }) {
  const { t } = useTranslation("proposals");
  const lines = useNotShown(proposal);
  if (lines.size === 0) return <p className="text-sm">{t("card.found")}</p>;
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
