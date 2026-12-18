import { Info } from "lucide-react";
import { type ReactNode, useId } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { Button } from "@/components/ui/button";
import { paths } from "@/lib/routes";

/**
 * The student answered question (b) with "not allowed", so a cloud run is held. Offers what still
 * works (`children`, a model on this computer, a structure-only overview) and a way to change the
 * answer. Neutral styling: respecting the answer is not an error.
 */
export function SharingNotAllowedNotice({
  courseId,
  courseName,
  onUseLocal,
  onStructureOnly,
  children,
}: {
  courseId: string;
  courseName: string;
  /** Present when an on-device model is set up. */
  onUseLocal?: () => void;
  /** Present where the feature has a structure-only variant. */
  onStructureOnly?: () => void;
  /** What else the feature still does without it. */
  children?: ReactNode;
}) {
  const { t } = useTranslation("ai");
  const headingId = useId();
  return (
    <section aria-labelledby={headingId} className="pl-callout flex gap-3 p-4 text-sm">
      <Info className="mt-0.5 size-4 shrink-0" aria-hidden />
      <div className="min-w-0 space-y-2">
        <h3 id={headingId} className="font-medium">
          {t("sharing.notAllowed.title")}
        </h3>
        <p className="text-muted-foreground">
          {t("sharing.notAllowed.body", { course: courseName })}
        </p>
        {children}
        <div className="flex flex-wrap gap-2">
          {onUseLocal ? (
            <Button type="button" size="sm" onClick={onUseLocal}>
              {t("sharing.notAllowed.useLocal")}
            </Button>
          ) : null}
          {onStructureOnly ? (
            <Button type="button" size="sm" variant="outline" onClick={onStructureOnly}>
              {t("sharing.notAllowed.structureOnly")}
            </Button>
          ) : null}
          <Button asChild size="sm" variant="ghost">
            <Link to={`${paths.course(courseId)}?tab=policy`}>
              {t("sharing.notAllowed.change")}
            </Link>
          </Button>
        </div>
      </div>
    </section>
  );
}
