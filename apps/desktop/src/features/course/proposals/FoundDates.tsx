import { useTranslation } from "react-i18next";
import type { CalendarProposal, DateSpan } from "@/api/types";
import { formatIsoDay } from "@/lib/format";
import { isExamQuestion } from "./questions";
import { useWeekAfter } from "./weekAfter";

/**
 * What to compare with the outline before a proposal is accepted: every date that accepting puts
 * in force (each part's first and last class with their weekdays, the breaks, the exams), and the
 * week today would be.
 */
export function FoundDates({ id, proposal }: { id: string; proposal: CalendarProposal }) {
  const { t, i18n } = useTranslation("proposals");
  const { t: tcal } = useTranslation("calendar");
  const week = useWeekAfter()(proposal);
  const day = (iso: string) => formatIsoDay(iso, i18n.language);
  const days = (span: { start: string; end: string }) =>
    span.start === span.end
      ? day(span.start)
      : t("card.span", { start: day(span.start), end: day(span.end) });
  const { segments, breaks, exam_period } = proposal.calendar;
  // (Not while it is asked which day that is.)
  const finalExam = proposal.dates.some(isExamQuestion) ? null : proposal.calendar.final_exam_on;
  const part = (kind: string, index: number) => (index > 0 ? t("card.secondPart", { kind }) : kind);
  const lines = segments.flatMap((segment, index) => [
    { name: part(t("batch.dates.first"), index), text: day(segment.first_class) },
    {
      name: part(t("batch.dates.last"), index),
      text: segment.last_class ? day(segment.last_class) : t("batch.dates.unknown"),
    },
  ]);
  const isSchools = (span: DateSpan) =>
    proposal.dates.some(
      (d) => d.from_institution && d.date === span.start && (d.end ?? d.date) === span.end,
    );
  const off = breaks.map(({ span, kind, numbered }) => {
    const text = t(numbered ? "batch.dates.breakNumbered" : "batch.dates.break", {
      kind: tcal(`breakKind.${kind}`),
      days: days(span),
    });
    return {
      key: `${span.start}-${span.end}`,
      text: isSchools(span) ? t("batch.dates.fromSchool", { text }) : text,
    };
  });
  return (
    <dl id={id} className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 pt-1">
      {lines.map(({ name, text }) => (
        <Line key={name} name={name}>
          {text}
        </Line>
      ))}
      <Line name={t("batch.dates.breaks")}>
        {off.length > 0 ? (
          <ul>
            {off.map(({ key, text }) => (
              <li key={key}>{text}</li>
            ))}
          </ul>
        ) : (
          t("batch.dates.noBreaks")
        )}
      </Line>
      <Line name={t("batch.dates.exams")}>
        {exam_period ? days(exam_period) : t("batch.dates.unknown")}
      </Line>
      {finalExam ? <Line name={t("batch.dates.finalExam")}>{day(finalExam)}</Line> : null}
      <Line name={t("batch.dates.today")}>{week}</Line>
    </dl>
  );
}

function Line({ name, children }: { name: string; children: React.ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{name}</dt>
      <dd>{children}</dd>
    </>
  );
}
