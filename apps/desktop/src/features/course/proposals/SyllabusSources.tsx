import { Download } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useCourseCalendar, useDownloadMaterialFiles } from "@/api/proposalQueries";
import type { CalendarCandidate, Course } from "@/api/types";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { Spinner } from "@/components/ui/spinner";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { RunWarnings } from "../RunWarnings";
import { translateWithText } from "../timeline/evidence";
import { useCandidateChoice } from "./useCandidateChoice";

/**
 * "Materials to read dates from" (calendar design §7.1, D46): the candidates the facade picked,
 * why each one, whether it has text, the student's include/exclude, and an explicit, disclosed
 * download for an outline file that isn't downloaded. (Why AI reading can't run is said next to
 * the button, in ReadSyllabus; choices that can't be read are said here as well, since they leave
 * the scan nothing either and another reason may come first there.)
 */
export function SyllabusSources({ course }: { course: Course }) {
  const { t } = useTranslation("proposals");
  const headingId = useId();
  const view = useCourseCalendar(course.id);
  const data = view.data;
  if (!data) return null;

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <div className="space-y-1">
        <h3 id={headingId} className="text-sm font-medium">
          {t("sources.title")}
        </h3>
        <p className="text-sm text-muted-foreground">{t("sources.description")}</p>
        {data.sources_unreadable ? (
          <p className="text-sm">{t("sources.blocked.source_choices_unreadable")}</p>
        ) : null}
      </div>
      {data.candidates.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("sources.none")}</p>
      ) : (
        <ul aria-label={t("sources.listLabel")} className="divide-y border-y">
          {data.candidates.map((candidate) => (
            <CandidateRow key={candidate.material_id} course={course} candidate={candidate} />
          ))}
        </ul>
      )}
    </section>
  );
}

function CandidateRow({ course, candidate }: { course: Course; candidate: CalendarCandidate }) {
  const { t } = useTranslation("proposals");
  const { t: tc } = useTranslation();
  const { t: tcourse } = useTranslation("course");
  const errorText = useApiErrorText();
  const download = useDownloadMaterialFiles();
  const { checked, toggle } = useCandidateChoice(course.id, candidate);
  const id = useId();
  const status = candidate.left_out
    ? t(`sources.leftOut.${candidate.left_out}`)
    : candidate.included && candidate.reason !== "dated_parts"
      ? t("sources.included")
      : null;
  // Only a material with text can be read; the others wait for a download.
  const canToggle = candidate.has_text;

  async function downloadIt() {
    if (download.isPending) return;
    // What the run says on its way: a failed one comes back without its warnings.
    const said: string[] = [];
    const named = (key: string) => translateWithText(t, key, {}, { title: candidate.title });
    const withWarnings = (warnings: string[]) =>
      warnings.length > 0 ? { description: <RunWarnings warnings={warnings} /> } : undefined;
    try {
      const result = await download.mutateAsync({
        courseId: course.id,
        materialIds: [candidate.material_id],
        onEvent: (event) => {
          if (event.type === "warning") said.push(event.message);
        },
      });
      // A source that fails (access expired, no connection) and a file that was skipped aren't
      // errors of the call.
      if (!result.ok) {
        toast.error(tc(`sourceError.${result.error_kind ?? "other"}`), withWarnings(said));
      } else if (result.files_downloaded > 0) {
        toast.success(named("sources.downloaded"), withWarnings(result.warnings));
      } else if (result.warnings.length > 0) {
        toast.warning(named("sources.notDownloaded"), withWarnings(result.warnings));
      } else {
        toast.warning(tcourse("download.doneNone"));
      }
    } catch (error) {
      toast.error(errorText(error), withWarnings(said));
    }
  }

  return (
    <li className="flex flex-wrap items-start justify-between gap-3 py-3 text-sm">
      <div className="flex min-w-0 items-start gap-3">
        <Checkbox
          id={id}
          checked={checked}
          disabled={!canToggle}
          onCheckedChange={(value) => void toggle(value === true)}
          aria-describedby={`${id}-why`}
          className="mt-0.5"
        />
        <div className="min-w-0 space-y-0.5">
          <Label htmlFor={id} className="font-medium">
            {candidate.title}
          </Label>
          <p id={`${id}-why`} className="text-xs text-muted-foreground">
            {t(`sources.reason.${candidate.reason}`)}
            {status ? ` · ${status}` : null}
          </p>
        </div>
      </div>
      {candidate.downloadable ? (
        <Button
          size="sm"
          variant="outline"
          aria-label={t("sources.downloadLabel", { title: candidate.title })}
          aria-disabled={download.isPending || undefined}
          aria-busy={download.isPending || undefined}
          onClick={() => void downloadIt()}
        >
          {download.isPending ? <Spinner aria-hidden /> : <Download aria-hidden />}
          {download.isPending ? t("sources.downloading") : t("sources.download")}
        </Button>
      ) : null}
    </li>
  );
}
