import { type ReactNode, useId } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { type AiFeature, type AwaitsSharingAnswer, backendKey } from "@/api/ai";
import { useAiStatus, useSetCourseMaterialSharing } from "@/api/ai-queries";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { SHARING_ANSWERS } from "@/features/course/policy/MaterialSharingSection";
import { DisclosureShell } from "./DisclosureDialog";
import { useAiErrorText } from "./useAiErrorText";

/** The course a run is held for until the student answers, and what the run would send of it. */
export interface SharingQuestionOf {
  courseId: string;
  courseName: string;
  /** The materials whose text would go (the feature's own list, kept up to date by itself). */
  materials: ReactNode;
}

/**
 * Question (b), asked where a cloud run is started (design §4.1, D37): which course, who would
 * get the text, which materials, and the three answers. The answer is saved for this course and
 * starts nothing; closing the sheet saves nothing. The three answers look alike and none is
 * chosen beforehand: PageLamp doesn't know the course's rules, so it doesn't lean.
 */
export function SharingQuestionDialog({
  question,
  feature,
  reason,
  onClose,
  onAnswered,
  returnFocus,
}: {
  question: SharingQuestionOf;
  feature: AiFeature;
  /** Why the run is held: not answered yet, or "not sure". */
  reason: AwaitsSharingAnswer;
  onClose: () => void;
  /** Once the answer is saved, whether or not the sheet is still open. */
  onAnswered: () => void;
  returnFocus: () => HTMLElement | null;
}) {
  return (
    <DisclosureShell
      open
      onOpenChange={(open) => !open && onClose()}
      returnFocus={returnFocus}
      className="flex max-h-[85vh] flex-col sm:max-w-xl"
    >
      <Question
        question={question}
        feature={feature}
        reason={reason}
        onClose={onClose}
        onAnswered={onAnswered}
      />
    </DisclosureShell>
  );
}

function Question({
  question: { courseId, courseName, materials },
  feature,
  reason,
  onClose,
  onAnswered,
}: {
  question: SharingQuestionOf;
  feature: AiFeature;
  reason: AwaitsSharingAnswer;
  onClose: () => void;
  onAnswered: () => void;
}) {
  const { t } = useTranslation("ai");
  const save = useSetCourseMaterialSharing();
  const errorText = useAiErrorText();
  const ids = { answers: useId(), scope: useId(), option: useId() };

  async function answer(value: (typeof SHARING_ANSWERS)[number]) {
    if (save.isPending) return;
    try {
      // Resolves once the estimate was asked again.
      await save.mutateAsync({ courseId, answer: value });
    } catch {
      return; // Shown below (save.error).
    }
    toast.success(t(value === "allowed" ? "sharing.ask.savedAllowed" : "sharing.saved"));
    onAnswered();
    onClose();
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle className="pr-8 leading-snug">
          {t("sharing.ask.title", { course: courseName })}
        </DialogTitle>
        <DialogDescription>
          <WhoGetsIt feature={feature} />
        </DialogDescription>
      </DialogHeader>

      {/* Only this scrolls: the three answers stay in view together, none before the others. */}
      <div className="-mx-4 min-h-0 space-y-4 overflow-y-auto px-4">
        <p>{t("sharing.ask.rules")}</p>
        {materials}
      </div>

      <div className="-mx-4 -mb-4 space-y-3 rounded-b-dialog border-t bg-muted/50 p-4">
        <div>
          <h3 id={ids.answers} className="font-medium">
            {reason === "material_sharing_not_sure"
              ? t("sharing.ask.answerSoFar", { answer: t("sharing.option.not_sure") })
              : t("sharing.ask.answer")}
          </h3>
          <p id={ids.scope} className="text-muted-foreground">
            {t("sharing.ask.scope")}
          </p>
        </div>
        {/* biome-ignore lint/a11y/useSemanticElements: three buttons, not fields of a form */}
        <div
          role="group"
          aria-labelledby={ids.answers}
          aria-describedby={ids.scope}
          className="grid gap-2 sm:grid-cols-3"
        >
          {SHARING_ANSWERS.map((value) => {
            const id = `${ids.option}-${value}`;
            return (
              <Button
                key={value}
                type="button"
                variant="outline"
                aria-labelledby={id}
                aria-describedby={`${id}-hint`}
                aria-disabled={save.isPending || undefined}
                className="h-full flex-col items-start justify-start gap-1 px-3 py-2 text-left whitespace-normal aria-disabled:opacity-50"
                onClick={() => void answer(value)}
              >
                <span id={id}>{t(`sharing.option.${value}`)}</span>
                <span id={`${id}-hint`} className="text-xs font-normal text-muted-foreground">
                  {t(`sharing.ask.hint.${value}`)}
                </span>
              </Button>
            );
          })}
        </div>
        {save.error ? (
          <p role="alert" className="text-destructive">
            {errorText(save.error)}
          </p>
        ) : null}
        <div className="flex justify-end">
          <Button type="button" variant="ghost" size="sm" onClick={onClose}>
            {t("sharing.ask.later")}
          </Button>
        </div>
      </div>
    </>
  );
}

/** Who would get the text: the model chosen for the feature, and whose service it is. */
function WhoGetsIt({ feature }: { feature: AiFeature }) {
  const { t } = useTranslation("ai");
  const status = useAiStatus().data;
  const choice = status?.features.find((f) => f.feature === feature)?.choice ?? null;
  const backend = choice
    ? status?.backends.find((b) => backendKey(b.backend) === backendKey(choice.backend))
    : undefined;
  // Not read yet, or it failed: said without a name rather than not at all.
  if (!choice || !backend) return t("sharing.ask.sendUnnamed");
  const { model } = choice;
  if (backend.kind === "codex") {
    return t("sharing.ask.sendCodex", { service: backend.disclosure.recipient.name, model });
  }
  const sends = t("sharing.ask.send", { service: backend.label, model });
  return backend.kind === "local" ? (
    <>
      {sends} {t("sharing.ask.viaLocal", { service: backend.label })}
    </>
  ) : (
    sends
  );
}
