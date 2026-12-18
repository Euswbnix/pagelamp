import { ScanSearch } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import {
  type AwaitsSharingAnswer,
  awaitsSharingAnswer,
  type EstimateRequest,
  type MaterialSharing,
  materialSharing,
} from "@/api/ai";
import { useCostEstimate } from "@/api/ai-queries";
import { toApiError } from "@/api/errors";
import { useCourseCalendar, useScanCourseCalendar } from "@/api/proposalQueries";
import type { Course } from "@/api/types";
import { Button } from "@/components/ui/button";
import { GenerateButton, GenerateSteps } from "@/features/ai/GenerateButton";
import { SharingNotAllowedNotice } from "@/features/ai/MaterialSharingNotices";
import { useAiErrorText } from "@/features/ai/useAiErrorText";
import { paths } from "@/lib/routes";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { translateWithText } from "../timeline/evidence";
import { COURSE_BLOCKS, useBlockText } from "./blockText";
import { ReadingMaterials } from "./ReadingMaterials";
import { type ReadingState, useCalendarReading } from "./useCalendarReading";

/** The "Read with AI" heading: where the stale banner's "Read the syllabus again" goes. */
export const READ_SYLLABUS_HEADING = "read-syllabus-heading";

/**
 * The two ways to read dates from the candidates (calendar design §7.2, §7.3): the scan (no
 * model, nothing sent) and "Read the syllabus with AI" with its cost, the gate's reasons and the
 * progress with Stop. With a cloud model the button asks first whether the course's materials may
 * be shared, until the student has said they may; starting stays a click of its own (D37). Both
 * ways only propose: the proposal card at the top of the tab is where the student decides.
 */
export function ReadSyllabus({ course }: { course: Course }) {
  const { t } = useTranslation("proposals");
  const view = useCourseCalendar(course.id);
  const blockText = useBlockText();
  const reading = useCalendarReading(course.id);
  const request: EstimateRequest = { feature: "course_calendar", courses: [course.id] };
  const estimate = useCostEstimate(request);
  const name = course.code ?? course.name;

  const block = view.data?.blocked ?? null;
  const courseBlock = block !== null && COURSE_BLOCKS.has(block) ? block : null;
  const sharingNotAllowed = estimate.data?.would_block === "material_sharing_not_allowed";
  // §7.12: without a model the button says so and leads to Settings, nothing more.
  const noModel = estimate.data?.would_block === "no_model_chosen";
  const { state } = reading;

  return (
    <div className="space-y-6">
      <ScanForDates
        courseId={course.id}
        unavailable={block === "no_readable_materials" || view.data?.sources_unreadable === true}
      />

      <section aria-labelledby={READ_SYLLABUS_HEADING} className="space-y-3">
        <div className="space-y-1">
          <h3 id={READ_SYLLABUS_HEADING} tabIndex={-1} className="text-sm font-medium outline-none">
            {t("reading.aiTitle")}
          </h3>
          <p className="text-sm text-muted-foreground">{t("reading.aiHint")}</p>
        </div>
        {/* The steps before Generate outlive a swap of it (e.g. a note still being read). */}
        <GenerateSteps fallbackFocus={() => document.getElementById(READ_SYLLABUS_HEADING)}>
          {courseBlock ? (
            <p className="text-sm">{blockText(courseBlock)}</p>
          ) : sharingNotAllowed ? (
            <SharingNotAllowedNotice courseId={course.id} courseName={name}>
              <WithoutCloud />
            </SharingNotAllowedNotice>
          ) : state.phase === "running" ? (
            <ReadingProgress state={state} onStop={() => void reading.stop()} />
          ) : noModel ? (
            <Button asChild variant="outline">
              <Link to={paths.settings}>{t("reading.setUp")}</Link>
            </Button>
          ) : (
            <GenerateButton
              request={request}
              label={t("reading.readWithAi")}
              sharing={{
                courseId: course.id,
                courseName: name,
                materials: <ReadingMaterials courseId={course.id} />,
              }}
              onGenerate={({ overrideBudget }) => void reading.start(overrideBudget)}
            />
          )}
        </GenerateSteps>
        {/* A start held for an answer that was given since: the next step is above. */}
        <ReadingOutcome state={answeredSince(state, course) ? { phase: "idle" } : state} />
      </section>
    </div>
  );
}

/** The answer each held start waited on. */
const HELD_FOR: Record<AwaitsSharingAnswer, MaterialSharing> = {
  material_sharing_unanswered: "unanswered",
  material_sharing_not_sure: "not_sure",
};

/** Whether a start failed only for want of a "yes" and the course has another answer by now. */
function answeredSince(state: ReadingState, course: Course): boolean {
  if (state.phase !== "failed") return false;
  const { blocked } = toApiError(state.error);
  return awaitsSharingAnswer(blocked) && materialSharing(course) !== HELD_FOR[blocked];
}

/** What finds the dates of a course whose materials may not go to a cloud service. */
function WithoutCloud() {
  const { t } = useTranslation("proposals");
  return (
    <>
      <p>{t("reading.withoutCloud.title")}</p>
      <ul className="list-disc space-y-1 pl-5">
        <li>{t("reading.withoutCloud.scan")}</li>
        <li>
          <Link to={paths.settings} className="underline underline-offset-4">
            {t("reading.withoutCloud.local")}
          </Link>
        </li>
        <li>{t("reading.withoutCloud.form")}</li>
      </ul>
    </>
  );
}

/** "Reading with <backend> · <model>", the stage, and Stop. */
function ReadingProgress({
  state,
  onStop,
}: {
  state: Extract<ReadingState, { phase: "running" }>;
  onStop: () => void;
}) {
  const { t } = useTranslation("proposals");
  return (
    <div className="space-y-2 text-sm">
      <p className="font-medium">
        {state.backend && state.model
          ? // The backend label and model id come from outside the translations: plain text.
            translateWithText(
              t,
              state.onDevice ? "reading.runningOnDevice" : "reading.running",
              {},
              { backend: state.backend, model: state.model },
            )
          : t("reading.starting")}
      </p>
      {state.stage ? (
        <p className="text-muted-foreground">{t(`reading.stage.${state.stage}`)}</p>
      ) : null}
      <Button
        type="button"
        size="sm"
        variant="outline"
        onClick={onStop}
        aria-disabled={state.stopping || undefined}
        className="aria-disabled:opacity-50"
      >
        {state.stopping ? t("reading.stopping") : t("reading.stop")}
      </Button>
    </div>
  );
}

/**
 * How the run ended. A live region that always exists, so screen readers hear the start and the
 * end (not every stage); a failure is an alert.
 */
function ReadingOutcome({ state }: { state: ReadingState }) {
  const { t } = useTranslation("proposals");
  const errorText = useAiErrorText("course_calendar");
  let text = "";
  if (state.phase === "running") text = t("reading.readingNow");
  else if (state.phase === "done") text = t("reading.done");
  else if (state.phase === "stopped") text = t("reading.stopped");
  return (
    <>
      <p role="status" className={state.phase === "running" ? "sr-only" : "text-sm"}>
        {text}
      </p>
      {state.phase === "failed" ? (
        <div role="alert" className="text-sm">
          <p className="font-medium">{t("reading.failed")}</p>
          <p className="text-muted-foreground">{errorText(state.error)}</p>
        </div>
      ) : null}
    </>
  );
}

/** "Find dates without AI": the deterministic scan (design §7.2). */
function ScanForDates({ courseId, unavailable }: { courseId: string; unavailable: boolean }) {
  const { t } = useTranslation("proposals");
  const scan = useScanCourseCalendar();
  const errorText = useApiErrorText();
  const hintId = useId();
  const [result, setResult] = useState<"found" | "nothing" | null>(null);

  async function run() {
    if (scan.isPending || unavailable) return;
    setResult(null);
    try {
      const proposal = await scan.mutateAsync({ courseId });
      setResult(proposal ? "found" : "nothing");
    } catch {
      // Shown below (scan.error).
    }
  }

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-3">
        <Button
          type="button"
          variant="outline"
          onClick={() => void run()}
          aria-disabled={unavailable || scan.isPending || undefined}
          aria-describedby={hintId}
          className="aria-disabled:opacity-50"
        >
          <ScanSearch aria-hidden />
          {scan.isPending ? t("reading.scanning") : t("reading.scan")}
        </Button>
      </div>
      <p id={hintId} className="text-sm text-muted-foreground">
        {t("reading.scanHint")}
      </p>
      <p role="status" className="text-sm">
        {result === "found"
          ? t("reading.scanFound")
          : result === "nothing"
            ? t("reading.scanNothing")
            : ""}
      </p>
      {scan.error ? (
        <p role="alert" className="text-sm">
          {errorText(scan.error)}
        </p>
      ) : null}
    </div>
  );
}
