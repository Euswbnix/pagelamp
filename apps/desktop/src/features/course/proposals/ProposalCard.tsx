import { TriangleAlert } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { toApiError } from "@/api/errors";
import {
  useAcceptCalendarProposal,
  useDismissCalendarProposal,
  useProposalPreview,
  useSaveProposalDates,
} from "@/api/proposalQueries";
import { useSetCourseDates } from "@/api/removalQueries";
import type {
  CalendarProposal,
  Course,
  CourseCalendar,
  CourseDatesInput,
  CourseTimeline,
  ProposedDate,
} from "@/api/types";
import { AiGeneratedLabel } from "@/components/common/AiGeneratedLabel";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { applyChoice, calendarToInput, proposalAsTerm } from "@/lib/calendarInput";
import { formatDate, formatIsoDate } from "@/lib/format";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { useToday } from "@/lib/useToday";
import { CourseDatesForm } from "../timeline/CourseDatesForm";
import { CalendarStrip } from "./CalendarStrip";
import { changeText } from "./changes";
import { NotShownList, useDatesDiffer } from "./NotShownList";
import { QuoteCard } from "./QuoteCard";
import {
  answersTo,
  isExamQuestion,
  NO_BREAK,
  noticesOf,
  type Option,
  optionKey,
  type Question,
  questionsOf,
} from "./questions";
import { useWeekAfter } from "./weekAfter";

/**
 * One calendar proposal (scan, AI or the student's AI app; calendar design §7.10): a picture of
 * the term, every date with the words it comes from, what the materials don't show, the choices
 * where they disagree or dates conflict, what couldn't be checked, what accepting changes, and
 * Accept / Edit / Dismiss. An answer counts everywhere in the card: in the picture, in what
 * accepting changes, and in the dates the form starts from.
 * Proposals never take effect by themselves.
 */
export function ProposalCard({
  proposal,
  inForce,
  course,
  timeline,
  onEditing,
  onGone,
}: {
  proposal: CalendarProposal;
  /** The course's dates now, that accepting replaces. */
  inForce: CourseCalendar | null;
  course: Course;
  timeline: CourseTimeline;
  /** Its form opens or closes: the card stays while it is open, whatever became of the dates. */
  onEditing: (open: boolean) => void;
  /** After accepting or dismissing (the card goes away): where focus continues. */
  onGone: () => void;
}) {
  const { t, i18n } = useTranslation("proposals");
  const { t: tcal } = useTranslation("calendar");
  const errorText = useApiErrorText();
  const today = useToday();
  const headingId = useId();
  const accept = useAcceptCalendarProposal();
  const saveOwn = useSaveProposalDates();
  const setDates = useSetCourseDates();
  const dismiss = useDismissCalendarProposal();
  const [editing, setEditing] = useState(false);
  /** By question, as `answersTo` names them, with all that could be answered at the time. */
  const [answers, setAnswers] = useState<Record<string, { answer: string; among: string[] }>>({});
  const busy = accept.isPending || dismiss.isPending;
  const date = (iso: string) => formatIsoDate(iso, i18n.language);
  const kindLabel = (d: { kind: ProposedDate["kind"]; segment: number; week?: number | null }) => {
    const anyWeek = d.kind === "week_start" && d.week == null;
    const kind = anyWeek ? t("card.weekDates") : t(`card.kind.${d.kind}`, { week: d.week ?? "" });
    return d.segment > 0 ? t("card.secondPart", { kind }) : kind;
  };
  const when = (d: { date: string; end?: string | null }) =>
    d.end ? t("card.span", { start: date(d.date), end: date(d.end) }) : date(d.date);
  /** Every reason for the question, then what to do. */
  const legendOf = (q: Question) =>
    `${kindLabel(q)}: ${[
      ...q.codes.map((code) => t(`conflict.${code}`)),
      t(q.materialsDiffer ? "card.choose" : "card.chooseRight"),
    ].join(" ")}`;

  const questions = questionsOf(proposal, inForce);
  const notices = noticesOf(proposal);
  // A final exam with several dates is only in its question: which one it is isn't known.
  const shown = proposal.dates.filter((d) => !isExamQuestion(d));
  const noExam = proposal.no_final_exam ?? [];
  /**
   * The option chosen for a question; undefined: none yet, or one it doesn't offer any more. A
   * conflict that brings another date is a new question: the student hasn't chosen with that one
   * in view.
   */
  const answerTo = (q: Question) => {
    const given = answers[q.key];
    const offered = answersTo(q);
    if (!given || !offered.includes(given.answer)) return undefined;
    const seen = offered.every((answer) => given.among.includes(answer));
    return seen || !q.required ? given.answer : undefined;
  };
  /** The proposal's own date, chosen until the student says otherwise. */
  const byDefault = ({ kind, options: [own], required }: Question) =>
    required || !own ? undefined : optionKey(kind, own);
  const unanswered = questions.some((q) => q.required && answerTo(q) === undefined);
  const chose = questions.some((q) => {
    const answer = answerTo(q);
    return answer !== undefined && answer !== byDefault(q);
  });

  /** Which day the final exam is on isn't known while its question waits for an answer. */
  const openExam = questions.find((q) => q.kind === "final_exam" && answerTo(q) === undefined);

  /**
   * The proposal with the student's choices applied (null = exactly as proposed; choices that
   * change nothing are the same to the facade).
   */
  function edits(): CourseDatesInput | null {
    if (!chose) return null;
    let input = calendarToInput(proposal.calendar);
    for (const q of questions) {
      const answer = answerTo(q);
      if (answer === undefined) continue;
      const choice = q.options.find((o) => optionKey(q.kind, o) === answer);
      input = applyChoice(input, q, choice ?? null);
    }
    return openExam ? { ...input, final_exam_on: null, no_final_exam: false } : input;
  }

  const chosen = edits();
  const term = proposalAsTerm(proposal.calendar, chosen);
  const preview = useProposalPreview(proposal.id, chosen);
  const after = (chosen && preview.data) || proposal;
  // Dates that can't stand together: accepting them would be refused.
  const refused =
    chosen !== null && !!preview.error && toApiError(preview.error).kind === "invalid";
  const held = unanswered ? "chooseFirst" : refused ? "chosenDontFit" : null;
  // Whether they can isn't known yet, for a moment after a choice: the card shows the last one's.
  const checking = chosen !== null && (preview.isPending || preview.isPlaceholderData);
  const waits = busy || checking || held !== null;

  function edit(open: boolean) {
    setEditing(open);
    onEditing(open);
  }

  /**
   * The form's dates, changed or not, are the student's own: also where the proposal was decided
   * elsewhere while they typed.
   */
  async function saveDates(dates: CourseDatesInput) {
    try {
      await saveOwn.mutateAsync({ proposalId: proposal.id, dates });
    } catch (error) {
      if (toApiError(error).kind !== "not_found") throw error;
      await setDates.mutateAsync({ courseId: course.id, dates });
    }
    edit(false);
    onGone();
  }

  function failed(error: unknown) {
    toast.error(errorText(error));
    // Decided elsewhere (the command line, a newer reading): the card goes away too.
    if (toApiError(error).kind === "not_found") onGone();
  }

  async function onAccept() {
    if (waits) return;
    try {
      await accept.mutateAsync({ proposalId: proposal.id, edits: chosen });
      onGone();
      toast.success(t("card.accepted"));
    } catch (error) {
      failed(error);
    }
  }

  async function onDismiss() {
    if (busy) return;
    try {
      await dismiss.mutateAsync({ proposalId: proposal.id });
      toast.success(t("card.dismissed"));
      onGone();
    } catch (error) {
      failed(error);
    }
  }

  const datesDiffer = useDatesDiffer();
  const title =
    proposal.origin === "scan" || proposal.origin === "ai" || proposal.origin === "ai_app"
      ? t(`card.title.${proposal.origin}`)
      : t("card.title.other");
  const label = proposal.ai_label;
  const weekAfter = useWeekAfter();
  const dropped = proposal.dropped.reduce((n, d) => n + d.count, 0);

  return (
    <article aria-labelledby={headingId} className="pl-callout space-y-4 p-5 text-card-foreground">
      <header className="space-y-1">
        <h3 id={headingId} className="font-heading text-base font-semibold tracking-tight">
          {title}
        </h3>
        <p className="text-xs text-muted-foreground">
          {t("card.created", { date: formatDate(proposal.created_at, i18n.language) })}
        </p>
        {label ? (
          <>
            <AiGeneratedLabel meta={label} />
            {label.on_device ? (
              <p className="text-xs text-muted-foreground">{t("card.onDevice")}</p>
            ) : null}
          </>
        ) : proposal.origin === "scan" ? (
          <p className="text-xs text-muted-foreground">{t("card.scanNote")}</p>
        ) : null}
      </header>

      <CalendarStrip calendar={after.calendar} today={today} />

      {proposal.low_quality ? (
        <Alert role="status">
          <TriangleAlert aria-hidden />
          <AlertDescription>{t("card.lowQuality")}</AlertDescription>
        </Alert>
      ) : null}

      {editing ? (
        <CourseDatesForm
          course={course}
          timeline={timeline}
          edit={{
            term: openExam ? { ...term, final_exam_on: null } : term,
            examDays: openExam?.options.map((option) => option.date) ?? [],
            recountSecond:
              !!chosen?.second_segment && chosen.second_segment.first_week_number == null,
            title: t("card.editTitle"),
            saveLabel: t("card.editSave"),
            savedMessage: t("card.accepted"),
            save: saveDates,
            onCancel: () => edit(false),
          }}
        />
      ) : (
        <>
          <section className="space-y-2" aria-label={t("card.datesTitle")}>
            <h4 className="text-sm font-medium">{t("card.datesTitle")}</h4>
            <ul className="space-y-3">
              {shown.map((d) => (
                <li key={`${d.kind}-${d.segment}-${d.date}-${d.end ?? ""}`} className="space-y-1.5">
                  <p className="text-sm">
                    <span className="font-medium">{kindLabel(d)}</span>
                    {d.kind === "break_span" && d.break_kind ? (
                      <span className="text-muted-foreground">
                        {" "}
                        · {tcal(`breakKind.${d.break_kind}`)}
                      </span>
                    ) : null}
                    {" — "}
                    {when(d)}
                  </p>
                  {d.from_institution ? (
                    <p className="text-sm text-muted-foreground">{t("card.fromSchool")}</p>
                  ) : null}
                  {d.evidence.map((e) => (
                    <QuoteCard key={`${e.material_id}-${e.quote}`} evidence={e} />
                  ))}
                </li>
              ))}
            </ul>
          </section>

          <NotShownList proposal={proposal} />

          {noExam.length > 0 ? (
            <Alert role="status">
              <TriangleAlert aria-hidden />
              <AlertDescription>
                <p>{t("card.noFinalExam")}</p>
                {noExam.map((e) => (
                  <QuoteCard key={`${e.material_id}-${e.quote}`} evidence={e} />
                ))}
              </AlertDescription>
            </Alert>
          ) : null}

          {notices.map((n) => (
            <Alert key={n.key} role="status">
              <TriangleAlert aria-hidden />
              <AlertDescription>
                {kindLabel(n)}:{" "}
                {n.code ? `${t(`conflict.${n.code}`)} ${t("card.checkOrEdit")}` : datesDiffer(n)}
                {n.options.map((option) => (
                  <div key={when(option)} className="space-y-1.5 pt-1.5">
                    <p>
                      {option.evidence[0]
                        ? t("card.optionFrom", {
                            date: when(option),
                            title: option.evidence[0].title,
                          })
                        : t("card.optionOwn", { date: when(option) })}
                    </p>
                    {option.evidence.map((e) => (
                      <QuoteCard key={`${e.material_id}-${e.quote}`} evidence={e} />
                    ))}
                  </div>
                ))}
              </AlertDescription>
            </Alert>
          ))}

          {questions.map((q) => (
            <ChoiceQuestion
              key={q.key}
              question={q}
              legend={legendOf(q)}
              value={answerTo(q) ?? byDefault(q)}
              onChange={(answer) =>
                setAnswers((a) => ({ ...a, [q.key]: { answer, among: answersTo(q) } }))
              }
              when={when}
            />
          ))}

          {dropped > 0 ? (
            <div className="space-y-1 text-sm text-muted-foreground">
              <p>{t("card.dropped", { count: dropped })}</p>
              <ul className="list-disc pl-5">
                {proposal.dropped.map((d) => (
                  <li key={d.reason}>{t(`card.droppedReason.${d.reason}`, { count: d.count })}</li>
                ))}
              </ul>
            </div>
          ) : null}

          <section className="space-y-1 text-sm" aria-label={t("card.afterTitle")}>
            <h4 className="font-medium">{t("card.afterTitle")}</h4>
            <p>{t("card.after", { label: weekAfter(after) })}</p>
            {after.changes.length > 0 ? (
              <ul className="list-disc pl-5 text-muted-foreground">
                {after.changes.map((c) => (
                  <li key={`${c.code}-${c.params.map((p) => p.value).join("|")}`}>
                    {changeText(c, t, tcal, i18n.language)}
                  </li>
                ))}
              </ul>
            ) : null}
          </section>

          <div className="space-y-2">
            {held ? (
              <p id={`${headingId}-held`} className="text-sm text-muted-foreground">
                {t(`card.${held}`)}
              </p>
            ) : null}
            <div className="flex flex-wrap gap-2">
              <Button
                aria-disabled={waits || undefined}
                aria-describedby={held ? `${headingId}-held` : undefined}
                className="aria-disabled:opacity-50"
                onClick={() => void onAccept()}
              >
                {chose ? t("card.acceptChoices") : t("card.accept")}
              </Button>
              <Button variant="outline" onClick={() => edit(true)}>
                {t("card.edit")}
              </Button>
              <Button
                variant="ghost"
                aria-disabled={busy || undefined}
                onClick={() => void onDismiss()}
              >
                {t("card.dismiss")}
              </Button>
            </div>
          </div>
        </>
      )}
    </article>
  );
}

function ChoiceQuestion({
  question,
  legend,
  value,
  onChange,
  when,
}: {
  question: Question;
  legend: string;
  /** The chosen option's `optionKey`, or `NO_BREAK`. */
  value: string | undefined;
  onChange: (answer: string) => void;
  when: (d: { date: string; end?: string | null }) => string;
}) {
  const { t, i18n } = useTranslation("proposals");
  const list = new Intl.ListFormat(i18n.language, { type: "conjunction" });
  const legendId = useId();
  /** The material that gives a date, and what else does. */
  const fromOf = ({ evidence: [first], sources }: Option) => [
    ...(first?.title ? [first.title] : []),
    ...sources.map((source) => t(`card.from.${source}`)),
  ];
  /** Beside the answer that changes nothing: the student may not know their dates by heart. */
  const markOf = (answer: string) =>
    answer === question.now ? <Badge variant="outline">{t("card.sameAsNow")}</Badge> : null;
  return (
    <fieldset className="space-y-2 rounded-row bg-muted p-3">
      <legend id={legendId} className="px-1 text-sm font-medium">
        {legend}
      </legend>
      <RadioGroup aria-labelledby={legendId} value={value ?? ""} onValueChange={onChange}>
        {question.options.map((option, i) => {
          const id = `${legendId}-${i}`;
          const answer = optionKey(question.kind, option);
          const from = list.format(fromOf(option));
          return (
            <div key={id} className="space-y-1.5">
              <div className="flex items-center gap-2">
                <RadioGroupItem id={id} value={answer} />
                <Label htmlFor={id} className="flex-wrap font-normal">
                  {from
                    ? t("card.optionFrom", { date: when(option), title: from })
                    : t("card.optionOwn", { date: when(option) })}
                  {markOf(answer)}
                </Label>
              </div>
              <div className="pl-6">
                {option.evidence.map((e) => (
                  <QuoteCard key={`${e.material_id}-${e.quote}`} evidence={e} />
                ))}
              </div>
            </div>
          );
        })}
        {question.orNone ? (
          <div className="flex items-center gap-2">
            <RadioGroupItem id={`${legendId}-none`} value={NO_BREAK} />
            <Label htmlFor={`${legendId}-none`} className="flex-wrap font-normal">
              {t("card.optionNoBreak")}
              {markOf(NO_BREAK)}
            </Label>
          </div>
        ) : null}
      </RadioGroup>
    </fieldset>
  );
}
