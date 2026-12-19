import { type ReactNode, useId } from "react";
import { useTranslation } from "react-i18next";
import type { EvidenceCode, EvidenceItem, TermResolution } from "@/api/types";
import { formatIsoDate } from "@/lib/format";
import { translateWithText } from "./evidence";

/** A date as <time>, e.g. "Sep 8, 2026". */
export function DateText({ date }: { date: string }) {
  const { i18n } = useTranslation();
  return <time dateTime={date}>{formatIsoDate(date, i18n.language)}</time>;
}

/** "Sep 8, 2026 – Dec 8, 2026", or "From Sep 8, 2026" without an end. */
export function useSpanText() {
  const { t, i18n } = useTranslation("calendar");
  return (start: string, end: string | null | undefined) =>
    end
      ? t("where.span", {
          start: formatIsoDate(start, i18n.language),
          end: formatIsoDate(end, i18n.language),
        })
      : t("where.spanOpen", { start: formatIsoDate(start, i18n.language) });
}

/** Where confirmed dates came from: "Set by you", "Dates read from the syllabus by …". */
export function useProvenance(term: TermResolution): string | null {
  const { t, i18n } = useTranslation("calendar");
  if (term.anchor !== "student_confirmed" || !term.anchor_origin) return null;
  const label = term.ai_label;
  switch (term.anchor_origin) {
    case "ai":
    case "ai_app":
      if (!label)
        return t(term.anchor_origin === "ai" ? "origin.aiNoLabel" : "origin.ai_appNoLabel");
      // The backend label and model name come from outside the translations: plain text.
      return translateWithText(
        t,
        `origin.${term.anchor_origin}`,
        { date: formatIsoDate(label.created_at.slice(0, 10), i18n.language) },
        { backend: label.backend_label, model: label.model },
      );
    default:
      return t(`origin.${term.anchor_origin}`);
  }
}

/**
 * "Dates used": the dates the resolver counts weeks from, and where they came from. A source
 * that gives only some of them (Canvas rarely names a break) is completed from the university's
 * calendar, as the evidence says: those rows name it.
 */
export function DatesUsed({ term, evidence }: { term: TermResolution; evidence: EvidenceItem[] }) {
  const { t, i18n } = useTranslation("calendar");
  const headingId = useId();
  const span = useSpanText();
  const provenance = useProvenance(term);
  const [first, second] = term.teaching;
  const said = (code: EvidenceCode) => evidence.find((item) => item.code === code);
  const param = (code: EvidenceCode, key: string) =>
    said(code)?.params.find((param) => param.key === key)?.value;
  // Where the last day of classes comes from, when the source of the others names none.
  const endFrom =
    param("last_class_from", "source") ??
    (said("institution_calendar") && term.anchor !== "institution_calendar"
      ? "institution_calendar"
      : undefined);
  const schoolEnd = endFrom === "institution_calendar";
  const schoolBreaks = schoolEnd || !!said("institution_breaks");
  // The student's last day alone, next to another source's week 1: the course's, or only that
  // of the first half of a full-year course.
  const ownEnd = !!said("student_end_used");
  const halfEnd = param("first_half_end", "end");
  const fromCalendar = t("where.fromCalendar");
  const calendar = schoolBreaks ? fromCalendar : null;
  // No such source names an exam period: the course's is the university's, also where no break
  // lies in its dates.
  const schoolExams =
    schoolBreaks ||
    !!endFrom ||
    ["lms_course_dates", "lms_term", "folder_config"].includes(term.anchor);
  const endSource = endFrom && !schoolEnd ? t(`anchor.${endFrom}` as "anchor.none") : undefined;
  const otherEnd = endSource ? t("where.fromSource", { source: endSource }) : null;
  // An end far outside the session was replaced by the last day of the session's months: the line
  // of its source, the first one, then names no end.
  const sessionEnd =
    !evidence[0]?.params.some((param) => param.key === "end") &&
    param("end_not_used", "until") === first?.last_class;
  const otherNote = sessionEnd ? t("where.endOfSession") : otherEnd;
  const endNote = ownEnd ? t("where.setByYou") : schoolEnd ? calendar : otherNote;
  const withNotes = (value: ReactNode, ...notes: (string | null)[]) => (
    <>
      {value}
      {notes.map((note) =>
        note ? (
          <span key={note} className="block text-muted-foreground">
            {note}
          </span>
        ) : null,
      )}
    </>
  );
  const hasDates = term.anchor !== "none" || !!term.week_one_monday || term.teaching.length > 0;

  const rows: { label: string; value: ReactNode }[] = [];
  if (hasDates) {
    rows.push({
      label: t("where.source"),
      value: (
        <>
          {t(`anchorTitle.${term.anchor}`)}
          {provenance ? <span className="block text-muted-foreground">{provenance}</span> : null}
        </>
      ),
    });
  }
  if (term.week_one_monday) {
    rows.push({
      label: t("where.weekOne"),
      value: t("where.weekOf", { date: formatIsoDate(term.week_one_monday, i18n.language) }),
    });
  }
  if (first) {
    rows.push({
      label: t("where.firstClass"),
      // (The first class after the break that the given day falls in.)
      value: withNotes(
        <DateText date={first.first_class} />,
        said("start_in_break") ? fromCalendar : null,
      ),
    });
    if (first.last_class) {
      const half = halfEnd === first.last_class ? t("where.setByYou") : calendar;
      rows.push({
        label: t("where.lastClass"),
        value: withNotes(<DateText date={first.last_class} />, second ? half : endNote),
      });
    }
  }
  if (second) {
    const whole = schoolEnd || !!halfEnd;
    const start = whole || !schoolBreaks ? calendar : t("where.startFromCalendar");
    rows.push({
      label: t("where.secondPart"),
      value: withNotes(
        span(second.first_class, second.last_class),
        start,
        ownEnd ? t("where.endSetByYou") : null,
        !ownEnd && endSource ? t("where.endFromSource", { source: endSource }) : null,
      ),
    });
  }
  if (!first && term.student_end) {
    rows.push({
      label: t("where.lastClass"),
      value: withNotes(<DateText date={term.student_end} />, t("where.setByYou")),
    });
  }
  if (term.breaks.length > 0) {
    rows.push({
      label: t("where.breaks"),
      value: withNotes(
        <ul className="space-y-1">
          {term.breaks.map((b) => (
            <li key={`${b.span.start}-${b.kind}`}>
              {t("where.breakItem", {
                kind: t(`breakKind.${b.kind}`),
                span: span(b.span.start, b.span.end),
              })}
              {/* The label is the syllabus's own wording (material text), shown as is. */}
              {b.label ? <span className="block text-muted-foreground">{b.label}</span> : null}
            </li>
          ))}
        </ul>,
        calendar,
      ),
    });
  }
  if (term.exams_end) {
    rows.push({
      label: t("where.examsEnd"),
      value: withNotes(<DateText date={term.exams_end} />, schoolExams ? fromCalendar : null),
    });
  }

  return (
    <div className="space-y-2">
      <h3 id={headingId} className="text-sm font-medium">
        {t("where.datesUsed")}
      </h3>
      {rows.length > 0 ? (
        <dl
          aria-labelledby={headingId}
          className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1.5 text-sm"
        >
          {rows.map((row) => (
            <div key={row.label} className="contents">
              <dt className="text-muted-foreground">{row.label}</dt>
              <dd>{row.value}</dd>
            </div>
          ))}
        </dl>
      ) : (
        <p className="text-sm text-muted-foreground">{t("where.noDates")}</p>
      )}
    </div>
  );
}
