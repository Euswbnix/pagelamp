import { CalendarCheck, ChevronDown } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { useDeadlines, useStatus } from "@/api/queries";
import type { Deadline } from "@/api/types";
import { DeadlineRow, type Tick } from "@/components/common/DeadlineRow";
import { ErrorState } from "@/components/common/ErrorState";
import { PageHeader } from "@/components/common/PageHeader";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { groupByDay } from "@/features/courses/lib/thisWeek";
import { Section } from "@/features/courses/parts/Section";
import { ThisWeekSkeleton } from "@/features/courses/Skeletons";
import { countOpen, placeDeadlines } from "@/lib/deadlines";
import { paths } from "@/lib/routes";
import { useToday } from "@/lib/useToday";
import { CalendarFile } from "./CalendarFile";
import { DayRow } from "./DayRow";
import { ExamsAhead } from "./ExamsAhead";
import { useTick } from "./useTick";

/** Days ahead at first, and with the button. */
const DAYS = 30;
const MORE_DAYS = 120;
/** How far back done and missed ones are listed. */
const DAYS_BACK = 14;

/**
 * Every deadline across visible courses: what is open by day, then (folded) what is past and not
 * ticked, and what is done and who says so. Above them the exams ahead; in the header the calendar
 * file. This Week and a course's Deadlines tab show the same rows and ticks.
 */
export function DeadlinesPage() {
  const { t } = useTranslation("deadlines");
  const today = useToday();
  const [days, setDays] = useState(DAYS);
  const deadlines = useDeadlines(null, days, DAYS_BACK, today);
  const tick = useTick();
  const status = useStatus();
  // The days that the list has: while more are on their way, still the ones before.
  const [loadedDays, setLoadedDays] = useState(DAYS);
  if (deadlines.isSuccess && !deadlines.isPlaceholderData && loadedDays !== days) {
    setLoadedDays(days);
  }
  const openHeading = useId();
  const more = useRef(false);
  useEffect(() => {
    // The button is gone once they are in: the focus goes to what it opened.
    if (!more.current || loadedDays !== MORE_DAYS) return;
    more.current = false;
    document.getElementById(openHeading)?.focus();
  }, [loadedDays, openHeading]);

  let summary: string | undefined;
  let body: ReactNode;
  if (deadlines.isPending) {
    body = <ThisWeekSkeleton />;
  } else if (deadlines.isError) {
    body = (
      <ErrorState
        error={deadlines.error}
        title={t("errorTitle")}
        onRetry={() => void deadlines.refetch()}
      />
    );
  } else {
    const now = new Date();
    const { open, past, done } = placeDeadlines(deadlines.data, tick.shownDone, now);
    // Wherever a row stands: one opened again under Done counts at once.
    const count = countOpen(deadlines.data, now);
    if (count > 0) summary = t("summary", { count, days: loadedDays });
    const showMore =
      loadedDays < MORE_DAYS ? (
        <Button
          variant="outline"
          // Not `disabled`: it keeps the focus until the days are in.
          aria-disabled={days === MORE_DAYS}
          className="aria-disabled:opacity-50"
          onClick={() => {
            more.current = true;
            setDays(MORE_DAYS);
          }}
        >
          {t("open.more", { days: MORE_DAYS })}
        </Button>
      ) : null;
    const below = past.length + done.length > 0;
    let empty: ReactNode;
    if (below) {
      empty = (
        <Nothing
          title={t("open.nothing", { days: loadedDays })}
          hint={t("open.nothingHint")}
          action={showMore}
        />
      );
    } else if (status.isPending) {
      // Whether there is a source at all isn't known yet.
      empty = <ThisWeekSkeleton />;
    } else if (status.data?.sources.length === 0) {
      empty = (
        <Nothing
          title={t("empty.noSources")}
          hint={t("empty.noSourcesDescription")}
          action={<SourcesLink primary />}
        />
      );
    } else if (showMore) {
      // Between terms there can be nothing for a month: that isn't "no deadlines".
      empty = <Nothing title={t("open.nothing", { days: loadedDays })} action={showMore} />;
    } else {
      empty = (
        <Nothing title={t("empty.title")} hint={t("empty.description")} action={<SourcesLink />} />
      );
    }
    body = (
      <>
        <Section title={t("open.title")} headingId={openHeading}>
          {open.length === 0 ? (
            empty
          ) : (
            <>
              <ol className="divide-y">
                {groupByDay(open, now).map((group) => (
                  <DayRow key={group.dayDiff} group={group} tick={tick} />
                ))}
              </ol>
              {showMore ? <div className="pt-4">{showMore}</div> : null}
            </>
          )}
        </Section>
        <Folded
          title={t("past.title", { count: past.length })}
          hint={t("past.hint", { days: DAYS_BACK })}
          rows={past}
          tick={tick}
        />
        <Folded
          title={t("done.title", { count: done.length })}
          hint={t("done.hint")}
          rows={done}
          tick={tick}
          showWho
        />
      </>
    );
  }

  return (
    <div className="max-w-3xl">
      <CalendarFile>
        {({ button, result }) => (
          <>
            <PageHeader title={t("title")} description={summary} actions={button} />
            <div className="space-y-10">
              {result}
              <ExamsAhead today={today} />
              {body}
            </div>
          </>
        )}
      </CalendarFile>
    </div>
  );
}

/** Where the list would be: why it is empty, and what to do. */
function Nothing({ title, hint, action }: { title: string; hint?: string; action: ReactNode }) {
  return (
    <Empty className="border p-6">
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <CalendarCheck aria-hidden />
        </EmptyMedia>
        <EmptyTitle>{title}</EmptyTitle>
        {hint ? <EmptyDescription>{hint}</EmptyDescription> : null}
      </EmptyHeader>
      {action ? <EmptyContent>{action}</EmptyContent> : null}
    </Empty>
  );
}

function SourcesLink({ primary = false }: { primary?: boolean }) {
  const { t } = useTranslation("deadlines");
  return (
    <Button asChild variant={primary ? "default" : "outline"}>
      <Link to={paths.sources}>{t("empty.action")}</Link>
    </Button>
  );
}

/** A list that is closed at first; not there without rows. */
function Folded({
  title,
  hint,
  rows,
  tick,
  showWho,
}: {
  title: string;
  hint: string;
  rows: Deadline[];
  tick: Tick;
  showWho?: boolean;
}) {
  if (rows.length === 0) return null;
  return (
    <Collapsible className="space-y-2">
      <h2>
        <CollapsibleTrigger asChild>
          <Button type="button" variant="ghost" size="sm" className="group -ml-2">
            {title}
            <ChevronDown
              className="transition-transform group-aria-expanded:rotate-180 motion-reduce:transition-none"
              aria-hidden
            />
          </Button>
        </CollapsibleTrigger>
      </h2>
      <CollapsibleContent className="space-y-2">
        <p className="pl-prose text-sm text-muted-foreground">{hint}</p>
        <ul className="divide-y border-t">
          {rows.map((row) => (
            <DeadlineRow key={row.id} deadline={row} showCourse tick={tick} showWho={showWho} />
          ))}
        </ul>
      </CollapsibleContent>
    </Collapsible>
  );
}
