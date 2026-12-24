import { CalendarCheck } from "lucide-react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { useDeadlines } from "@/api/queries";
import { ErrorState } from "@/components/common/ErrorState";
import { Button } from "@/components/ui/button";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { DayRow } from "@/features/deadlines/DayRow";
import { useTick } from "@/features/deadlines/useTick";
import { paths } from "@/lib/routes";
import { useToday } from "@/lib/useToday";
import { countDue, forThisWeek, groupByDay } from "./lib/thisWeek";
import { Section } from "./parts/Section";
import { ThisWeekSkeleton } from "./Skeletons";

/** Today plus the next 6 calendar days. */
const DAYS = 7;

/**
 * "This week": every open deadline and class in the next 7 days across visible courses, grouped
 * by day. This is the in-app answer to "what do I have to do this week?". Deadlines can be ticked
 * off here; done ones are on the Deadlines page.
 */
export function ThisWeek() {
  const { t } = useTranslation("courses");
  const today = useToday();
  const tick = useTick();
  // An extra day from the backend at both ends (behind: for what was due earlier today), then
  // trimmed to whole calendar days by groupByDay.
  const deadlines = useDeadlines(null, DAYS + 1, 1, today);

  let summary: string | null = null;
  let body: ReactNode;
  if (deadlines.isPending) {
    body = <ThisWeekSkeleton />;
  } else if (deadlines.isError) {
    body = (
      <ErrorState
        error={deadlines.error}
        title={t("thisWeek.errorTitle")}
        onRetry={() => void deadlines.refetch()}
      />
    );
  } else {
    // Group first: events without a time can't be placed on a day, so they don't count.
    const now = new Date();
    const groups = groupByDay(forThisWeek(deadlines.data, tick.shownDone, now), now, DAYS);
    if (groups.length === 0) {
      body = <NothingDue />;
    } else {
      const due = countDue(groups, now);
      summary = due > 0 ? t("thisWeek.summary", { count: due }) : t("thisWeek.nothingDue");
      body = (
        <ol className="divide-y">
          {groups.map((group) => (
            <DayRow key={group.dayDiff} group={group} tick={tick} />
          ))}
        </ol>
      );
    }
  }

  return (
    // The one light: only once this week's deadlines are there (never on a skeleton or error).
    <Section
      title={t("thisWeek.title")}
      description={summary}
      lit={deadlines.isSuccess}
      actions={
        <Button asChild variant="ghost" size="sm">
          <Link to={paths.deadlines}>{t("thisWeek.all")}</Link>
        </Button>
      }
    >
      {body}
    </Section>
  );
}

function NothingDue() {
  const { t } = useTranslation("courses");
  return (
    <Empty className="border p-6">
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <CalendarCheck aria-hidden />
        </EmptyMedia>
        <EmptyTitle>{t("thisWeek.nothingDue")}</EmptyTitle>
        <EmptyDescription>{t("thisWeek.emptyHint")}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  );
}
