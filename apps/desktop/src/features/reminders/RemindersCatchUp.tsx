import { useQueryClient } from "@tanstack/react-query";
import { BellRing, Check } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { useApi } from "@/api/context";
import { queryKeys, useStartupTasks } from "@/api/queries";
import type { Reminder } from "@/api/reminders";
import { Alert, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { focusPageHeading } from "@/lib/focus";
import { paths, settingsSections } from "@/lib/routes";
import { REMINDERS_UI } from "./availability";
import { useReminderSettings, useUnseenReminders } from "./queries";
import { reminderText } from "./reminderText";

/** The most rows; the rest is on the Deadlines page. */
const ROWS = 5;

/** The nearest deadline first, then what has none (the week, today's plan). */
function nearestFirst(a: Reminder, b: Reminder): number {
  const due = (r: Reminder) => (r.due_at ? Date.parse(r.due_at) : Number.MAX_VALUE);
  return due(a) - due(b);
}

/**
 * What the student may not know of yet (design §5.3): the course code, title and due time.
 * - Reminders on: what was sent as a notification, also with the window in front. No system says
 *   whether one was seen, and it may have been refused, silenced or gone by.
 * - Reminders off ("Not now"): what came due since the last launch, instead of notifications.
 * Opening one, or "Got it" for all, and they don't come back.
 */
export function RemindersCatchUp() {
  // Behind the switch before any query: a build without the reminder screens asks nothing.
  return REMINDERS_UI ? <CatchUp /> : null;
}

function CatchUp() {
  const { t, i18n } = useTranslation("reminders");
  const api = useApi();
  const tasks = useStartupTasks();
  const client = useQueryClient();
  const settings = useReminderSettings();
  const unseen = useUnseenReminders();
  const [seen, setSeen] = useState<ReadonlySet<string>>(new Set());
  const titleId = useId();
  const titleRef = useRef<HTMLDivElement>(null);
  // Decided by the setting at launch: with reminders on then, what was due went out as
  // notifications, and turning them off later mustn't bring those back here.
  const [offAtLaunch, setOffAtLaunch] = useState<boolean | null>(null);
  useEffect(() => {
    if (offAtLaunch === null && settings.data) setOffAtLaunch(!settings.data.run_in_background);
  }, [offAtLaunch, settings.data]);
  const on = settings.data?.run_in_background;
  const sent = unseen.data ?? [];
  const wasSent = (id: string) => sent.some((r) => r.id === id);
  // (What was due at launch may have been sent since, if reminders were on in between.)
  const due =
    offAtLaunch && on === false
      ? (tasks.data?.due_reminders ?? []).filter((r) => !wasSent(r.id))
      : [];
  const listed = [...sent, ...due].filter((r) => !seen.has(r.id)).sort(nearestFirst);
  if (listed.length === 0) return null;
  const more = listed.length - ROWS;

  function markSeen(ids: string[]) {
    setSeen((before) => new Set([...before, ...ids]));
    const refresh = () => client.invalidateQueries({ queryKey: queryKeys.unseenReminders() });
    const answered = ids.filter(wasSent);
    const shown = ids.filter((id) => !wasSent(id));
    if (answered.length > 0) api.markRemindersSeen(answered).then(refresh, () => {});
    if (shown.length > 0) api.markRemindersShown(shown).catch(() => {});
    // The row (or the whole card) goes. A new page takes the focus itself (AppShell); on the
    // same page it goes to the card's title, else the page's heading.
    requestAnimationFrame(() => {
      const active = document.activeElement;
      if (active && active !== document.body) return;
      if (titleRef.current?.isConnected) titleRef.current.focus();
      else focusPageHeading();
    });
  }

  return (
    <Alert role="region" aria-labelledby={titleId} className="mb-6 px-4 py-3">
      <BellRing aria-hidden />
      <AlertTitle id={titleId} ref={titleRef} tabIndex={-1} className="outline-none">
        {t("catchUp.title")}
      </AlertTitle>
      <div className="col-start-2 space-y-3">
        <ul className="divide-y text-sm">
          {listed.slice(0, ROWS).map((reminder) => {
            const text = reminderText(reminder, t, i18n.language);
            return (
              <li key={reminder.id} className="flex items-baseline justify-between gap-3 py-1.5">
                <span className="min-w-0">
                  <span className="font-medium">{text.title}</span>
                  {text.body ? <span className="text-muted-foreground"> · {text.body}</span> : null}
                </span>
                <Button asChild variant="ghost" size="sm" className="shrink-0">
                  <Link
                    to={destination(reminder)}
                    // "Open" alone, once per row, says nothing about which one.
                    aria-label={`${t("catchUp.open")} ${text.title}`}
                    onClick={() => markSeen([reminder.id])}
                  >
                    {t("catchUp.open")}
                  </Link>
                </Button>
              </li>
            );
          })}
          {more > 0 ? (
            <li className="py-1.5">
              <Link to={paths.deadlines} className="underline underline-offset-2">
                {t("catchUp.more", { count: more })}
              </Link>
            </li>
          ) : null}
        </ul>
        <div className="flex flex-wrap items-center gap-3">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => markSeen(listed.map((r) => r.id))}
          >
            <Check aria-hidden />
            {t("catchUp.gotIt")}
          </Button>
          <Link
            to={`${paths.settings}#${settingsSections.reminders}`}
            className="text-sm underline underline-offset-2"
          >
            {t(on ? "catchUp.notSeeing" : "catchUp.turnOn")}
          </Link>
        </div>
      </div>
    </Alert>
  );
}

/** A deadline opens its course; the week and today's plan open Courses (the plan is there). */
function destination(reminder: Reminder): string {
  return reminder.kind === "deadline_soon" && reminder.course_id
    ? paths.course(reminder.course_id)
    : paths.courses;
}
