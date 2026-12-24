import { useId } from "react";
import { useTranslation } from "react-i18next";
import { backendKey, keychainAsks } from "@/api/ai";
import { useAiStatus, useCostEstimate, useModels } from "@/api/ai-queries";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { estimateAmount } from "@/features/ai/lib/money";
import { SettingsSection } from "@/features/settings/SettingsSection";
import { useSetPrepareOnMonday, useWeeklyNoteSettings } from "./useWeeklyNote";

/**
 * Settings → Weekly note (design §5.3): "Prepare my weekly note when I open PageLamp on Monday",
 * only where the note's model allows it (the student's own API key or a model on this computer,
 * never a subscription plan: decision D27; the facade decides). What it costs is said before it's
 * turned on. Turned on and no longer allowed, it stays, paused, so it can be turned off.
 */
export function WeeklyNoteSettingsSection() {
  const { t } = useTranslation("weeklyNote");
  const settings = useWeeklyNoteSettings();
  const save = useSetPrepareOnMonday();
  const id = useId();
  const hintId = useId();
  const whenId = useId();
  if (!settings.data) return null;
  const { prepare_on_monday: on, prepare_on_monday_allowed: allowed } = settings.data;
  if (!on && !allowed) return null;

  return (
    <SettingsSection title={t("settings.title")}>
      <div className="flex items-start gap-3">
        <Switch
          id={id}
          checked={on}
          aria-describedby={allowed ? `${whenId} ${hintId}` : hintId}
          onCheckedChange={(next) => save.mutate(next)}
        />
        <div className="min-w-0 flex-1 space-y-0.5">
          <Label htmlFor={id}>{t("settings.prepare")}</Label>
          {allowed ? (
            // The one model run that no click starts: said here, before it is turned on.
            <p id={whenId} className="text-xs text-muted-foreground">
              {t("settings.when")}
            </p>
          ) : null}
          <p id={hintId} className="text-xs text-muted-foreground">
            {allowed ? <CostLine /> : t("settings.paused")}
          </p>
        </div>
      </div>
      {save.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {t("settings.saveFailed")}
        </p>
      ) : null}
    </SettingsSection>
  );
}

/**
 * The note's model, and what each Monday's note costs, or that it runs on this computer: where
 * the model runs, not the server's kind. A server here may run a model in the cloud (an Ollama
 * cloud model, any model of a custom server), so its models say so by their own facts; a model
 * its list doesn't have counts as the cloud, as a run counts it (except with a server that never
 * uses the cloud: LM Studio has no note about it). Without the list, the estimate's "free" says it.
 * A week with nothing to write about has no estimate: without the list, nothing is said then. A
 * model without a price never counts toward the budget: in such a week only its own facts say
 * whether it has one.
 */
function CostLine() {
  const { t, i18n } = useTranslation("weeklyNote");
  const { t: tai } = useTranslation("ai");
  const status = useAiStatus();
  const { data } = useCostEstimate({ feature: "weekly_note" });
  // The one from before the note had a model (it may stand until the new one comes) says nothing.
  const estimate = data?.would_block === "no_model_chosen" ? undefined : data;
  const choice = status.data?.features.find((f) => f.feature === "weekly_note")?.choice;
  const backend = choice
    ? status.data?.backends.find((b) => backendKey(b.backend) === backendKey(choice.backend))
    : undefined;
  const local = backend?.kind === "local";
  // A week with nothing to write about has no estimate: no amount, and nothing about the price.
  const weekEmpty = estimate?.would_block === "nothing_to_write";
  // (Not where reading the key for it brings up the keychain's question: nobody asked for one.)
  const mayAsk = !!backend && !keychainAsks(backend);
  const models = useModels(choice && mayAsk && (local || weekEmpty) ? choice.backend : null);
  if (!choice || !backend) return null;
  const names = { backend: backend.label, model: choice.model };
  const upper = estimate?.micro_usd_upper ?? null;
  const listed = models.data?.find((m) => sameModel(m.id, choice.model));
  if (local) {
    let here: boolean;
    if (listed) here = listed.on_device;
    else if (!backend.cloud_disclosure) here = true;
    // (The estimate may still be by an older list than this one.)
    else if (models.data) here = false;
    // The list may still say it: nothing for a moment, rather than the cloud and then not.
    else if (models.isPending || weekEmpty || !estimate) return null;
    else here = upper === 0;
    return t(here ? "settings.costLocal" : "settings.costCloudViaLocal", names);
  }
  if (weekEmpty) {
    if (!listed) return null;
    return t(listed.price_known ? "settings.costWeekEmpty" : "settings.costUnpriced", names);
  }
  if (upper === null) {
    return estimate ? t("settings.costUnpriced", names) : null;
  }
  const shown = estimateAmount(upper, i18n.language);
  const cost =
    shown.kind === "lessThan"
      ? tai("estimate.lessThan", { amount: shown.amount })
      : tai("estimate.upTo", { amount: shown.amount });
  return t("settings.costKey", { ...names, cost });
}

/** Ollama's "name" and "name:latest" are one model. */
function sameModel(listed: string, chosen: string): boolean {
  const base = (id: string) => id.replace(/:latest$/, "");
  return base(listed) === base(chosen);
}
