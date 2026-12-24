import { GraduationCap } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { useExamsAhead } from "@/api/queries";
import type { ExamAhead } from "@/api/types";
import { ErrorState } from "@/components/common/ErrorState";
import { Section } from "@/features/courses/parts/Section";
import { formatIsoDay } from "@/lib/format";
import { paths } from "@/lib/routes";

const DAYS = 30;

/**
 * Each course's final exam or exam period from its own dates, soonest first. There only if there is
 * one; an error says so here and leaves the deadlines alone.
 */
export function ExamsAhead({ today }: { today: string }) {
  const { t } = useTranslation("deadlines");
  const exams = useExamsAhead(DAYS, today);
  if (exams.isPending || (exams.isSuccess && exams.data.length === 0)) return null;
  return (
    <Section title={t("exams.title")}>
      {exams.isError ? (
        <ErrorState
          error={exams.error}
          title={t("exams.errorTitle")}
          onRetry={() => void exams.refetch()}
        />
      ) : (
        <ul className="divide-y">
          {exams.data.map((exam) => (
            <ExamRow key={exam.course_id} exam={exam} />
          ))}
        </ul>
      )}
    </Section>
  );
}

function ExamRow({ exam }: { exam: ExamAhead }) {
  const { t, i18n } = useTranslation("deadlines");
  const day = (date: string) => formatIsoDay(date, i18n.language);
  const course = exam.course_code || exam.course_name;
  const when =
    exam.kind === "exam_period"
      ? t("exams.range", { start: day(exam.starts_on), end: day(exam.ends_on) })
      : day(exam.starts_on);
  const left =
    exam.state === "running"
      ? t("exams.running")
      : new Intl.RelativeTimeFormat(i18n.language, { numeric: "auto" }).format(
          exam.days_left,
          "day",
        );
  return (
    <li className="flex items-start gap-3 py-2.5">
      <GraduationCap className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-x-2">
          <span className="text-xs font-medium text-muted-foreground">{course}</span>
          <span className="font-medium">{t(`exams.kind.${exam.kind}`)}</span>
        </div>
        <div className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
          <span>{when}</span>
          {exam.in_doubt ? (
            <Link
              to={paths.courseTimeline(exam.course_id)}
              aria-label={t("exams.checkFor", { course })}
              className="text-foreground underline underline-offset-4"
            >
              {t("exams.check")}
            </Link>
          ) : null}
        </div>
      </div>
      <span className="shrink-0 text-xs text-muted-foreground">{left}</span>
    </li>
  );
}
