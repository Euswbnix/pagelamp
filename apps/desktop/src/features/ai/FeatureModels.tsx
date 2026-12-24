import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AI_FEATURES,
  type AiBackendStatus,
  type AiFeature,
  backendKey,
  cloudNoteRead,
  EFFORTS,
  type Effort,
  type FeatureRouting,
  keychainAsks,
  type ModelChoice,
  type ModelInfo,
  type ModelProviderRecord,
  mayListModels,
  ownNoteRead,
  providerOf,
} from "@/api/ai";
import { useBackendModels, useSetFeatureModel, useTestModel } from "@/api/ai-queries";
import { useKeychainWords } from "@/api/queries";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Spinner } from "@/components/ui/spinner";
import { useWeeklyNoteSettings } from "@/features/weekly-note/useWeeklyNote";
import { hasOwnNote } from "./BackendRow";
import { stateText } from "./lib/backend";
import { useAiErrorText } from "./useAiErrorText";

const NONE = "none";

interface Option {
  status: AiBackendStatus;
  /**
   * `waiting`: not asked for its models until its note is accepted. `keychain`: not until the
   * student says so, because the keychain will ask them for the key.
   */
  list: "waiting" | "keychain" | "loading" | "done";
  models: ModelInfo[];
}

/** `<backend key>|<model>`: backend keys never contain "|", so the first one splits. */
function optionValue(backendKeyValue: string, model: string): string {
  return `${backendKeyValue}|${model}`;
}

/**
 * "Which model does what": a model and an effort per feature, and a Test button (a tiny real
 * call). Only backends that are set up are offered; each model shows where it runs and whether
 * it has a price. A list comes from the provider, so one whose note isn't accepted yet isn't
 * asked: its group says when its models appear. Test waits too, until the backend is ready.
 */
export function FeatureModels({
  backends,
  providers,
  features,
}: {
  backends: AiBackendStatus[];
  providers: ModelProviderRecord[];
  features: FeatureRouting[];
}) {
  const { t } = useTranslation("ai");
  const errorText = useAiErrorText();
  const headingId = useId();
  const usable = backends.filter((b) => b.state === "ready" || b.state === "needs_disclosure");
  const keychainWords = useKeychainWords();
  // Opening this page brings up no question for the keychain's password: that takes a click.
  const [wanted, setWanted] = useState<ReadonlySet<string>>(new Set());
  const byItself = (b: AiBackendStatus) => !keychainAsks(b) || wanted.has(backendKey(b.backend));
  const asked = usable.filter((b) => mayListModels(b) && byItself(b));
  const held = usable.filter((b) => mayListModels(b) && !byItself(b));
  const lists = useBackendModels(asked.map((b) => b.backend));
  const options: Option[] = usable.map((status) => {
    const list = lists[asked.indexOf(status)];
    return {
      status,
      list: held.includes(status)
        ? "keychain"
        : !list
          ? "waiting"
          : list.isPending
            ? "loading"
            : "done",
      models: list?.data ?? [],
    };
  });
  // For screen readers: the lists say it too, but in an option that can't be reached with the
  // arrow keys, so the models there would pass for all of them.
  const toCome = options
    .filter((o) => o.list === "waiting")
    .map((o) => t("features.modelsAfterNote", { name: o.status.label }));
  for (const status of held) {
    toCome.push(t("features.modelsAsk", { name: status.label, ...keychainWords }));
  }
  if (options.some((o) => o.list === "loading")) toCome.push(t("features.modelsLoading"));
  const toComeId = useId();

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <div className="space-y-1">
        <h3 id={headingId} className="font-medium">
          {t("features.title")}
        </h3>
        <p className="text-sm text-muted-foreground">{t("features.hint")}</p>
      </div>
      {usable.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("features.turnOnFirst")}</p>
      ) : (
        <>
          <ul className="divide-y border-y">
            {AI_FEATURES.map((feature) => (
              <FeatureRow
                key={feature}
                feature={feature}
                choice={features.find((f) => f.feature === feature)?.choice ?? null}
                options={options}
                backends={backends}
                providers={providers}
                describedBy={toCome.length > 0 ? toComeId : undefined}
              />
            ))}
          </ul>
          {toCome.length > 0 ? (
            <p id={toComeId} className="sr-only">
              {toCome.join(" ")}
            </p>
          ) : null}
          {held.map((status) => (
            <div
              key={backendKey(status.backend)}
              className="flex flex-wrap items-center gap-x-3 gap-y-2"
            >
              <p className="min-w-0 flex-1 text-sm text-muted-foreground">
                {t("features.modelsAsk", { name: status.label, ...keychainWords })}
              </p>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => setWanted((keys) => new Set([...keys, backendKey(status.backend)]))}
                aria-label={t("features.showModelsOf", { name: status.label })}
              >
                {t("features.showModels")}
              </Button>
            </div>
          ))}
          {asked.map((status, i) => {
            const list = lists[i];
            return list?.isError ? (
              <p key={backendKey(status.backend)} role="alert" className="text-sm text-destructive">
                {t("features.modelsFailed", { name: status.label })} {errorText(list.error)}
              </p>
            ) : null;
          })}
        </>
      )}
    </section>
  );
}

function FeatureRow({
  feature,
  choice,
  options,
  backends,
  providers,
  describedBy,
}: {
  feature: AiFeature;
  choice: ModelChoice | null;
  options: Option[];
  /** All of them, also those that offer no model now. */
  backends: AiBackendStatus[];
  providers: ModelProviderRecord[];
  describedBy?: string;
}) {
  const { t } = useTranslation("ai");
  const keychainWords = useKeychainWords();
  const setModel = useSetFeatureModel();
  const test = useTestModel();
  const errorText = useAiErrorText();
  const name = t(`features.name.${feature}`);
  const resultId = useId();
  const nameId = useId();
  const heldId = useId();
  const mondayId = useId();
  // Monday's note is the one run that no click starts, so it is said where its model is picked,
  // while it is on (not of a plan's model, which never writes it).
  const note = useWeeklyNoteSettings().data;
  const onMondays =
    feature === "weekly_note" &&
    note?.prepare_on_monday === true &&
    (note.prepare_on_monday_allowed || !choice);

  const value = choice ? optionValue(backendKey(choice.backend), choice.model) : NONE;
  const chosen = choice
    ? options.find((o) => backendKey(o.status.backend) === backendKey(choice.backend))
    : undefined;
  const info = chosen?.models.find((m) => m.id === choice?.model) ?? null;
  // A test contacts the provider, so it waits until the backend is ready: its note accepted, its
  // key there. The state says it for this model as long as there is only one feature: with more,
  // it can be another feature's model that waits. (One that isn't listed has no state: the facade
  // refuses its test and contacts no one.)
  const backend = choice
    ? backends.find((b) => backendKey(b.backend) === backendKey(choice.backend))
    : undefined;
  const held = !!backend && backend.state !== "ready";

  function save(next: ModelChoice | null) {
    test.reset();
    setModel.mutate({ feature, choice: next });
  }

  function onModelChange(next: string) {
    if (next === NONE) return save(null);
    for (const option of options) {
      const prefix = `${backendKey(option.status.backend)}|`;
      if (next.startsWith(prefix)) {
        return save({
          backend: option.status.backend,
          model: next.slice(prefix.length),
          effort: choice?.effort ?? "lowest",
        });
      }
    }
  }

  const notes: string[] = [];
  if (info && choice) {
    if (!info.price_known && chosen?.status.kind === "api_key") {
      notes.push(t("features.noPriceNote", { model: choice.model }));
    }
    if (info.reasoning_always_on) notes.push(t("features.thinkingNote", { model: choice.model }));
    if (info.runs_in_cloud) {
      notes.push(t("features.cloudNote", { model: choice.model }));
    }
  }

  return (
    <li className="space-y-2 py-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <span id={nameId} className="min-w-40 flex-1 text-sm font-medium">
          {name}
        </span>
        <Select value={value} onValueChange={onModelChange}>
          <SelectTrigger
            className="w-64"
            aria-label={t("features.model", { feature: name })}
            aria-describedby={
              [describedBy, onMondays ? mondayId : null].filter(Boolean).join(" ") || undefined
            }
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={NONE}>{t("features.notSet")}</SelectItem>
            {options.map((option) => (
              <SelectGroup key={backendKey(option.status.backend)}>
                <SelectLabel>
                  {option.status.state === "ready"
                    ? option.status.label
                    : `${option.status.label} · ${stateText(option.status, t)}`}
                </SelectLabel>
                {/* Keep the saved choice selectable while its model list loads. */}
                {withChosen(option, choice).map((model) => (
                  <SelectItem
                    key={model.id}
                    value={optionValue(backendKey(option.status.backend), model.id)}
                  >
                    {model.id}
                    <ModelBadges model={model} status={option.status} feature={feature} />
                  </SelectItem>
                ))}
                {option.list === "done" ? null : (
                  // What to wait for, not a choice: readable, though it can't be picked.
                  <SelectItem
                    value={optionValue(option.list, backendKey(option.status.backend))}
                    disabled
                    className="max-w-80 text-muted-foreground data-disabled:opacity-100"
                  >
                    {option.list === "waiting"
                      ? t("features.modelsAfterNote", { name: option.status.label })
                      : option.list === "keychain"
                        ? t("features.modelsAsk", { name: option.status.label, ...keychainWords })
                        : t("features.modelsLoading")}
                  </SelectItem>
                )}
              </SelectGroup>
            ))}
          </SelectContent>
        </Select>
        <Select
          value={choice?.effort ?? "lowest"}
          onValueChange={(effort) => choice && save({ ...choice, effort: effort as Effort })}
          disabled={!choice}
        >
          <SelectTrigger className="w-32" aria-label={t("features.effort", { feature: name })}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {EFFORTS.map((effort) => (
              <SelectItem key={effort} value={effort}>
                {t(`features.effortName.${effort}`)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={!choice}
          // aria-disabled (not disabled) keeps it focusable, so the reason can be read.
          aria-disabled={held || undefined}
          aria-describedby={held ? `${nameId} ${heldId} ${resultId}` : `${nameId} ${resultId}`}
          className="aria-disabled:opacity-50"
          onClick={() => {
            if (choice && !held) test.mutate({ backend: choice.backend, model: choice.model });
          }}
        >
          {test.isPending ? <Spinner aria-hidden /> : null}
          {test.isPending ? t("features.testing") : t("features.test")}
        </Button>
      </div>
      {onMondays ? (
        <p id={mondayId} className="text-sm text-muted-foreground">
          {t("features.alsoOnMondays")}
        </p>
      ) : null}
      {held ? (
        <p id={heldId} className="text-sm text-muted-foreground">
          {t(`features.${testWaitsFor(backend, providerOf({ providers }, backend))}`, {
            name: backend.label,
          })}
        </p>
      ) : null}
      {notes.map((note) => (
        <p key={note} className="text-sm text-muted-foreground">
          {note}
        </p>
      ))}
      <p id={resultId} aria-live="polite" className="text-sm">
        {test.isSuccess && test.data.ok ? (
          <span className="text-muted-foreground">
            {t("features.testOk", { seconds: ((test.data.latency_ms ?? 0) / 1000).toFixed(1) })}
          </span>
        ) : null}
        {test.isError ? <span className="text-destructive">{errorText(test.error)}</span> : null}
        {test.isSuccess && !test.data.ok && test.data.error ? (
          <span className="text-destructive">{t(`modelError.${test.data.error}`)}</span>
        ) : null}
        {setModel.isError ? (
          <span className="text-destructive">{errorText(setModel.error)}</span>
        ) : null}
      </p>
    </li>
  );
}

/**
 * What to do before the chosen model can be tested. A server here may have two notes, and which
 * of them the model needs is known only once one is accepted: it is the other. Until then, both
 * are named. (A custom server here has only the one about its cloud models.)
 */
function testWaitsFor(status: AiBackendStatus, provider: ModelProviderRecord | null) {
  if (status.state !== "needs_disclosure") return "testAfterSetup";
  if (!status.cloud_disclosure) return "testAfterNote";
  if (!hasOwnNote(provider) || ownNoteRead(status)) return "testAfterCloudNote";
  return cloudNoteRead(status) ? "testAfterNote" : "testAfterOneNote";
}

/** The backend's models, plus the saved choice if the list doesn't have it (yet). */
function withChosen(option: Option, choice: ModelChoice | null): ModelInfo[] {
  if (
    !choice ||
    backendKey(choice.backend) !== backendKey(option.status.backend) ||
    option.models.some((m) => m.id === choice.model)
  ) {
    return option.models;
  }
  return [
    ...option.models,
    {
      id: choice.model,
      on_device: option.status.kind === "local",
      runs_in_cloud: false,
      price_known: true,
      reasoning_always_on: false,
      suggested_for: [],
    },
  ];
}

function ModelBadges({
  model,
  status,
  feature,
}: {
  model: ModelInfo;
  status: AiBackendStatus;
  feature: AiFeature;
}) {
  const { t } = useTranslation("ai");
  const badges: string[] = [];
  if (model.runs_in_cloud) badges.push(t("features.badge.cloud"));
  else if (model.on_device) badges.push(t("features.badge.onDevice"));
  if (status.kind === "api_key" && !model.price_known) badges.push(t("features.badge.noPrice"));
  if (model.suggested_for.includes(feature)) badges.push(t("features.badge.suggested"));
  if (badges.length === 0) return null;
  return <span className="text-xs text-muted-foreground">({badges.join(", ")})</span>;
}
