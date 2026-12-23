import { useTranslation } from "react-i18next";
import { DeadlineRow, type Tick } from "@/components/common/DeadlineRow";
import type { DayGroup } from "@/features/courses/lib/thisWeek";
import { formatDay } from "@/lib/format";

/** One day of a list by days: its name, what is due, then (quieter) its classes. */
export function DayRow({ group, tick }: { group: DayGroup; tick: Tick }) {
  const { t: tc, i18n } = useTranslation();
  const date = formatDay(group.iso, i18n.language);
  const relative =
    group.dayDiff === 0 ? tc("time.today") : group.dayDiff === 1 ? tc("time.tomorrow") : null;

  return (
    <li className="grid gap-x-6 py-2 last:pb-0 sm:grid-cols-[8rem_1fr]">
      <h3 className="pt-2.5 text-sm font-medium">
        {relative ?? date}
        {relative ? (
          <>
            {" "}
            <span className="block text-xs font-normal text-muted-foreground">{date}</span>
          </>
        ) : null}
      </h3>
      <div>
        {group.deadlines.length > 0 ? (
          <ul>
            {group.deadlines.map((d) => (
              <DeadlineRow key={d.id} deadline={d} showCourse tick={tick} />
            ))}
          </ul>
        ) : null}
        {group.classes.length > 0 ? (
          // Classes are context, not to-dos: keep them visibly quieter.
          <ul className="opacity-70">
            {group.classes.map((d) => (
              <DeadlineRow key={d.id} deadline={d} showCourse />
            ))}
          </ul>
        ) : null}
      </div>
    </li>
  );
}
