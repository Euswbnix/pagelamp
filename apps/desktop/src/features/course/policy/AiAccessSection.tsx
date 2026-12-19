import { useId } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useSetCourseAiAccess } from "@/api/queries";
import type { AiMaterialsState, Course } from "@/api/types";
import { brand } from "@/brand";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { formatList } from "@/lib/format";
import { useApiErrorText } from "@/lib/useApiErrorText";
import { translateWithText } from "../timeline/evidence";

/**
 * "Let my AI app read this course's materials" (docs/ARCHITECTURE.md §3 rule 8). The switch
 * stores `course.ai_access`; `state` is the backend's effective verdict, where a "No AI" policy
 * wins: the switch then shows off and can't be changed, but its stored value is kept and applies
 * again once the policy changes. `state` leaves out that the course is hidden: the AI app doesn't
 * see a hidden course at all, whatever the switch says, so the texts say that instead.
 *
 * A folder sync can turn it off too, for files of other courses (`offFor`) the AI app may not
 * read: said here for as long as it is off for that reason.
 */
export function AiAccessSection({
  course,
  state,
  offFor = [],
}: {
  course: Course;
  state: AiMaterialsState;
  offFor?: string[];
}) {
  const { t, i18n } = useTranslation("course");
  const errorText = useApiErrorText();
  const mutation = useSetCourseAiAccess();
  const ids = { heading: useId(), switch: useId(), note: useId(), reason: useId() };
  const withheld = state === "withheld_by_policy";
  const courses = formatList(offFor, i18n.language);
  const reason = state === "turned_off" && offFor.length > 0;
  const { hidden } = course;
  const note = !hidden ? state : withheld ? "hiddenNoAi" : "hidden";

  async function toggle(allowed: boolean) {
    // aria-disabled (not disabled) keeps the switch focusable so its note can be read.
    if (withheld || mutation.isPending) return;
    try {
      await mutation.mutateAsync({ courseId: course.id, allowed });
      if (hidden) {
        toast.success(allowed ? t("aiAccess.nowOnHidden") : t("aiAccess.nowOffHidden"));
      } else {
        toast.success(allowed ? t("aiAccess.nowOn") : t("aiAccess.nowOff"));
      }
    } catch {
      // Shown inline below (mutation.error).
    }
  }

  return (
    <section aria-labelledby={ids.heading} className="pl-callout max-w-2xl space-y-3 p-4">
      <h2 id={ids.heading} className="font-heading text-base font-semibold tracking-tight">
        {t("aiAccess.title")}
      </h2>
      <div className="flex items-start justify-between gap-4">
        <Label htmlFor={ids.switch} className="leading-snug">
          {t("aiAccess.label")}
        </Label>
        <Switch
          id={ids.switch}
          checked={!withheld && course.ai_access}
          onCheckedChange={(checked) => void toggle(checked)}
          aria-disabled={withheld || undefined}
          aria-describedby={reason ? `${ids.reason} ${ids.note}` : ids.note}
          className="aria-disabled:cursor-not-allowed aria-disabled:opacity-50"
        />
      </div>
      {reason ? (
        <p id={ids.reason} className="text-sm">
          {translateWithText(t, "aiAccess.offFor", { product: brand.productName }, { courses })}
        </p>
      ) : null}
      <p id={ids.note} className="text-sm text-muted-foreground">
        {t(`aiAccess.note.${note}`)}
      </p>
      {mutation.error ? (
        <p role="alert" className="text-sm text-destructive">
          {errorText(mutation.error)}
        </p>
      ) : null}
    </section>
  );
}
