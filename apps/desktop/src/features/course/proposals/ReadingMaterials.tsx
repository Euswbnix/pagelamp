import { ExternalLink, FileText } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import { useCourseCalendar } from "@/api/proposalQueries";
import type { CalendarCandidate } from "@/api/types";
import { useOpenExternal } from "@/components/common/useOpenExternal";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { Spinner } from "@/components/ui/spinner";
import { isHttpUrl } from "@/lib/url";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { translateWithText } from "../timeline/evidence";
import { useCandidateChoice } from "./useCandidateChoice";
import { useLocalFile } from "./useLocalFile";

/**
 * The materials whose text a reading would send, in the sharing question: the student decides by
 * looking at them. The candidates of the course with text, by title, each to be left out or
 * opened; the same choice as under "Materials to read dates from", saved at once. One without
 * text (not downloaded, a scan) isn't here: nothing of it would be sent.
 */
export function ReadingMaterials({ courseId }: { courseId: string }) {
  const { t } = useTranslation("proposals");
  const errorText = useApiErrorText();
  const view = useCourseCalendar(courseId);
  const headingId = useId();
  const candidates = view.data?.candidates.filter((c) => c.has_text) ?? [];
  const none = view.data !== undefined && !candidates.some((c) => c.included);
  return (
    <section aria-labelledby={headingId} className="space-y-2">
      <div className="space-y-1">
        <h3 id={headingId} className="font-medium">
          {t("sources.question.title")}
        </h3>
        <p className="text-muted-foreground">{t("sources.question.hint")}</p>
      </div>
      {view.isPending ? <Spinner /> : null}
      {view.isError && !view.data ? (
        <p role="alert" className="text-destructive">
          {errorText(view.error)}
        </p>
      ) : null}
      {candidates.length > 0 ? (
        <ul aria-labelledby={headingId} className="divide-y border-y">
          {candidates.map((candidate) => (
            <MaterialRow key={candidate.material_id} courseId={courseId} candidate={candidate} />
          ))}
        </ul>
      ) : null}
      <p role="status" className={none ? undefined : "sr-only"}>
        {none ? t("sources.question.none") : ""}
      </p>
    </section>
  );
}

function MaterialRow({ courseId, candidate }: { courseId: string; candidate: CalendarCandidate }) {
  const { t } = useTranslation("proposals");
  const { checked, toggle } = useCandidateChoice(courseId, candidate);
  const openExternal = useOpenExternal();
  const openFile = useLocalFile(candidate.material_id, candidate.title);
  const id = useId();
  const { title, url } = candidate;
  const web = isHttpUrl(url);
  // Only what makes it less than "all of it goes".
  const note =
    candidate.reason === "dated_parts"
      ? t("sources.reason.dated_parts")
      : candidate.left_out === "over_budget"
        ? t("sources.leftOut.over_budget")
        : null;
  return (
    <li className="flex items-start justify-between gap-3 py-2">
      <div className="flex min-w-0 items-start gap-3">
        <Checkbox
          id={id}
          checked={checked}
          onCheckedChange={(value) => void toggle(value === true)}
          aria-describedby={note ? `${id}-note` : undefined}
          className="mt-0.5"
        />
        <div className="min-w-0 space-y-0.5">
          <Label htmlFor={id} className="leading-5 font-normal wrap-anywhere">
            {title}
          </Label>
          {note ? (
            <p id={`${id}-note`} className="text-xs text-muted-foreground">
              {note}
            </p>
          ) : null}
        </div>
      </div>
      <Button
        type="button"
        variant="link"
        size="xs"
        className="h-5 shrink-0 p-0"
        // The title is plain text from the source: never interpolated.
        aria-label={translateWithText(t, "card.openFileLabel", {}, { title })}
        onClick={() => (web ? openExternal(url ?? "") : void openFile("open"))}
      >
        {web ? <ExternalLink aria-hidden /> : <FileText aria-hidden />}
        {t("sources.question.open")}
      </Button>
    </li>
  );
}
