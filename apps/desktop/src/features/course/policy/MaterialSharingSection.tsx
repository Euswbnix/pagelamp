import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { type MaterialSharing, materialSharing } from "@/api/ai";
import { useSetCourseMaterialSharing } from "@/api/ai-queries";
import type { AiMaterialsState, Course } from "@/api/types";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { useAiErrorText } from "@/features/ai/useAiErrorText";
import { describedBy } from "@/features/sources/add/AddErrorMessage";
import { useCloudReading, useCloudReadings } from "@/stores/cloudReadings";
import { useSharingAnswer } from "@/stores/sharingAnswer";

/** The answers a student can give; "unanswered" is only the starting state. */
export const SHARING_ANSWERS: readonly Exclude<MaterialSharing, "unanswered">[] = [
  "allowed",
  "not_sure",
  "not_allowed",
];

type Answer = (typeof SHARING_ANSWERS)[number];

function isAnswer(value: string): value is Answer {
  return (SHARING_ANSWERS as readonly string[]).includes(value);
}

type OffReason = "hidden" | Exclude<AiMaterialsState, "readable">;

/**
 * Why no model may read the course's materials, whatever the answer: every reason, since the
 * answer counts only once none is left. `aiMaterials` alone doesn't say so: "No AI" goes before
 * a switch that is off too, and it leaves out that the course is hidden.
 */
function offReasons(course: Course, aiMaterials: AiMaterialsState): OffReason[] {
  const reasons: OffReason[] = [];
  if (course.hidden) reasons.push("hidden");
  if (aiMaterials === "withheld_by_policy") reasons.push("withheld_by_policy");
  if (!course.ai_access) reasons.push("turned_off");
  return reasons;
}

/**
 * Arrow keys move through a radio group and select as they go, so the answer is saved once the
 * student settles on one, not on every option passed on the way.
 */
const SAVE_AFTER_MS = 600;

/**
 * Question (b) (design §4.1, D37): may this course's materials be shared with an AI service?
 * Separate from the AI-use rule above it. Only "allowed" lets material text go to a cloud service:
 * not answered and "not sure" hold it back like "not allowed", and leaving "allowed" stops a
 * reading that is sending it. The facade enforces it; this records the answer, and says what it
 * stops. Neutral styling throughout: an answer is never an error.
 *
 * While the course's own state keeps AI from its materials (`offReasons`), no model reads them,
 * one on this computer neither. That is said first, and no answer promises otherwise.
 */
export function MaterialSharingSection({
  course,
  aiMaterials,
}: {
  course: Course;
  aiMaterials: AiMaterialsState;
}) {
  const { t } = useTranslation("ai");
  const errorText = useAiErrorText();
  const save = useSetCourseMaterialSharing();
  const saved = materialSharing(course);
  const ids = {
    heading: useId(),
    question: useId(),
    options: useId(),
    note: useId(),
    off: useId(),
  };
  const [off, ...alsoOff] = offReasons(course, aiMaterials);

  const reading = useCloudReading(course.id);
  const readingText =
    reading === "running" && saved === "allowed"
      ? t("sharing.reading")
      : reading === "cut_short" && saved !== "allowed"
        ? t("sharing.readingStopped")
        : "";
  useEffect(() => () => useCloudReadings.getState().forget(course.id), [course.id]);

  // What the radios show: the saved answer, or the one about to be saved.
  const [answer, setAnswer] = useState<MaterialSharing>(saved);
  const pending = useRef<{ value: Answer; timer: ReturnType<typeof setTimeout> } | null>(null);
  // Why the last answer given here wasn't saved.
  const [failure, setFailure] = useState<unknown>(null);
  const [lastSaved, setLastSaved] = useState(saved);
  if (saved !== lastSaved) {
    // Saved here or elsewhere: show it unless the student is mid-choice.
    setLastSaved(saved);
    setFailure(null);
    if (!pending.current) setAnswer(saved);
  }
  const notSaved =
    saved === "unanswered"
      ? t("sharing.notSavedUnanswered")
      : t("sharing.notSaved", { answer: t(`sharing.option.${saved}`) });

  // The latest values for the timer and the unmount flush.
  const latest = useRef({ save, saved, courseId: course.id, notSaved, errorText, t });
  latest.current = { save, saved, courseId: course.id, notSaved, errorText, t };
  const mounted = useRef(false);

  function flush() {
    const next = pending.current;
    pending.current = null;
    if (!next) return;
    clearTimeout(next.timer);
    const { save, courseId, t } = latest.current;
    // Also an answer that is the saved one: another may be on its way to be saved.
    save
      .mutateAsync(
        { courseId, answer: next.value },
        {
          onSuccess: () => toast.success(t("sharing.saved")),
          // Back to the answer that holds, so the same one can be picked again.
          onError: (error) => {
            if (pending.current) return;
            setAnswer(latest.current.saved);
            setFailure(error);
          },
        },
      )
      .catch((error: unknown) => {
        const { notSaved, errorText } = latest.current;
        if (!mounted.current) toast.error(notSaved, { description: errorText(error) });
      });
    // It is being saved from here on (useSavingMaterialSharing).
    useSharingAnswer.getState().setChosen(false);
  }

  // Leaving the page mid-choice still saves the last answer. (Both tabs stay mounted, so going
  // to the other one doesn't: nothing starts there until the answer is saved.)
  // biome-ignore lint/correctness/useExhaustiveDependencies: flush reads refs only
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      flush();
    };
  }, []);

  function choose(value: string) {
    if (!isAnswer(value)) return;
    useCloudReadings.getState().forget(course.id);
    setAnswer(value);
    setFailure(null);
    if (pending.current) clearTimeout(pending.current.timer);
    pending.current = { value, timer: setTimeout(flush, SAVE_AFTER_MS) };
    useSharingAnswer.getState().setChosen(true);
  }

  return (
    <section aria-labelledby={ids.heading} className="pl-callout max-w-2xl space-y-3 p-4">
      <h2 id={ids.heading} className="font-heading text-base font-semibold tracking-tight">
        {t("sharing.title")}
      </h2>
      {off ? (
        <div id={ids.off} className="space-y-1 text-sm">
          {alsoOff.length === 0 ? (
            <p>{t(`sharing.off.${off}`)}</p>
          ) : (
            <>
              <p>{t("sharing.off.several")}</p>
              <ul className="list-disc space-y-1 pl-5">
                {[off, ...alsoOff].map((reason) => (
                  <li key={reason}>{t(`sharing.off.reason.${reason}`)}</li>
                ))}
              </ul>
            </>
          )}
        </div>
      ) : null}
      <div className="space-y-1">
        <p id={ids.question} className="text-sm font-medium">
          {t("sharing.question")}
        </p>
        <p className="text-sm text-muted-foreground">{t("sharing.hint")}</p>
        {/* Always on the page, so a change of it is announced. */}
        <p role="status" className={readingText ? "pt-1 text-sm" : "sr-only"}>
          {readingText}
        </p>
      </div>
      <RadioGroup
        aria-labelledby={ids.question}
        className="gap-0 divide-y"
        aria-describedby={describedBy(off && ids.off, answer === "unanswered" && ids.note)}
        value={answer === "unanswered" ? "" : answer}
        onValueChange={choose}
      >
        {SHARING_ANSWERS.map((option) => {
          const id = `${ids.options}-${option}`;
          return (
            <div
              key={option}
              className="relative flex items-start gap-3 rounded-row px-3 py-3 transition-colors hover:bg-muted has-data-checked:bg-ink/9"
            >
              <RadioGroupItem
                id={id}
                value={option}
                aria-describedby={`${id}-hint`}
                className="mt-0.5"
              />
              <div className="grid gap-1">
                <Label htmlFor={id} className="cursor-pointer after:absolute after:inset-0">
                  {t(`sharing.option.${option}`)}
                </Label>
                <p id={`${id}-hint`} className="text-sm text-muted-foreground">
                  {off && option !== "allowed"
                    ? t(`sharing.optionHintOff.${option}`)
                    : t(`sharing.optionHint.${option}`)}
                </p>
              </div>
            </div>
          );
        })}
      </RadioGroup>
      {answer === "unanswered" ? (
        <p id={ids.note} className="text-sm text-muted-foreground">
          {t("sharing.unanswered")}
        </p>
      ) : null}
      {failure ? (
        <div role="alert" className="text-sm">
          <p className="text-destructive">{notSaved}</p>
          <p className="text-muted-foreground">{errorText(failure)}</p>
        </div>
      ) : null}
    </section>
  );
}
