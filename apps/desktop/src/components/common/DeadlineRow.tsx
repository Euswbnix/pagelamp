import {
  CalendarClock,
  ClipboardList,
  Clock,
  GraduationCap,
  NotebookPen,
  Presentation,
} from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import type { Deadline, EventKind } from "@/api/types";
import { Checkbox } from "@/components/ui/checkbox";
import { canBeDone, deadlineTime, isDone, isOver } from "@/lib/deadlines";
import { calendarDayDiff, formatDateTime } from "@/lib/format";
import { cn } from "@/lib/utils";
import { ExternalLink } from "./ExternalLink";
import { RelativeTime } from "./RelativeTime";

const ICON: Record<EventKind, typeof CalendarClock> = {
  assignment_due: NotebookPen,
  quiz_due: ClipboardList,
  exam: GraduationCap,
  class_event: Presentation,
  planner_item: ClipboardList,
  other: CalendarClock,
};

/** Ticking rows off (`useTick`). */
export interface Tick {
  toggle: (deadline: Deadline, done: boolean) => void;
  /** Its last tick couldn't be saved. */
  failed: (deadline: Deadline) => boolean;
}

interface DeadlineRowProps {
  deadline: Deadline;
  /** Prefix the course: its code, else its name (for cross-course lists). */
  showCourse?: boolean;
  /** With it, what can be done has a tick box. */
  tick?: Tick;
  /** Say who says it is done: the student, or Canvas and what. */
  showWho?: boolean;
  now?: Date;
}

/**
 * One deadline/event: a tick box where it can be done, icon, kind, title (links to the LMS when
 * known), due time.
 */
export function DeadlineRow({
  deadline,
  showCourse = false,
  tick,
  showWho = false,
  now,
}: DeadlineRowProps) {
  const { t, i18n } = useTranslation();
  const failedId = useId();
  const whenId = useId();
  const when = deadlineTime(deadline);
  const Icon = ICON[deadline.kind];
  const done = isDone(deadline);
  const failed = tick?.failed(deadline) ?? false;
  const course = showCourse ? deadline.course_code || deadline.course_name : null;
  const soon =
    !done &&
    when !== null &&
    calendarDayDiff(when, now) <= 1 &&
    Date.parse(when) >= (now ?? new Date()).getTime();
  const title = cn(
    "min-w-0 font-medium [overflow-wrap:anywhere]",
    done && "line-through decoration-1",
  );
  return (
    <li
      className={cn(
        "flex items-start gap-3 py-2.5",
        // Quieter, but still easy to read: both can be ticked.
        (done || isOver(deadline, now)) && "text-muted-foreground",
      )}
    >
      {tick && canBeDone(deadline) ? (
        <Checkbox
          checked={done}
          aria-label={course ? `${course} · ${deadline.title}` : deadline.title}
          aria-describedby={failed ? `${whenId} ${failedId}` : whenId}
          className="mt-0.5"
          onCheckedChange={(value) => tick.toggle(deadline, value === true)}
        />
      ) : null}
      <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-baseline gap-x-2">
          {course ? (
            <span className="text-xs font-medium text-muted-foreground">{course}</span>
          ) : null}
          {deadline.url ? (
            <ExternalLink
              href={deadline.url}
              className={cn(
                title,
                !done && "underline decoration-muted-foreground/40 underline-offset-4",
              )}
              showIcon={false}
            >
              {deadline.title}
            </ExternalLink>
          ) : (
            <span className={title}>{deadline.title}</span>
          )}
        </div>
        <div id={whenId} className="text-xs text-muted-foreground">
          {deadline.done ? `${t(showWho ? `doneBy.${deadline.done.by}` : "doneBy.done")} · ` : null}
          {t(`eventKind.${deadline.kind}`)}
          {when ? ` · ${formatDateTime(when, i18n.language)}` : null}
        </div>
        {failed ? (
          <p id={failedId} role="alert" className="mt-1 text-xs text-foreground">
            {t("doneBy.failed")}
          </p>
        ) : null}
      </div>
      {when && !done ? (
        // Soon: ink words with an amber clock (status colours only on glyphs, §4.2).
        <span
          className={cn(
            "inline-flex shrink-0 items-center gap-1 text-xs",
            soon ? "font-medium text-foreground" : "text-muted-foreground",
          )}
        >
          {soon ? <Clock className="size-3 text-warning" aria-hidden /> : null}
          <RelativeTime iso={when} now={now} />
        </span>
      ) : null}
    </li>
  );
}
