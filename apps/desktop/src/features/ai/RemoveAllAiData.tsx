import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useAiStatus, useCodexStatus, useRemoveAllAiData } from "@/api/ai-queries";
import { toApiError } from "@/api/errors";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { TechnicalDetails } from "@/features/sources/TechnicalDetails";
import { useAiErrorText } from "./useAiErrorText";

/**
 * "Remove all AI data" (design §8 "Your controls"): keys, choices, ledger, generated content.
 * The dialog names the ChatGPT sign-out only when there is one to undo: while the ChatGPT plan
 * isn't offered, no copy mentions it.
 */
export function RemoveAllAiData() {
  const { t } = useTranslation("ai");
  const { t: tc } = useTranslation();
  const remove = useRemoveAllAiData();
  const codex = useCodexStatus();
  const signedInToChatGpt = codex.data !== undefined && codex.data.login.state !== "signed_out";
  // Where the plan is offered, Codex may be what is in use. Its sign-in can't rule that out: it
  // may read as signed out just because Codex is busy (signing in from the CLI, say).
  const offered = useAiStatus().data?.chatgpt_plan_offered ?? false;
  const errorText = useAiErrorText();
  const [open, setOpen] = useState(false);

  async function confirm() {
    try {
      await remove.mutateAsync();
      toast.success(t("removeAll.done"));
      setOpen(false);
    } catch {
      // Shown in the dialog (remove.error).
    }
  }

  return (
    <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2 border-t pt-4">
      <p className="min-w-0 flex-1 basis-64 text-sm text-muted-foreground">{t("removeAll.hint")}</p>
      <AlertDialog open={open} onOpenChange={setOpen}>
        <Button
          type="button"
          variant="destructive"
          onClick={() => {
            // A new try: an earlier one's error isn't this one's.
            remove.reset();
            setOpen(true);
          }}
        >
          {t("removeAll.button")}
        </Button>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("removeAll.title")}</AlertDialogTitle>
            <AlertDialogDescription>
              {signedInToChatGpt ? t("removeAll.bodyCodex") : t("removeAll.body")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {remove.error ? (
            <div className="space-y-1">
              <p role="alert" className="text-sm text-destructive">
                {/* Busy here is something still in use (a provider added meanwhile, Codex
                    running), not a sync: said as such. */}
                {toApiError(remove.error).kind === "busy"
                  ? offered || signedInToChatGpt
                    ? t("removeAll.busyCodex")
                    : t("removeAll.busy")
                  : errorText(remove.error)}
              </p>
              {/* What was removed and what stayed (a key the keychain kept), as the app said. */}
              <TechnicalDetails
                lines={[toApiError(remove.error).message]}
                subject={t("removeAll.button")}
              />
            </div>
          ) : null}
          <AlertDialogFooter>
            <AlertDialogCancel>{tc("actions.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={(event) => {
                event.preventDefault();
                void confirm();
              }}
            >
              {t("removeAll.confirm")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
