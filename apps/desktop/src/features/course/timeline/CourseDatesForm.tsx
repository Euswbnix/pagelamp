import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, Plus, Trash2 } from "lucide-react";
import { type FormEvent, type ReactNode, type Ref, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { type ApiError, toApiError } from "@/api/errors";
import { queryKeys, useConfirmCourseDates } from "@/api/queries";
import { useSetCourseDates } from "@/api/removalQueries";
import type {
  BreakKind,
  Course,
  CourseDatesInput,
  CourseOverview,
  CourseTimeline,
  TermResolution,
} from "@/api/types";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { addDays } from "@/features/courses/lib/plan";
import { TechnicalDetails } from "@/features/sources/TechnicalDetails";
import { breaksClash } from "@/lib/calendarInput";
import { formatIsoDate } from "@/lib/format";
import { firstWeekMonday, weeksBetween } from "@/lib/isoDate";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { SameSessionCourses, useApplyToSession, useSameSession } from "./SameSessionCourses";

const BREAK_KINDS: BreakKind[] = ["reading_week", "holiday", "winter_break", "other"];

interface BreakRow {
  key: number;
  kind: BreakKind;
  start: string;
  end: string;
  numbered: boolean;
  label: string;
}

interface DatesState {
  first: string;
  /** The number of the first week: 1, 0 ("Week 0"), or another the calendar came with. */
  firstWeek: number;
  last: string;
  examsEnd: string;
  finalExam: string;
  breaks: BreakRow[];
  hasSecond: boolean;
  secondFirst: string;
  secondLast: string;
  restart: boolean;
  /** The number the second part's first week came with; null without one. */
  secondWeek: number | null;
}

/** An end of exams further after the last class belongs to other dates (the facade's limit). */
const MAX_EXAM_DAYS = 87;

/**
 * The form's starting point: the dates the resolver uses now (never a Canvas window it set
 * aside), and before them the student's own first and last day of classes, also one the resolver
 * doesn't use: what Save confirms or gives to other courses is in the fields. Of the dates
 * borrowed around them (the school's), only what fits them is filled in. A calendar in force is
 * the student's, whole: its term dates only mirror its span, which ends with the exams.
 */
function initialState(term: TermResolution): DatesState {
  const [first, second] = term.teaching;
  const breaks = term.breaks.map((b, i) => ({
    key: i,
    kind: b.kind,
    start: b.span.start,
    end: b.span.end,
    numbered: b.numbered,
    label: b.label,
  }));
  const used: DatesState = {
    first: first?.first_class ?? term.week_one_monday ?? "",
    firstWeek: first?.first_week_number ?? 1,
    last: first?.last_class ?? "",
    examsEnd: term.exams_end ?? "",
    finalExam: term.final_exam_on ?? "",
    breaks,
    hasSecond: !!second,
    secondFirst: second?.first_class ?? "",
    secondLast: second?.last_class ?? "",
    restart: second ? second.first_week_number <= 1 : false,
    secondWeek: second?.first_week_number ?? null,
  };
  const start = term.student_start;
  const end = term.student_end;
  if (term.own_calendar || (!start && !end)) return used;
  // A last day before the second part leaves one part; else it is the second part's.
  const hasSecond = !!second && (!end || end > second.first_class);
  const own: DatesState = {
    ...used,
    first: start ?? used.first,
    last: hasSecond ? used.last : (end ?? used.last),
    hasSecond,
    secondFirst: hasSecond ? used.secondFirst : "",
    secondLast: hasSecond ? (end ?? used.secondLast) : "",
    restart: hasSecond && used.restart,
    secondWeek: hasSecond ? used.secondWeek : null,
  };
  const last = lastDay(own);
  const examsFit = !!last && own.examsEnd > last && own.examsEnd <= addDays(last, MAX_EXAM_DAYS);
  const examsEnd = examsFit ? own.examsEnd : "";
  const until = examsEnd || last;
  return {
    ...own,
    examsEnd,
    breaks: breaks.filter((b) => b.start >= own.first && (!until || b.end <= until)),
  };
}

/** The last day of classes of the course: of its second part, when it has one. */
function lastDay(s: DatesState): string {
  return s.hasSecond ? s.secondLast : s.last;
}

/**
 * Whether the fields show dates that aren't the student's own: PageLamp's, filled in. Not for a
 * calendar in force, which is the student's.
 */
function isFilledIn(shown: DatesState, term: TermResolution): boolean {
  if (term.own_calendar) return false;
  const others = [
    shown.first !== (term.student_start ?? "") && shown.first,
    lastDay(shown) !== (term.student_end ?? "") && lastDay(shown),
    shown.examsEnd,
    shown.hasSecond,
    shown.breaks.length > 0,
  ];
  return others.some(Boolean);
}

/**
 * The number of the first week. One above 1 that the form was filled with belongs to the first
 * day it came with, and the form doesn't show it: it moves with that day by whole weeks, down to
 * 1. "Week 0" and week 1 are the first week's own, whatever day it starts on.
 */
function firstWeekNumber(s: DatesState, initial: DatesState): number {
  if (s.firstWeek <= 1 || s.firstWeek !== initial.firstWeek) return s.firstWeek;
  if (!s.first || !initial.first) return s.firstWeek;
  const moved = weeksBetween(firstWeekMonday(initial.first), firstWeekMonday(s.first));
  return Math.max(1, s.firstWeek + moved);
}

/** What the number after the first part's last week follows from. */
function firstPart(s: DatesState): string {
  const breaks = s.breaks
    .filter((b) => !s.last || b.start <= s.last)
    .map((b) => [b.start, b.end, b.numbered]);
  return JSON.stringify([s.first, s.firstWeek, s.last, breaks]);
}

/**
 * The second part's first week as it came, unless the student changed the numbering: the choice
 * itself, or the weeks of the first part it continues from. Null: the choice decides.
 */
function keptSecondWeek(s: DatesState, initial: DatesState): number | null {
  if (s.restart !== initial.restart) return null;
  return s.restart || firstPart(s) === firstPart(initial) ? initial.secondWeek : null;
}

/** A key no break row has yet. */
function freeKey(breaks: BreakRow[]): number {
  return Math.max(-1, ...breaks.map((b) => b.key)) + 1;
}

/** The dates of a state, without the keys of its break rows. */
function datesOf(s: DatesState): string {
  return JSON.stringify({ ...s, breaks: s.breaks.map(({ key: _, ...row }) => row) });
}

/** A date missing from the fields, which the form asks for itself (`form2.<name>`). */
type Missing =
  | "needsFirst"
  | "needsFirstLast"
  | "needsSecondFirst"
  | "needsLast"
  | "needsFinalExam"
  | "needsBreakDates";

/** The first date that is missing for the others to be saved, or null. */
function missingDate(s: DatesState): Missing | null {
  if (!s.first) return "needsFirst";
  // The second part comes after the first one's last day...
  if (s.hasSecond && s.secondFirst && !s.last) return "needsFirstLast";
  // ... and is no part without its first day: it would be left out.
  if (s.hasSecond && !s.secondFirst) return "needsSecondFirst";
  if (s.examsEnd && !lastDay(s)) return "needsLast";
  if (halfBreak(s)) return "needsBreakDates";
  return null;
}

/** The first break without its first or last day. */
function halfBreak(s: DatesState): BreakRow | undefined {
  return s.breaks.find((b) => !b.start || !b.end);
}

/** Dates in order, and no break ending before it starts (the facade checks the rest). */
function inOrder(s: DatesState): boolean {
  const chain = [
    s.first,
    s.last,
    ...(s.hasSecond ? [s.secondFirst, s.secondLast] : []),
    s.examsEnd,
  ].filter(Boolean);
  const chainOk = chain.every((d, i) => i === 0 || (chain[i - 1] ?? d) <= d);
  const secondOk = !s.hasSecond || !s.last || !s.secondFirst || s.secondFirst > s.last;
  const examOk = !s.finalExam || s.finalExam >= s.first;
  return chainOk && secondOk && examOk && s.breaks.every((b) => b.start <= b.end);
}

function breaksOverlap({ breaks }: DatesState): boolean {
  return breaks.some((one, i) => breaks.slice(i + 1).some((other) => breaksClash(one, other)));
}

/**
 * `initial`: what the form was filled with, for the numbering the student left as it was. A final
 * exam left as it was is no answer either to a proposal that adds one or takes it away: the dates
 * then say nothing about it, and the day in force stays. (`accepts`: they are a proposal's own
 * dates, which say all that it has.)
 */
function toInput(s: DatesState, initial: DatesState, accepts = false): CourseDatesInput {
  const saysExam = accepts || s.finalExam !== initial.finalExam;
  return {
    first_class: s.first || null,
    first_week_number: firstWeekNumber(s, initial),
    last_class: s.last || null,
    exams_end: s.examsEnd || null,
    final_exam_on: (saysExam && s.finalExam) || null,
    no_final_exam: saysExam && !s.finalExam,
    breaks: s.breaks.map((b) => ({
      kind: b.kind,
      start: b.start,
      end: b.end,
      numbered: b.numbered,
      label: b.label.trim() || null,
    })),
    second_segment:
      s.hasSecond && s.secondFirst
        ? {
            first_class: s.secondFirst,
            last_class: s.secondLast || null,
            restart_numbering: s.restart,
            first_week_number: keptSecondWeek(s, initial),
          }
        : null,
  };
}

/**
 * "Course dates" (calendar design §7.10, form v2): first and last day of classes, end of
 * exams, breaks, and a second part for full-year courses. Prefilled from the resolver; saving
 * writes the student's calendar (the top authority), "Clear my dates" removes it.
 *
 * With other courses of the same session ticked ("also use these dates in"), they get what the
 * student has here once saved: the whole calendar, or the first and last day of classes where
 * that is all there is, and the list says which. Without a change, Save gives on the dates the
 * student already has; a prefill nobody saved isn't theirs to give. Whatever Save writes,
 * confirms or gives on is in the fields: a date the student saved before comes first there.
 */
export function CourseDatesForm({
  course,
  timeline,
  startRef,
  edit,
}: {
  course: Course;
  timeline: CourseTimeline;
  startRef?: Ref<HTMLInputElement>;
  /**
   * Edit a proposal instead (F3): start from its dates, and "save" accepts it with the edits.
   * No "Clear my dates" here; Cancel closes the form.
   */
  edit?: {
    term: TermResolution;
    /** The days that the materials give for the final exam, while the student hasn't chosen one. */
    examDays: string[];
    /** The student's answers changed the first part: the second one's weeks are counted again. */
    recountSecond?: boolean;
    title: string;
    saveLabel: string;
    savedMessage: string;
    save: (dates: CourseDatesInput) => Promise<void>;
    onCancel: () => void;
  };
}) {
  const { t, i18n } = useTranslation("calendar");
  const { t: tc } = useTranslation();
  const errorText = useApiErrorText();
  const ids = {
    heading: useId(),
    rows: useId(),
    first: useId(),
    last: useId(),
    exams: useId(),
    examsHint: useId(),
    finalExam: useId(),
    finalExamHint: useId(),
    breaks: useId(),
    second: useId(),
    secondFirst: useId(),
    secondLast: useId(),
    error: useId(),
  };
  const mutation = useSetCourseDates();
  const confirm = useConfirmCourseDates();
  /** The id of a date field of the break row `key`. */
  const breakId = (key: number, field: "start" | "end") => `${ids.rows}-${key}-${field}`;
  const saveRef = useRef<HTMLButtonElement>(null);
  const addBreakRef = useRef<HTMLButtonElement>(null);
  const term = edit?.term ?? timeline.term;
  // The student's own dates: a calendar in force, or term dates (a last day alone too).
  const own =
    !edit &&
    (term.anchor === "student_confirmed" ||
      term.own_calendar ||
      !!(term.student_start || term.student_end));
  // Dates kept from version 0.1 the student hasn't confirmed: given to the others only once
  // confirmed here, which Save does.
  const unconfirmed = !term.student_dates_confirmed;
  // A calendar PageLamp isn't sure about (read from materials that don't show all of it, or
  // copied): saving the dates here, as they are too, is the student's word for them.
  const inForce = !edit && term.own_calendar && term.teaching.length > 0;
  const inDoubt = inForce && term.anchor_confidence !== "high";
  // Or one without a break where the school has a reading week: saved as it is, it has none.
  const breaksUnknown =
    inForce && timeline.evidence_items.some(({ code }) => code === "breaks_unknown");
  const client = useQueryClient();
  const session = useSameSession(course.id);
  const applyToSession = useApplyToSession(course.id);

  // Which day of several the final exam is on, only the student knows.
  const examDays = edit?.examDays ?? [];
  const asksExam = examDays.length > 0;
  const filled = initialState(term);
  const initial = edit?.recountSecond ? { ...filled, secondWeek: null } : filled;
  const initialDates = datesOf(initial);
  const [state, setState] = useState(initial);
  const [shown, setShown] = useState(initialDates);
  /** What the form found wrong before sending anything: a missing date, the order, two breaks. */
  const [problem, setProblem] = useState<Missing | "invalid" | "breaksOverlap" | null>(null);
  /** Why the save here failed. */
  const [saveError, setSaveError] = useState<ApiError | null>(null);
  /** Why the copy to the others failed after the save, and the dates in force here by then. */
  const [copyFailed, setCopyFailed] = useState<{ error: ApiError; dates: string } | null>(null);
  const [pending, setPending] = useState(false);
  // When the dates in force change (saved, cleared, synced), start again from them. A break that
  // is still there keeps its row, so focus stays in it after Enter.
  if (shown !== initialDates) {
    setShown(initialDates);
    const free = [...state.breaks];
    const firstFree = freeKey(state.breaks);
    setState({
      ...initial,
      breaks: initial.breaks.map((row, i) => {
        const at = free.findIndex((b) => b.start === row.start && b.end === row.end);
        const kept = at >= 0 ? free.splice(at, 1)[0] : undefined;
        return { ...row, key: kept?.key ?? firstFree + i };
      }),
    });
    // What was wrong with the dates typed before goes with them. A copy that failed is said on
    // after the save that came before it, until these dates change again, here or elsewhere.
    setProblem(null);
    setSaveError(null);
    if (copyFailed?.dates !== initialDates) setCopyFailed(null);
  }
  // It says that the student's dates are saved here: not any more once they are cleared.
  const applyError = own ? copyFailed?.error : undefined;

  // A proposal can be accepted as shown; the student's own dates only once changed.
  const changed = !!edit || datesOf(state) !== initialDates;
  // What goes to the courses ticked: what is saved here, or else the dates the student already
  // has (not a calendar the facade can't copy).
  const applying = !edit && session.ticked.length > 0 && (changed || (own && !session.copyRefused));
  const canSave = changed || applying || inDoubt || breaksUnknown;
  // Saved as the dates form's calendar; else Save only confirms or gives on what there is.
  const savesDates = changed || inDoubt || breaksUnknown;
  const invalid = problem !== null || saveError?.kind === "invalid";

  function clearErrors() {
    setProblem(null);
    setSaveError(null);
    setCopyFailed(null);
  }

  function update(patch: Partial<DatesState>) {
    clearErrors();
    setState((s) => ({ ...s, ...patch }));
  }

  function updateBreak(key: number, patch: Partial<BreakRow>) {
    update({ breaks: state.breaks.map((b) => (b.key === key ? { ...b, ...patch } : b)) });
  }

  function addBreak() {
    const key = freeKey(state.breaks);
    update({
      breaks: [
        ...state.breaks,
        { key, kind: "reading_week", start: "", end: "", numbered: false, label: "" },
      ],
    });
    // Focus the new row's first date field once it exists.
    requestAnimationFrame(() => document.getElementById(breakId(key, "start"))?.focus());
  }

  function removeBreak(key: number) {
    update({ breaks: state.breaks.filter((b) => b.key !== key) });
    addBreakRef.current?.focus();
  }

  async function save(dates: CourseDatesInput | null, message: string) {
    clearErrors();
    setPending(true);
    try {
      if (edit && dates) await edit.save(dates);
      else await mutation.mutateAsync({ courseId: course.id, dates });
      toast.success(message);
    } catch (error) {
      // Shown inline below.
      setSaveError(toApiError(error));
    } finally {
      setPending(false);
    }
  }

  /** Read from what the save left behind: this form may not have been told of it yet. */
  function datesInForce(): string {
    const read = client.getQueryData<CourseOverview>(queryKeys.course(course.id));
    return read ? datesOf(initialState(read.timeline.term)) : initialDates;
  }

  // Saved here, then given to the courses ticked; one toast says what happened to both.
  async function saveAndApply() {
    const saving = savesDates || unconfirmed;
    clearErrors();
    setPending(true);
    try {
      if (savesDates) {
        await mutation.mutateAsync({ courseId: course.id, dates: toInput(state, initial) });
      } else if (unconfirmed) await confirm.mutateAsync({ courseId: course.id });
      const applied = await applyToSession(session.ticked, {
        saved: saving,
        afterUndo: session.offerAgain,
        failed: (error) => setCopyFailed({ error: toApiError(error), dates: datesInForce() }),
      });
      if (applied) session.untick(applied);
    } catch (error) {
      // The save failed: shown inline below, and nothing was given away.
      setSaveError(toApiError(error));
    } finally {
      setPending(false);
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (!canSave || pending) return;
    const missing = savesDates
      ? (missingDate(state) ?? (asksExam && !state.finalExam ? "needsFinalExam" : null))
      : null;
    if (missing) {
      setProblem(missing);
      document.getElementById(missingField[missing] ?? "")?.focus();
      return;
    }
    // Dates only confirmed here must be in order too: 0.1 didn't check them.
    if ((savesDates || unconfirmed) && !inOrder(state)) {
      setProblem("invalid");
      return;
    }
    if ((savesDates || unconfirmed) && breaksOverlap(state)) {
      setProblem("breaksOverlap");
      return;
    }
    if (applying) void saveAndApply();
    else void save(toInput(state, initial, !!edit), edit ? edit.savedMessage : t("form.saved"));
  }

  // A missing date is said on its own field; anything else can be any date's.
  const half = halfBreak(state);
  const missingField: Record<Missing, string | null> = {
    needsFirst: ids.first,
    needsFirstLast: ids.last,
    needsSecondFirst: ids.secondFirst,
    needsLast: state.hasSecond ? ids.secondLast : ids.last,
    needsFinalExam: ids.finalExam,
    needsBreakDates: half ? breakId(half.key, half.start ? "end" : "start") : null,
  };
  const missingId =
    problem && problem !== "invalid" && problem !== "breaksOverlap" ? missingField[problem] : null;
  const datesInvalid = invalid && !missingId;
  const isInvalid = (id: string) => datesInvalid || id === missingId || undefined;
  const describedBy = (...extra: (string | false)[]) =>
    [...extra, datesInvalid && ids.error].filter(Boolean).join(" ") || undefined;
  const dateInput = (
    id: string,
    value: string,
    onChange: (value: string) => void,
    options: { min?: string; hint?: string; ref?: Ref<HTMLInputElement> } = {},
  ) => (
    <Input
      ref={options.ref}
      id={id}
      type="date"
      value={value}
      min={options.min || undefined}
      onChange={(event) => onChange(event.target.value)}
      aria-invalid={isInvalid(id)}
      aria-describedby={describedBy(options.hint ?? false, id === missingId && ids.error)}
    />
  );

  const weekZero = (
    <WeekZeroField
      checked={state.firstWeek === 0}
      // Unticked again, the number the dates came with (0 only where this came ticked).
      onChange={(checked) => update({ firstWeek: checked ? 0 : initial.firstWeek || 1 })}
    />
  );
  // What failed, in the student's language; the facade's own words (English) under details.
  const failure = saveError ?? applyError;
  const message = problem
    ? t(`form2.${problem}`)
    : saveError
      ? saveError.kind === "invalid"
        ? t("form2.refused")
        : errorText(saveError)
      : applyError
        ? t("sameSession.failed")
        : null;

  return (
    <form onSubmit={submit} aria-labelledby={ids.heading} noValidate className="space-y-5">
      <div className="space-y-1">
        <h2 id={ids.heading} className="font-heading text-base font-semibold tracking-tight">
          {edit ? edit.title : t("form.title")}
        </h2>
        <p className="text-sm text-muted-foreground">{t("form2.description")}</p>
        {!edit && isFilledIn(initial, term) ? (
          <p className="text-sm text-muted-foreground">{t("form.prefilled")}</p>
        ) : null}
        {inDoubt ? (
          <p className="text-sm text-muted-foreground">
            {t(term.copied_calendar ? "form.copyInDoubt" : "form.inDoubt")}
          </p>
        ) : breaksUnknown ? (
          <p className="text-sm text-muted-foreground">{t("form.breaksUnknown")}</p>
        ) : null}
      </div>

      <div className="grid gap-4 sm:grid-cols-3">
        <Field data-invalid={isInvalid(ids.first)}>
          <FieldLabel htmlFor={ids.first}>{t("form.start")}</FieldLabel>
          {dateInput(ids.first, state.first, (first) => update({ first }), { ref: startRef })}
        </Field>
        <Field data-invalid={isInvalid(ids.last)}>
          {/* Not optional before a second part, which comes after it. */}
          <FieldLabel htmlFor={ids.last}>
            {t(state.hasSecond ? "form2.firstPartEnd" : "form.end")}
          </FieldLabel>
          {/* No "three weeks after" hint here: the end of exams (next field) says it. */}
          {dateInput(ids.last, state.last, (last) => update({ last }), { min: state.first })}
        </Field>
        <Field data-invalid={datesInvalid || undefined}>
          <FieldLabel htmlFor={ids.exams}>{t("form2.exams")}</FieldLabel>
          {dateInput(ids.exams, state.examsEnd, (examsEnd) => update({ examsEnd }), {
            min: lastDay(state) || state.last,
            hint: ids.examsHint,
          })}
          <FieldDescription id={ids.examsHint}>{t("form2.examsHint")}</FieldDescription>
        </Field>
        <Field data-invalid={isInvalid(ids.finalExam)}>
          <FieldLabel htmlFor={ids.finalExam}>
            {t(asksExam ? "form2.finalExamAsked" : "form2.finalExam")}
          </FieldLabel>
          {dateInput(ids.finalExam, state.finalExam, (finalExam) => update({ finalExam }), {
            min: state.first,
            hint: asksExam ? ids.finalExamHint : undefined,
          })}
          {asksExam ? (
            <FieldDescription id={ids.finalExamHint}>
              {t("form2.finalExamHint", {
                days: examDays.map((on) => formatIsoDate(on, i18n.language)).join(", "),
              })}
            </FieldDescription>
          ) : null}
        </Field>
      </div>

      <section aria-labelledby={ids.breaks} className="space-y-3">
        <div className="space-y-1">
          <h3 id={ids.breaks} className="text-sm font-medium">
            {t("form2.breaks")}
          </h3>
          <p className="text-sm text-muted-foreground">{t("form2.breaksHint")}</p>
        </div>
        {state.breaks.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("form2.noBreaks")}</p>
        ) : (
          state.breaks.map((row, i) => (
            <BreakFields
              key={row.key}
              ids={{ start: breakId(row.key, "start"), end: breakId(row.key, "end") }}
              row={row}
              index={i + 1}
              isInvalid={isInvalid}
              dateInput={dateInput}
              onChange={(patch) => updateBreak(row.key, patch)}
              onRemove={() => removeBreak(row.key)}
            />
          ))
        )}
        <Button ref={addBreakRef} type="button" variant="outline" size="sm" onClick={addBreak}>
          <Plus aria-hidden />
          {t("form2.addBreak")}
        </Button>
      </section>

      <div className="space-y-3">
        <div className="flex items-center gap-3">
          <Checkbox
            id={ids.second}
            checked={state.hasSecond}
            onCheckedChange={(value) => update({ hasSecond: value === true })}
          />
          <Label htmlFor={ids.second}>{t("form2.secondPart")}</Label>
        </div>
        {state.hasSecond ? (
          <SecondPart
            ids={{ first: ids.secondFirst, last: ids.secondLast }}
            state={state}
            restartWeek={initial.restart ? (initial.secondWeek ?? 1) : 1}
            isInvalid={isInvalid}
            update={update}
            dateInput={dateInput}
          />
        ) : null}
      </div>

      {/* Shown where the calendar has a Week 0 already; few schedules do, so else on request. */}
      {initial.firstWeek === 0 ? weekZero : <MoreOptions>{weekZero}</MoreOptions>}

      {edit ? null : (
        <SameSessionCourses
          choice={session}
          disabled={pending}
          // Two dates go along where they are all the student has and nothing is saved here; a
          // calendar otherwise (one in doubt is saved here first).
          hint={own && !savesDates && !term.own_calendar ? "hintDates" : "hintCalendar"}
        />
      )}

      {message ? (
        <div className="space-y-1">
          <FieldError id={ids.error}>{message}</FieldError>
          {failure ? (
            <TechnicalDetails lines={[failure.message]} subject={course.code ?? course.name} />
          ) : null}
        </div>
      ) : null}

      <div className="flex flex-wrap gap-2">
        <Button
          ref={saveRef}
          type="submit"
          aria-disabled={!canSave || pending}
          className="aria-disabled:opacity-50"
        >
          {pending ? tc("actions.saving") : edit ? edit.saveLabel : t("form.save")}
        </Button>
        {edit ? (
          <Button type="button" variant="outline" onClick={edit.onCancel}>
            {tc("actions.cancel")}
          </Button>
        ) : null}
        {own ? (
          <Button
            type="button"
            variant="outline"
            disabled={pending}
            onClick={() => {
              // The button disappears once the student's dates are gone; focus moves to Save.
              saveRef.current?.focus();
              void save(null, t("form.cleared"));
            }}
          >
            {t("form.clear")}
          </Button>
        ) : null}
      </div>
    </form>
  );
}

/** "The first week of classes is Week 0", for the few schedules that start so. */
function WeekZeroField({
  checked,
  onChange,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const { t } = useTranslation("calendar");
  const id = useId();
  return (
    <div className="flex items-start gap-3">
      <Checkbox
        id={id}
        checked={checked}
        onCheckedChange={(value) => onChange(value === true)}
        aria-describedby={`${id}-hint`}
        className="mt-0.5"
      />
      <div className="space-y-1">
        <Label htmlFor={id}>{t("form2.weekZero")}</Label>
        <p id={`${id}-hint`} className="text-sm text-muted-foreground">
          {t("form2.weekZeroHint")}
        </p>
      </div>
    </div>
  );
}

/** What few courses need, behind a button. */
function MoreOptions({ children }: { children: ReactNode }) {
  const { t } = useTranslation("calendar");
  return (
    <Collapsible className="space-y-3">
      <CollapsibleTrigger asChild>
        <Button type="button" variant="ghost" size="sm" className="group -ml-2">
          {t("form2.moreOptions")}
          <ChevronDown
            className="transition-transform group-aria-expanded:rotate-180 motion-reduce:transition-none"
            aria-hidden
          />
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>{children}</CollapsibleContent>
    </Collapsible>
  );
}

/** Whether the form marks the field with this id as wrong. */
type IsInvalid = (id: string) => true | undefined;
/** The form's date field, with its error marks and description. */
type DateInput = (
  id: string,
  value: string,
  onChange: (value: string) => void,
  options?: { min?: string },
) => ReactNode;

function BreakFields({
  ids: fields,
  row,
  index,
  isInvalid,
  dateInput,
  onChange,
  onRemove,
}: {
  /** The ids of its two date fields: one gets the focus when the row is added or lacks that date. */
  ids: { start: string; end: string };
  row: BreakRow;
  index: number;
  isInvalid: IsInvalid;
  dateInput: DateInput;
  onChange: (patch: Partial<BreakRow>) => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation("calendar");
  const ids = { ...fields, kind: useId(), label: useId(), numbered: useId() };
  return (
    <fieldset className="relative space-y-3 rounded-row bg-muted p-3">
      {/* The legend must be the fieldset's first child to name the group. */}
      <legend className="float-left pt-1 text-sm font-medium">
        {t("form2.breakLegend", { index })}
      </legend>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        className="absolute top-2 right-2"
        aria-label={t("form2.removeBreak", { index })}
        onClick={onRemove}
      >
        <Trash2 aria-hidden />
      </Button>
      <div className="clear-both" />
      <div className="grid gap-3 sm:grid-cols-3">
        <Field>
          <FieldLabel htmlFor={ids.kind}>{t("form2.breakKind")}</FieldLabel>
          <Select value={row.kind} onValueChange={(kind) => onChange({ kind: kind as BreakKind })}>
            <SelectTrigger id={ids.kind}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {BREAK_KINDS.map((kind) => (
                <SelectItem key={kind} value={kind}>
                  {t(`breakKind.${kind}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        <Field data-invalid={isInvalid(ids.start)}>
          <FieldLabel htmlFor={ids.start}>{t("form2.breakStart")}</FieldLabel>
          {dateInput(ids.start, row.start, (start) => onChange({ start }))}
        </Field>
        <Field data-invalid={isInvalid(ids.end)}>
          <FieldLabel htmlFor={ids.end}>{t("form2.breakEnd")}</FieldLabel>
          {dateInput(ids.end, row.end, (end) => onChange({ end }), { min: row.start })}
        </Field>
      </div>
      <div className="grid gap-3 sm:grid-cols-2 sm:items-end">
        <Field>
          <FieldLabel htmlFor={ids.label}>{t("form2.breakLabel")}</FieldLabel>
          <Input
            id={ids.label}
            value={row.label}
            maxLength={80}
            onChange={(event) => onChange({ label: event.target.value })}
          />
        </Field>
        <div className="flex items-center gap-3 pb-2">
          <Checkbox
            id={ids.numbered}
            checked={row.numbered}
            onCheckedChange={(value) => onChange({ numbered: value === true })}
          />
          <Label htmlFor={ids.numbered}>{t("form2.breakNumbered")}</Label>
        </div>
      </div>
    </fieldset>
  );
}

function SecondPart({
  ids: fields,
  state,
  restartWeek,
  isInvalid,
  update,
  dateInput,
}: {
  /** The ids of its two date fields. */
  ids: { first: string; last: string };
  state: DatesState;
  /** The week a numbering of its own starts at: 1, or 0 where the dates came so. */
  restartWeek: number;
  isInvalid: IsInvalid;
  update: (patch: Partial<DatesState>) => void;
  dateInput: DateInput;
}) {
  const { t } = useTranslation("calendar");
  const ids = { ...fields, numbering: useId() };
  return (
    <fieldset className="space-y-3 rounded-row bg-muted p-3">
      <legend className="text-sm font-medium">{t("form2.secondLegend")}</legend>
      <div className="grid gap-3 sm:grid-cols-2">
        <Field data-invalid={isInvalid(ids.first)}>
          <FieldLabel htmlFor={ids.first}>{t("form.start")}</FieldLabel>
          {dateInput(ids.first, state.secondFirst, (secondFirst) => update({ secondFirst }), {
            min: state.last,
          })}
        </Field>
        <Field data-invalid={isInvalid(ids.last)}>
          <FieldLabel htmlFor={ids.last}>{t("form.end")}</FieldLabel>
          {dateInput(ids.last, state.secondLast, (secondLast) => update({ secondLast }), {
            min: state.secondFirst,
          })}
        </Field>
      </div>
      <div className="space-y-2">
        <p id={ids.numbering} className="text-sm font-medium">
          {t("form2.numbering")}
        </p>
        <RadioGroup
          aria-labelledby={ids.numbering}
          value={state.restart ? "restart" : "continue"}
          onValueChange={(value) => update({ restart: value === "restart" })}
        >
          {(["continue", "restart"] as const).map((value) => (
            <div key={value} className="flex items-center gap-2">
              <RadioGroupItem id={`${ids.numbering}-${value}`} value={value} />
              <Label htmlFor={`${ids.numbering}-${value}`} className="font-normal">
                {t(`form2.${value === "restart" && restartWeek === 0 ? "restartZero" : value}`)}
              </Label>
            </div>
          ))}
        </RadioGroup>
      </div>
    </fieldset>
  );
}
