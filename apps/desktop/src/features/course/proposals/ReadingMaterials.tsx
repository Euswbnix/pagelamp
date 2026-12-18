import { ExternalLink, FileText } from "lucide-react";
import { useId, useState } from "react";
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
 * text (not downloaded, a scan) isn't here: no text of it would be sent (its title can still be
 * in the course structure, which the service's note describes).
 *
 * Only so many are read, so one left out can bring in another, and one ticked can push another
 * out: that is said, and every row stays where it was when the question was opened.
 */
export function ReadingMaterials({ courseId }: { courseId: string }) {
  const { t } = useTranslation("proposals");
  const errorText = useApiErrorText();
  const view = useCourseCalendar(courseId);
  const headingId = useId();
  const now = view.data?.candidates;
  const [shown, setShown] = useState<Shown>({ of: undefined, rows: [], byItself: [] });
  if (now && now !== shown.of) setShown(follow(shown, now));
  const { rows, byItself } = shown;
  const none = now !== undefined && !rows.some((row) => row.included);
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
      {rows.length > 0 ? (
        <ul aria-labelledby={headingId} className="divide-y border-y">
          {rows.map((candidate) => (
            <MaterialRow key={candidate.material_id} courseId={courseId} candidate={candidate} />
          ))}
        </ul>
      ) : null}
      <div role="status" className={none || byItself.length > 0 ? undefined : "sr-only"}>
        {byItself.map(({ material_id, title, included }) => (
          <p key={material_id} className="wrap-anywhere">
            {/* The title is plain text from the source: never interpolated. */}
            {translateWithText(
              t,
              included ? "sources.question.nowRead" : "sources.question.noLongerRead",
              {},
              { title },
            )}
          </p>
        ))}
        {none ? <p>{t("sources.question.none")}</p> : null}
      </div>
    </section>
  );
}

interface Shown {
  /** The candidates `rows` were last brought up to date with. */
  of: CalendarCandidate[] | undefined;
  /** The ones with text, in the order each was first shown. */
  rows: CalendarCandidate[];
  /** What the last change ticked or unticked without the student choosing it. */
  byItself: CalendarCandidate[];
}

/** The rows with the candidates as they are now: none moves, and none goes while it is shown. */
function follow({ of: before, rows: shown, byItself }: Shown, now: CalendarCandidate[]): Shown {
  const current = new Map(now.filter((c) => c.has_text).map((c) => [c.material_id, c]));
  const rows = shown.map(
    (row) =>
      current.get(row.material_id) ?? {
        // No candidate by itself: the student had added it, and left it out again.
        ...row,
        included: false,
        student_choice: row.student_choice == null ? null : false,
      },
  );
  const known = new Map(shown.map((row) => [row.material_id, row]));
  rows.push(...[...current.values()].filter((c) => !known.has(c.material_id)));
  const turned = rows.filter(
    (row) => row.included !== (known.get(row.material_id)?.included ?? false),
  );
  if (before === undefined || turned.length === 0) return { of: now, rows, byItself };
  // A choice that is as before isn't what turned it.
  const same = (row: CalendarCandidate) =>
    (known.get(row.material_id)?.student_choice ?? null) === (row.student_choice ?? null);
  return { of: now, rows, byItself: turned.filter(same) };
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
