import { ExternalLink, FileText } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import type { ExplanationMaterial } from "@/api/explain";
import { useOpenExternal } from "@/components/common/useOpenExternal";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { useAiErrorText } from "@/features/ai/useAiErrorText";
import { useLocalFile } from "@/features/course/proposals/useLocalFile";
import { translateWithText } from "@/features/course/timeline/evidence";
import { isHttpUrl } from "@/lib/url";
import { useExplanationMaterials } from "./useExplanation";

/**
 * The materials whose text an explanation would send, in the sharing question: the student
 * decides by looking at them, each to be opened. Exactly what the run selects (the facade's own
 * list), so nothing is to be left out here: what looks like graded work already is, unless this
 * run includes it.
 */
export function ExplanationMaterials({
  courseId,
  week,
  include,
}: {
  courseId: string;
  week: number | null;
  include: string[];
}) {
  const { t } = useTranslation("explain");
  const errorText = useAiErrorText();
  const materials = useExplanationMaterials(courseId, week, include);
  const headingId = useId();
  return (
    <section aria-labelledby={headingId} className="space-y-2">
      <div className="space-y-1">
        <h3 id={headingId} className="font-medium">
          {t("question.title")}
        </h3>
        <p className="text-muted-foreground">
          {t(include.length > 0 ? "question.hintIncluded" : "question.hint")}
        </p>
      </div>
      {materials.isPending ? <Spinner /> : null}
      {materials.isError ? (
        <p role="alert" className="text-destructive">
          {errorText(materials.error)}
        </p>
      ) : (
        <ul aria-labelledby={headingId} className="divide-y border-y empty:hidden">
          {materials.data?.map((material) => (
            <MaterialRow key={material.material_id} material={material} />
          ))}
        </ul>
      )}
    </section>
  );
}

function MaterialRow({
  material: { material_id, title, url, in_part },
}: {
  material: ExplanationMaterial;
}) {
  const { t } = useTranslation("proposals");
  const { t: te } = useTranslation("explain");
  const openExternal = useOpenExternal();
  const openFile = useLocalFile(material_id, title);
  const web = isHttpUrl(url);
  return (
    <li className="flex items-start justify-between gap-3 py-2">
      <div className="min-w-0 space-y-0.5">
        <p className="leading-5 wrap-anywhere">{title}</p>
        {in_part ? <p className="text-xs text-muted-foreground">{te("question.inPart")}</p> : null}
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
