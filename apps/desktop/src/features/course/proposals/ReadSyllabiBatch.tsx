import { CircleAlert, CircleCheck, CircleMinus, FileSearch } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";
import { awaitsSharingAnswer, type EstimateRequest, type HeldCourse } from "@/api/ai";
import { useCostEstimate } from "@/api/ai-queries";
import {
  useAcceptPassingProposals,
  useCourseCalendars,
  useSnoozeCalendarOffers,
  useSyllabusReadingOffers,
} from "@/api/proposalQueries";
import { useCourses } from "@/api/queries";
import type { CalendarProposal, CalendarRunOutcome, CourseSummary } from "@/api/types";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { AskSharingButton, GenerateButton, GenerateSteps } from "@/features/ai/GenerateButton";
import { useAiErrorText } from "@/features/ai/useAiErrorText";
import { focusPageHeading } from "@/lib/focus";
import { paths } from "@/lib/routes";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { translateWithText } from "../timeline/evidence";
import { useBlockText } from "./blockText";
import { FoundDates } from "./FoundDates";
import { NotShownTexts } from "./NotShownList";
import { ReadingMaterials } from "./ReadingMaterials";
import { type BatchState, useCalendarBatch } from "./useCalendarBatch";

/**
 * "Read syllabi for N courses" on the Courses page (calendar design §7.3): the courses the facade
 * offers (Current, Upcoming or Unknown, without an accepted calendar), the total "≈ $x" first,
 * then one course after another with Stop, and each course's outcome with a link to check it.
 * Only the courses a run would read are counted and read: one that waits for its sharing question
 * (D37) is listed with the question, each course on its own, and one held for another reason says
 * why. Nothing is accepted unseen: every course's dates are in the list, and the student ticks the
 * ones that match the outline. Where the outline doesn't show them all, the course is opened.
 * "Not now" hides the offers for 14 days, like the lifecycle banner.
 */
export function ReadSyllabiBatch({
  focusWhenGone,
}: {
  /** Where focus goes when an answer leaves nothing to read or ask, and the card goes with it. */
  focusWhenGone: () => HTMLElement | null;
}) {
  const { t } = useTranslation("proposals");
  const offers = useSyllabusReadingOffers();
  const courses = useCourses();
  const batch = useCalendarBatch();
  const snooze = useSnoozeCalendarOffers();
  const errorText = useApiErrorText();
  const headingId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const byId = new Map((courses.data ?? []).map((c) => [c.course.id, c]));
  const { state } = batch;

  const ids = offers.data?.map((o) => o.course_id) ?? [];
  const request: EstimateRequest | null =
    ids.length > 0 ? { feature: "course_calendar", courses: ids } : null;
  const estimate = useCostEstimate(request);
  const quiet = state.phase === "idle";
  // What the estimate leaves out, in the order offered; nothing known yet = nothing left out.
  const offered = new Set(ids);
  const held = estimate.data?.held.filter((h) => offered.has(h.course_id)) ?? [];
  const waiting = held.filter((h) => awaitsSharingAnswer(h.reason));
  const others = held.filter((h) => !awaitsSharingAnswer(h.reason));
  const heldIds = new Set(held.map((h) => h.course_id));
  const reads = ids.filter((id) => !heldIds.has(id));
  const noCard =
    quiet &&
    // §7.12: no model, no nagging on the home screen (each Timeline tab says how to set it up).
    (estimate.data?.would_block === "no_model_chosen" ||
      // Nor with nothing to read and nothing to ask (e.g. every course "not allowed").
      (reads.length === 0 && waiting.length === 0));

  async function notNow() {
    if (snooze.isPending) return;
    try {
      await snooze.mutateAsync();
      toast.success(t("batch.snoozed"));
      // The card (and the focused button) goes away; continue from the page heading.
      focusPageHeading();
    } catch (error) {
      toast.error(errorText(error));
    }
  }

  // Around the card: the question stays open when what is picked in it leaves no card behind it.
  return (
    <GenerateSteps fallbackFocus={() => heading.current ?? focusWhenGone()}>
      {noCard ? null : (
        <Card aria-labelledby={headingId} role="region">
          <CardHeader>
            <CardTitle className="flex items-center gap-2">
              <FileSearch className="size-4 text-muted-foreground" aria-hidden />
              <h2 id={headingId} ref={heading} tabIndex={-1} className="outline-none">
                {t("batch.title")}
              </h2>
            </CardTitle>
            {state.phase === "idle" && ids.length > 0 ? (
              <CardDescription>{t("batch.description", { count: ids.length })}</CardDescription>
            ) : null}
            {state.phase === "idle" ? (
              <CardAction>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  // Starts with the visible text; tells it apart from the lifecycle banner's "Not now".
                  aria-label={t("batch.notNowLabel")}
                  aria-disabled={snooze.isPending || undefined}
                  className="aria-disabled:opacity-50"
                  onClick={() => void notNow()}
                >
                  {t("batch.notNow")}
                </Button>
              </CardAction>
            ) : null}
          </CardHeader>
          <CardContent className="space-y-4">
            <BatchProgress state={state} byId={byId} onStop={() => void batch.stop()} />
            {request && state.phase === "idle" ? (
              <div className="space-y-4">
                {reads.length > 0 ? (
                  <GenerateButton
                    request={request}
                    label={t("batch.read", { count: reads.length })}
                    onGenerate={({ overrideBudget }) => void batch.start(reads, overrideBudget)}
                  />
                ) : null}
                {waiting.length > 0 ? (
                  <HeldCourses
                    title={t("batch.waiting", { count: waiting.length })}
                    hint={t("batch.waitingHint")}
                    held={waiting}
                    request={request}
                    byId={byId}
                  />
                ) : null}
                {others.length > 0 ? (
                  <HeldCourses
                    title={t("batch.leftOut", { count: others.length })}
                    held={others}
                    request={request}
                    byId={byId}
                  />
                ) : null}
              </div>
            ) : null}
            {state.phase === "finished" ? (
              <BatchResults
                outcomes={state.outcomes}
                stopped={state.stopped}
                byId={byId}
                onDone={batch.reset}
              />
            ) : null}
            <BatchFailure state={state} />
          </CardContent>
        </Card>
      )}
    </GenerateSteps>
  );
}

/** The course's code, with its name when another course has the same code. */
function courseLabel(byId: Map<string, CourseSummary>, id: string | null): string {
  if (!id) return "";
  const c = byId.get(id)?.course;
  if (!c) return id;
  if (!c.code) return c.name;
  const shared = [...byId.values()].some((o) => o.course.id !== id && o.course.code === c.code);
  return shared ? `${c.code} — ${c.name}` : c.code;
}

/**
 * Courses this batch doesn't read, each with its link. One that waits for its sharing question
 * has the question's button: about that course alone, never one answer for all of them.
 */
function HeldCourses({
  title,
  hint,
  held,
  request,
  byId,
}: {
  title: string;
  hint?: string;
  held: HeldCourse[];
  /** The batch they are held out of. */
  request: EstimateRequest;
  byId: Map<string, CourseSummary>;
}) {
  const titleId = useId();
  return (
    <div className="space-y-2 text-sm">
      <div className="space-y-1">
        <p id={titleId} className="font-medium">
          {title}
        </p>
        {hint ? <p className="text-muted-foreground">{hint}</p> : null}
      </div>
      <ul aria-labelledby={titleId} className="divide-y border-t">
        {held.map((h) => (
          <HeldRow
            key={h.course_id}
            held={h}
            request={request}
            name={courseLabel(byId, h.course_id)}
          />
        ))}
      </ul>
    </div>
  );
}

function HeldRow({
  held: { course_id, reason },
  request,
  name,
}: {
  held: HeldCourse;
  request: EstimateRequest;
  name: string;
}) {
  const { t } = useTranslation("proposals");
  const blockText = useBlockText();
  const ids = { name: useId(), why: useId(), ask: useId() };
  const asks = awaitsSharingAnswer(reason);
  return (
    <li className="flex items-start justify-between gap-3 py-2.5">
      <div className="min-w-0">
        <Link
          id={ids.name}
          to={`${paths.course(course_id)}?tab=timeline`}
          className="font-medium underline-offset-4 hover:underline"
        >
          {name}
        </Link>
        <p id={ids.why} className="text-muted-foreground">
          {asks ? t(`batch.held.${reason}`) : blockText(reason)}
        </p>
      </div>
      {asks ? (
        <AskSharingButton
          id={ids.ask}
          size="sm"
          variant="outline"
          // Named with its course: the card can ask about several.
          aria-labelledby={`${ids.ask} ${ids.name}`}
          aria-describedby={ids.why}
          question={{
            courseId: course_id,
            courseName: name,
            materials: <ReadingMaterials courseId={course_id} />,
          }}
          request={request}
        >
          {t("batch.answer")}
        </AskSharingButton>
      ) : null}
    </li>
  );
}

/** "Reading 2 of 5 · DEM332", the stage and Stop; announced when it starts, not per stage. */
function BatchProgress({
  state,
  byId,
  onStop,
}: {
  state: BatchState;
  byId: Map<string, CourseSummary>;
  onStop: () => void;
}) {
  const { t } = useTranslation("proposals");
  const running = state.phase === "running" ? state : null;
  return (
    <>
      <p role="status" className="sr-only">
        {running ? t("batch.started", { count: running.total }) : ""}
      </p>
      {running ? (
        <div className="space-y-2 text-sm">
          <p className="font-medium">
            {running.courseId
              ? // Course codes come from the source: plain text, never interpolated.
                translateWithText(
                  t,
                  "batch.progress",
                  { done: running.index + 1, total: running.total },
                  { course: courseLabel(byId, running.courseId) },
                )
              : t("reading.starting")}
          </p>
          {running.stage ? (
            <p className="text-muted-foreground">{t(`reading.stage.${running.stage}`)}</p>
          ) : null}
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={onStop}
            aria-disabled={running.stopping || undefined}
            className="aria-disabled:opacity-50"
          >
            {running.stopping ? t("reading.stopping") : t("batch.stop")}
          </Button>
        </div>
      ) : null}
    </>
  );
}

/** Each course's outcome with its dates, and "Accept the ticked ones": none is ticked at first. */
function BatchResults({
  outcomes,
  stopped,
  byId,
  onDone,
}: {
  outcomes: CalendarRunOutcome[];
  stopped: boolean;
  byId: Map<string, CourseSummary>;
  onDone: () => void;
}) {
  const { t } = useTranslation("proposals");
  const accept = useAcceptPassingProposals();
  const errorText = useApiErrorText();
  const hintId = useId();
  const [accepted, setAccepted] = useState<Set<number>>(new Set());
  const [ticked, setTicked] = useState<Set<number>>(new Set());
  const made = outcomes.filter((o) => o.proposal_id != null).length;
  // The proposals as they are stored now: one may be replaced, or stop passing, while the list is
  // open. Its box goes then, and a tick it had doesn't count.
  const undecided = outcomes.filter((o) => o.proposal_id != null && !accepted.has(o.proposal_id));
  const calendars = useCourseCalendars(undecided.map((o) => o.course_id));
  const proposals = new Map(
    calendars.flatMap((c) => c.data?.proposals ?? []).map((p) => [p.id, p] as const),
  );
  const boxes = undecided.flatMap((o) => {
    const proposal = proposals.get(o.proposal_id as number);
    return proposal?.passing ? [proposal.id] : [];
  });
  const chosen = boxes.filter((id) => ticked.has(id));

  function tick(id: number, on: boolean) {
    setTicked((s) => new Set(on ? [...s, id] : [...s].filter((other) => other !== id)));
  }

  async function acceptTicked() {
    if (accept.isPending || chosen.length === 0) return;
    const ids = chosen;
    try {
      await accept.mutateAsync({ proposalIds: ids });
      setAccepted((s) => new Set([...s, ...ids]));
      setTicked(new Set());
    } catch {
      // Shown below (accept.error).
    }
  }

  return (
    <div className="space-y-3 text-sm">
      <p role="status">
        {stopped ? t("batch.stopped", { count: made }) : t("batch.finished", { count: made })}
      </p>
      <ul className="divide-y border-t">
        {outcomes.map((o) => (
          <OutcomeRow
            key={o.course_id}
            outcome={o}
            name={courseLabel(byId, o.course_id)}
            accepted={o.proposal_id != null && accepted.has(o.proposal_id)}
            proposal={o.proposal_id == null ? undefined : proposals.get(o.proposal_id)}
            ticked={o.proposal_id != null && ticked.has(o.proposal_id)}
            onTick={tick}
          />
        ))}
      </ul>
      {boxes.length > 0 ? (
        <p id={hintId} className="text-muted-foreground">
          {t("batch.tickHint")}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2">
        {boxes.length > 0 ? (
          <Button
            type="button"
            onClick={() => void acceptTicked()}
            aria-disabled={accept.isPending || chosen.length === 0 || undefined}
            aria-describedby={hintId}
            className="aria-disabled:opacity-50"
          >
            {t("batch.acceptTicked")}
          </Button>
        ) : null}
        <Button type="button" variant="ghost" onClick={onDone}>
          {t("batch.done")}
        </Button>
      </div>
      {accepted.size > 0 ? (
        <p role="status">{t("batch.accepted", { count: accepted.size })}</p>
      ) : null}
      {accept.error ? <p role="alert">{errorText(accept.error)}</p> : null}
    </div>
  );
}

/**
 * One course of the batch. Its dates come from the proposal as it is stored now; the box to tick
 * is there only beside them, and only where the outline shows them all.
 */
function OutcomeRow({
  outcome: o,
  name,
  accepted,
  proposal: stored,
  ticked,
  onTick,
}: {
  outcome: CalendarRunOutcome;
  name: string;
  accepted: boolean;
  /** Its proposal as it is stored now, if it still waits. */
  proposal: CalendarProposal | undefined;
  ticked: boolean;
  onTick: (proposalId: number, on: boolean) => void;
}) {
  const { t } = useTranslation("proposals");
  const blockText = useBlockText();
  const ids = { tick: useId(), dates: useId() };
  const id = accepted ? null : (o.proposal_id ?? null);
  const proposal = accepted ? undefined : stored;

  let icon = <CircleMinus className="size-4 text-muted-foreground" aria-hidden />;
  let text: string;
  if (accepted) {
    icon = <CircleCheck className="size-4 text-success" aria-hidden />;
    text = t("batch.outcome.accepted");
  } else if (id != null) {
    icon = <CircleAlert className="size-4 text-warning" aria-hidden />;
    text = t((proposal ?? o).passing ? "batch.outcome.compare" : "batch.outcome.notShown");
  } else if (o.blocked) {
    text = blockText(o.blocked);
  } else if (o.error === "cancelled") {
    text = t("batch.outcome.stopped");
  } else if (o.error) {
    icon = <CircleAlert className="size-4 text-warning" aria-hidden />;
    text = t("batch.outcome.failed");
  } else {
    text = t("batch.outcome.nothing");
  }
  return (
    <li className="flex items-start gap-3 py-2.5">
      <span className="mt-0.5 shrink-0">
        {proposal?.passing ? (
          <Checkbox
            id={ids.tick}
            checked={ticked}
            onCheckedChange={(value) => onTick(proposal.id, value === true)}
            aria-label={t("batch.tick", { course: name })}
            aria-describedby={ids.dates}
          />
        ) : (
          icon
        )}
      </span>
      <div className="min-w-0 flex-1 space-y-1">
        <Link
          to={`${paths.course(o.course_id)}?tab=timeline`}
          className="font-medium underline-offset-4 hover:underline"
        >
          {name}
        </Link>
        <p className="text-muted-foreground">{text}</p>
        {proposal ? <FoundDates id={ids.dates} proposal={proposal} /> : null}
        {proposal && !proposal.passing ? <NotShownTexts proposal={proposal} /> : null}
      </div>
    </li>
  );
}

function BatchFailure({ state }: { state: BatchState }) {
  const { t } = useTranslation("proposals");
  const errorText = useAiErrorText();
  if (state.phase !== "failed") return null;
  return (
    <div role="alert" className="text-sm">
      <p className="font-medium">{t("batch.failed")}</p>
      <p className="text-muted-foreground">{errorText(state.error)}</p>
    </div>
  );
}
