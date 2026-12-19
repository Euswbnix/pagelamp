import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useApi } from "@/api/context";
import { queryKeys, useApplyCourseDatesTo, useSessionCourses } from "@/api/queries";
import type { ApplySkipReason, ReplacedDates, SessionCourse } from "@/api/types";
import { CODE, SentenceWithCode } from "@/components/common/SentenceWithCode";
import { Badge } from "@/components/ui/badge";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";

/**
 * "Also use these dates in": the other courses of this course's session (one term, one week).
 * Courses with no dates of their own come ticked; one with dates of its own comes unticked and
 * says that ticking it replaces them. A hidden course is offered like the others (its dates say
 * nothing about it), and says that it is hidden. Every line can be ticked or unticked, except a
 * course with a calendar of its own: its calendar counts its weeks whatever its term dates say,
 * so a copy leaves it alone (the facade skips it), and its line says so, unticked. A calendar
 * copied from another course isn't its own (the facade's `own_calendar` is false for it): it is
 * offered like any dates, and replaced when ticked.
 *
 * Both dates forms use it. From a course with a calendar in force a copy gives that calendar,
 * whole: form v2 edits the calendar and offers the list; v1 can't, and names the command.
 */
export interface SameSessionChoice {
  courses: SessionCourse[];
  /**
   * Form v1 on a course that counts its weeks from a calendar in force (its timeline says so):
   * what the facade would copy is that calendar, not the dates in the form, so the form offers
   * no list. Always false in form v2, whose dates are that calendar.
   */
  ownCalendar: boolean;
  /**
   * That calendar can't be copied (the facade's `copy_refused`: it has no first day of
   * classes), so v1 offers no command for it either, and v2 gives nothing until a first day is
   * saved.
   */
  copyRefused: boolean;
  /**
   * The dates here start later than the term (the facade's `starts_late`): the others began when
   * the term did, so these stay in this course, in both forms.
   */
  startsLate: boolean;
  /**
   * PageLamp isn't sure about that calendar (the facade's `copy_in_doubt`), and a copy of it is
   * an estimate too: said before copying, with the list in v2 and the command in v1.
   */
  copyInDoubt: boolean;
  /** The listing couldn't be had: the form says so instead of listing nothing. */
  failed: boolean;
  chosen: ReadonlySet<string>;
  setChosen: (courseId: string, chosen: boolean) => void;
  /**
   * The courses ticked, in the order listed. None while the listing can't be had: what was
   * listed before may be out of date, and the form says the dates stay in this course.
   */
  ticked: SessionCourse[];
  /** After an apply: the courses that got the dates are unticked; the others stay as chosen. */
  untick: (courseIds: string[]) => void;
  /**
   * After an Undo, once the listing has been read again: these courses come with their default
   * again, as if listed for the first time (ticked when they have no dates of their own any
   * more), from the next listing that is read.
   */
  offerAgain: (courseIds: string[]) => void;
}

export function useSameSession(
  courseId: string,
  { ownCalendar }: { ownCalendar: boolean },
): SameSessionChoice {
  const listing = useSessionCourses(courseId);
  const courses = listing.data?.courses ?? [];
  // What the student chose stays when the listing is read again (after a save, a sync); a
  // course listed for the first time comes with its default. The default is taken from a
  // listing just read, never from one kept from before: that may predate a save or an Undo,
  // here or in that course (the form is shown again, the listing read again fails).
  const [state, setState] = useState({ seen: new Set<string>(), chosen: new Set<string>() });
  let { chosen } = state;
  const settled = listing.isSuccess && !listing.isFetching;
  const unseen = settled ? courses.filter((c) => !state.seen.has(c.course_id)) : [];
  if (unseen.length > 0) {
    const ticked = unseen.filter((c) => !c.own_dates && !c.own_calendar);
    chosen = new Set([...chosen, ...ticked.map((c) => c.course_id)]);
    setState({ seen: new Set([...state.seen, ...unseen.map((c) => c.course_id)]), chosen });
  }
  const change = (update: (next: Set<string>) => void) =>
    setState((s) => {
      const next = new Set(s.chosen);
      update(next);
      return { ...s, chosen: next };
    });
  const startsLate = listing.data?.starts_late ?? false;
  return {
    courses,
    ownCalendar,
    copyRefused: listing.data?.copy_refused ?? false,
    startsLate,
    copyInDoubt: listing.data?.copy_in_doubt ?? false,
    failed: listing.isError,
    chosen,
    ticked:
      listing.isError || ownCalendar || startsLate
        ? []
        : courses.filter((c) => chosen.has(c.course_id) && !c.own_calendar),
    setChosen: (id, on) =>
      change((next) => {
        if (on) next.add(id);
        else next.delete(id);
      }),
    untick: (ids) =>
      change((next) => {
        for (const id of ids) next.delete(id);
      }),
    offerAgain: (ids) =>
      setState((s) => ({
        seen: new Set([...s.seen].filter((id) => !ids.includes(id))),
        chosen: new Set([...s.chosen].filter((id) => !ids.includes(id))),
      })),
  };
}

/**
 * The list itself: a group of checkboxes under its label. Nothing when there is no other
 * course; a line when the courses couldn't be listed. `disabled` while a Save runs: the courses
 * ticked when it began are the ones that get the dates.
 */
export function SameSessionCourses({
  choice,
  disabled = false,
  hint = "hint",
}: {
  choice: SameSessionChoice;
  disabled?: boolean;
  /** What goes along: form v2 says it (a whole calendar, or only two dates). */
  hint?: "hint" | "hintCalendar" | "hintDates";
}) {
  const { t } = useTranslation("calendar");
  if (choice.failed) {
    // A course with a calendar of its own gives nothing to the others from here, listed or not;
    // and unlisted, there may be no other course to speak of.
    if (choice.ownCalendar) return null;
    return <p className="text-sm text-muted-foreground">{t("sameSession.listFailed")}</p>;
  }
  if (choice.courses.length === 0) return null;
  if (choice.startsLate) {
    return <p className="text-sm text-muted-foreground">{t("sameSession.startsLate")}</p>;
  }
  if (choice.ownCalendar) {
    if (choice.copyRefused) {
      return (
        <p className="text-sm text-muted-foreground">{t("sameSession.sourceCalendarRefused")}</p>
      );
    }
    return (
      <div className="space-y-1 text-sm text-muted-foreground">
        <p>
          <SentenceWithCode
            text={t("sameSession.sourceCalendar", { command: CODE })}
            code="pagelamp course copy-dates"
          />
        </p>
        {choice.copyInDoubt ? <p>{t("sameSession.inDoubt")}</p> : null}
      </div>
    );
  }
  // Every one with a calendar of its own: nothing can be ticked, and the form says why.
  const noneTickable = choice.courses.every((c) => c.own_calendar);
  return (
    <fieldset disabled={disabled} className="space-y-1">
      <legend className="text-sm font-medium">{t("sameSession.legend")}</legend>
      <p className="text-sm text-muted-foreground">
        {noneTickable ? t("sameSession.allOwnCalendar") : t(`sameSession.${hint}`)}
      </p>
      <ul className="divide-y">
        {choice.courses.map((course) => (
          <CourseRow
            key={course.course_id}
            course={course}
            checked={choice.chosen.has(course.course_id)}
            disabled={disabled}
            onCheckedChange={(on) => choice.setChosen(course.course_id, on)}
          />
        ))}
      </ul>
    </fieldset>
  );
}

function CourseRow({
  course,
  checked,
  disabled,
  onCheckedChange,
}: {
  course: SessionCourse;
  checked: boolean;
  disabled: boolean;
  onCheckedChange: (checked: boolean) => void;
}) {
  const { t } = useTranslation("calendar");
  const id = useId();
  const note = course.own_calendar
    ? t("sameSession.ownCalendar")
    : course.own_dates
      ? t("sameSession.ownDates")
      : null;
  return (
    <li className="flex items-start gap-3 py-2">
      <Checkbox
        id={id}
        checked={checked && !course.own_calendar}
        disabled={disabled || course.own_calendar}
        onCheckedChange={(value) => onCheckedChange(value === true)}
        aria-describedby={note ? `${id}-own` : undefined}
        className="mt-0.5"
      />
      <div className="min-w-0 flex-1">
        <Label htmlFor={id} className="flex flex-wrap items-center gap-2 font-medium">
          {course.code ?? course.name}
          {course.code ? (
            <span className="font-normal text-muted-foreground">{course.name}</span>
          ) : null}
          {course.hidden ? <Badge variant="outline">{t("sameSession.hidden")}</Badge> : null}
        </Label>
        {note ? (
          <p id={`${id}-own`} className="text-xs text-muted-foreground">
            {note}
          </p>
        ) : null}
      </div>
    </li>
  );
}

/**
 * After this course's dates are saved: gives them to the courses ticked, and says so in one
 * toast, with Undo: that puts every course back exactly as it was (no dates, or the ones that
 * were replaced, unconfirmed ones from version 0.1 included), except one whose dates changed
 * since the copy, which a second toast names. `saved`: something was saved
 * here, which the toast says when no other course got the dates. `afterUndo`: the courses Undo
 * put back, once they are read again. A course the dates couldn't be used in is named with the
 * reason, one sentence per reason.
 * Resolves to the courses that got them, or null when the apply failed (this course's dates
 * are saved all the same; `failed` is told why). `changedInApp`: form v2 is the one shown, so a
 * course's own calendar is changed in the app, with that form, not with the CLI.
 */
export function useApplyToSession(
  courseId: string,
  { changedInApp = false }: { changedInApp?: boolean } = {},
) {
  const { t } = useTranslation("calendar");
  const api = useApi();
  const client = useQueryClient();
  const apply = useApplyCourseDatesTo();

  /**
   * Why `courses` didn't get the dates. A course with a calendar of its own is told where that
   * calendar is changed: in its dates form (v2), or with the CLI, the one place there is while
   * form v1 is the one shown.
   */
  function skippedLine(reason: ApplySkipReason, courses: string[]): ReactNode {
    const values = { count: courses.length, courses: courses.join(", ") };
    if (reason !== "own_calendar") return t(`sameSession.skipped.${reason}`, values);
    if (changedInApp) return t("sameSession.ownCalendarThere", values);
    // The command in code style: the sentence stays text, so nothing in a course's name or
    // code is ever read as markup.
    return (
      <SentenceWithCode
        text={t("sameSession.skipped.own_calendar", { ...values, command: CODE })}
        code="pagelamp course calendar"
      />
    );
  }

  async function undo(
    replaced: ReplacedDates[],
    names: ReadonlyMap<string, string>,
    afterUndo: (courseIds: string[]) => void,
  ) {
    let restored: string[] = [];
    try {
      restored = await api.restoreCourseDates(replaced);
      if (restored.length > 0) {
        toast.success(t("sameSession.undone", { count: restored.length }));
      }
      // Their dates changed since the copy (or they are gone): the facade left them alone.
      const left = replaced.filter((r) => !restored.includes(r.course_id));
      if (left.length > 0) {
        const courses = left.map((r) => names.get(r.course_id) ?? r.course_id).join(", ");
        toast.warning(t("sameSession.undoLeft", { count: left.length, courses }));
      }
    } catch {
      toast.error(t("sameSession.undoFailed"));
    } finally {
      await client.invalidateQueries({ queryKey: queryKeys.all });
      afterUndo(restored);
    }
  }

  return async (
    targets: SessionCourse[],
    options: {
      saved: boolean;
      afterUndo: (courseIds: string[]) => void;
      failed?: (error: unknown) => void;
    },
  ) => {
    // The listing read again with the save failed: the form says the dates stay in this course,
    // so they do (what was listed before may be out of date).
    if (client.getQueryState(queryKeys.sessionCourses(courseId))?.status === "error") {
      if (options.saved) toast.success(t("form.saved"));
      return [];
    }
    let report: Awaited<ReturnType<typeof apply.mutateAsync>>;
    try {
      report = await apply.mutateAsync({ from: courseId, to: targets.map((c) => c.course_id) });
    } catch (error) {
      options.failed?.(error);
      return null;
    }
    const applied = targets.filter((c) => report.applied.includes(c.course_id));
    const names = new Map(targets.map((c) => [c.course_id, c.code ?? c.name]));
    if (applied.length > 0) {
      toast.success(t("sameSession.saved", { count: applied.length }), {
        action: {
          label: t("sameSession.undo"),
          onClick: () => void undo(report.replaced, names, options.afterUndo),
        },
      });
    } else if (options.saved) toast.success(t("form.saved"));
    // The courses skipped, by reason, in the order the facade gave them.
    const skipped = new Map<ApplySkipReason, string[]>();
    for (const { course_id, reason } of report.skipped) {
      const name = names.get(course_id);
      if (name) skipped.set(reason, [...(skipped.get(reason) ?? []), name]);
    }
    const lines = [...skipped].map(([reason, courses]) => ({
      reason,
      line: skippedLine(reason, courses),
    }));
    if (lines.length === 1) toast.warning(lines[0]?.line);
    else if (lines.length > 1) {
      toast.warning(
        <div className="space-y-1">
          {lines.map(({ reason, line }) => (
            <p key={reason}>{line}</p>
          ))}
        </div>,
      );
    }
    return report.applied;
  };
}
