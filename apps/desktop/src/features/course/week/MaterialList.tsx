import { BookMarked, FileText, Link2, type LucideIcon, Megaphone, StickyNote } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import type { AiMaterialsState, MaterialKind, MaterialView } from "@/api/types";
import { AiMaterialsStatus } from "@/components/common/AiMaterialsStatus";
import { ExternalLink } from "@/components/common/ExternalLink";
import { formatDay } from "@/lib/format";
import { isHttpUrl } from "@/lib/url";
import { TextStatusLabel } from "./TextStatusLabel";

const MATERIAL_ICON: Record<MaterialKind, LucideIcon> = {
  file: FileText,
  page: StickyNote,
  syllabus: BookMarked,
  announcement: Megaphone,
  external_link: Link2,
};

/** Materials of one week, with a "4 of 6 materials readable by your AI app" line. */
export function MaterialList({
  materials,
  aiMaterials,
  hidden,
}: {
  materials: MaterialView[];
  aiMaterials: AiMaterialsState;
  /** The course is hidden: the AI app doesn't see it. */
  hidden: boolean;
}) {
  const { t } = useTranslation("course");
  const headingId = useId();
  // Like the facade's count: indexed with text (a scan is "ok" with no chunks).
  const readable = materials.filter((m) => m.text_status === "ok" && m.chunk_count > 0).length;
  return (
    <section aria-labelledby={headingId} className="space-y-2">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <h3 id={headingId} className="text-sm font-medium text-muted-foreground">
          {t("week.materials")}
        </h3>
        <AiMaterialsStatus
          state={aiMaterials}
          hidden={hidden}
          indexed={readable}
          total={materials.length}
          className="text-sm text-muted-foreground"
        />
      </div>
      {/* Two-line rows between hairlines, no card (docs/design/macos-shell.md §3.2). */}
      <ul className="divide-y border-t">
        {materials.map((material) => (
          <MaterialRow
            key={material.id}
            material={material}
            aiReadable={aiMaterials === "readable" && !hidden}
          />
        ))}
      </ul>
    </section>
  );
}

function MaterialRow({ material, aiReadable }: { material: MaterialView; aiReadable: boolean }) {
  const { t, i18n } = useTranslation("course");
  const english = (i18n.resolvedLanguage ?? i18n.language).startsWith("en");
  const { t: tc } = useTranslation();
  const Icon = MATERIAL_ICON[material.kind];
  const meta = [
    tc(`materialKind.${material.kind}`),
    material.module_name,
    material.published_at
      ? t("week.published", { date: formatDay(material.published_at, i18n.language) })
      : null,
  ].filter(Boolean);

  return (
    <li className="flex items-start gap-3 py-3">
      <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
      <div className="min-w-0 flex-1 space-y-0.5">
        {/* Only http(s) links open; file:// URLs from course folders stay plain text. */}
        {isHttpUrl(material.url) ? (
          <ExternalLink href={material.url} className="font-medium">
            {material.title}
          </ExternalLink>
        ) : (
          <span className="font-medium">{material.title}</span>
        )}
        <p className="text-xs text-muted-foreground">{meta.join(" · ")}</p>
      </div>
      <div className="flex max-w-[45%] shrink-0 flex-col items-end gap-0.5 text-right">
        <TextStatusLabel
          status={material.text_status}
          chunks={material.chunk_count}
          aiReadable={aiReadable}
          blocked={material.download_blocked}
          problem={material.text_problem}
        />
        {/* Why there is no text, from the facade's code; an older facade's English message
            (no code) shows only in an English UI. */}
        {material.text_problem ? (
          <p className="text-xs text-muted-foreground">
            {tc(`textProblem.${material.text_problem}`)}
          </p>
        ) : material.text_error && english ? (
          <p className="text-xs text-muted-foreground">{material.text_error}</p>
        ) : null}
      </div>
    </li>
  );
}
