import { type ReactNode, useEffect, useId, useRef } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import {
  type AiBackendStatus,
  type AiFeature,
  type AiStatus,
  backendKey,
  type EstimateRequest,
  type MaterialSharing,
  type ModelChoice,
} from "@/api/ai";
import { useAiStatus, useCostEstimate, useSetCourseMaterialSharing } from "@/api/ai-queries";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { SHARING_ANSWERS } from "@/features/course/policy/MaterialSharingSection";
import { hostOf } from "@/lib/url";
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
  request,
  onClose,
  onAnswered,
  returnFocus,
}: {
  question: SharingQuestionOf;
  /** What is to be run: its estimate says what the course waits for. */
  request: EstimateRequest;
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
      <Question question={question} request={request} onClose={onClose} onAnswered={onAnswered} />
    </DisclosureShell>
  );
}

function Question({
  question: { courseId, courseName, materials },
  request,
  onClose,
  onAnswered,
}: {
  question: SharingQuestionOf;
  request: EstimateRequest;
  onClose: () => void;
  onAnswered: () => void;
}) {
  const { t } = useTranslation("ai");
  const { t: tc } = useTranslation("common");
  const save = useSetCourseMaterialSharing();
  const errorText = useAiErrorText();
  const soFar = useAnswerSoFar(request, courseId);
  const ids = { answers: useId(), scope: useId(), option: useId() };
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function answer(value: (typeof SHARING_ANSWERS)[number]) {
    if (save.isPending) return;
    try {
      // Resolves once the estimate was asked again.
      await save.mutateAsync({ courseId, answer: value });
    } catch (error) {
      // Shown below (save.error), unless the sheet was closed meanwhile.
      if (!mounted.current) {
        toast.error(t("sharing.ask.notSaved", { course: courseName }), {
          description: errorText(error),
        });
      }
      return;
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
          <WhoGetsIt feature={request.feature} />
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
            {soFar
              ? t("sharing.ask.answerSoFar", { answer: t(`sharing.option.${soFar}`) })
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
        <div className="flex items-center justify-end gap-3">
          {/* Always there, so the change of it is announced. */}
          <p role="status" className="mr-auto text-muted-foreground">
            {save.isPending ? t("sharing.ask.saving") : ""}
          </p>
          {/* The answer picked is saved all the same once it is on its way. */}
          <Button type="button" variant="ghost" size="sm" onClick={onClose}>
            {save.isPending ? tc("actions.close") : t("sharing.ask.later")}
          </Button>
        </div>
      </div>
    </>
  );
}

/** The answer the course has now, when there is one that still holds the run. */
function useAnswerSoFar(
  request: EstimateRequest,
  courseId: string,
): Exclude<MaterialSharing, "unanswered" | "allowed"> | null {
  const estimate = useCostEstimate(request).data;
  const reason =
    estimate?.held.find((h) => h.course_id === courseId)?.reason ?? estimate?.would_block;
  if (reason === "material_sharing_not_sure") return "not_sure";
  if (reason === "material_sharing_not_allowed") return "not_allowed";
  return null;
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
  const service = serviceName(backend, status, choice);
  const sends = t("sharing.ask.send", { service, model });
  return backend.kind === "local" ? (
    <>
      {sends} {t("sharing.ask.viaLocal", { service: backend.label })}
    </>
  ) : (
    sends
  );
}

/**
 * The provider's name, with the address it is reached at where the name doesn't say whose server
 * that is: one the student typed in, or Ollama or LM Studio on another computer.
 */
function serviceName(
  backend: AiBackendStatus,
  status: AiStatus | undefined,
  { backend: chosen }: ModelChoice,
): string {
  const provider =
    chosen.kind === "provider"
      ? status?.providers.find((p) => p.provider_id === chosen.provider_id)
      : undefined;
  if (!provider) return backend.label;
  const { preset, on_device, base_url } = provider;
  const elsewhere = (preset === "ollama" || preset === "lm_studio") && !on_device;
  const host = preset === "custom" || elsewhere ? hostOf(base_url) : null;
  return host ? `${backend.label} (${host})` : backend.label;
}
