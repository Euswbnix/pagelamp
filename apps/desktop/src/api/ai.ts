// The AI contract (v0.3 M1; design §3.4, §3.5, §3.8). The shapes come from generated.ts (the
// facade's JSON Schema, `pnpm gen:types`); this file re-exports them with the lists and helpers
// the screens need. A few gaps the backend hasn't closed yet are marked PROVISIONAL.

import type {
  AiBackendStatus,
  AiFeature,
  AiStatus,
  BackendRef,
  BlockReason,
  Course,
  DisclosureFacts,
  Effort,
  MaterialSharing,
  ModelErrorKind,
  ModelProviderRecord,
} from "./generated";

export type {
  // Mode A: the ChatGPT plan through official Codex (M2; design §2.3).
  AdminVisibility,
  AiBackendStatus,
  AiFeature,
  AiStatus,
  BackendKind,
  BackendProblem,
  BackendRef,
  BackendState,
  BlockReason,
  BudgetStatus,
  ChatGptPlanType,
  CodexLogin,
  CodexLoginMethod,
  CodexLoginState,
  CodexOutdatedAction,
  CodexRuntime,
  CodexRuntimeState,
  CodexSource,
  CodexStatus,
  CostBasis,
  CostEstimate,
  CostKind,
  DisclosureFacts,
  Effort,
  EstimateRequest,
  FeatureRouting,
  GenEvent,
  GenerationMeta,
  GenNoticeCode,
  GenStage,
  HeldCourse,
  LocalServer,
  LocalServerKind,
  LoginEvent,
  MaterialSharing,
  ModeAUsage,
  ModelChoice,
  ModelErrorKind,
  ModelInfo,
  ModelProviderRecord,
  ProbeReport,
  ProviderPreset,
  ProviderWire,
  Recipient,
  RemoveAiDataReport,
  RetentionFact,
  RuntimeEvent,
  SentData,
  StructuredOutputTier,
  SystemCodex,
  TokenUsage,
  TrainingFact,
  UsageRow,
  UsageSummary,
} from "./generated";

/**
 * A model's note where it runs (`modelDisclosure`), and whether its version is acknowledged: the
 * facade's pair, as it comes.
 */
export type ModelDisclosure = [facts: DisclosureFacts, acknowledged: boolean];

// ----- lists in display order (typed against the generated unions) ------------------------------

/**
 * The features this build runs a model for: the facade's `AI_FEATURES`, which `ai_status` goes by
 * too. `AiFeature` also has those still to come: one joins both lists with the code that runs it,
 * and the AI texts then name it (features/ai/aiTexts.test.ts checks all of it).
 */
export const AI_FEATURES: readonly AiFeature[] = [
  "study_plan",
  "weekly_explanation",
  "weekly_note",
  "course_calendar",
];

export const EFFORTS: readonly Effort[] = ["lowest", "low", "medium", "high"];

export const MATERIAL_SHARING: readonly MaterialSharing[] = [
  "unanswered",
  "allowed",
  "not_sure",
  "not_allowed",
];

/** Every BlockReason, as a Record so a code added in Rust fails to compile until listed. */
const BLOCK_REASON_SET: Record<BlockReason, true> = {
  course_policy_prohibited: true,
  course_ai_turned_off: true,
  course_hidden: true,
  no_readable_materials: true,
  material_sharing_unanswered: true,
  material_sharing_not_sure: true,
  material_sharing_not_allowed: true,
  source_choices_unreadable: true,
  coding_plan_key: true,
  disclosure_not_acknowledged: true,
  no_model_chosen: true,
  budget_reached: true,
  price_unknown_not_acknowledged: true,
  weekly_run_cap_reached: true,
  backend_disabled_in_this_build: true,
  nothing_to_write: true,
  no_course_to_plan: true,
  keychain_asks: true,
};
export const BLOCK_REASONS = Object.keys(BLOCK_REASON_SET) as BlockReason[];

/** Every ModelErrorKind, as a Record for the same reason. */
const MODEL_ERROR_SET: Record<ModelErrorKind, true> = {
  not_signed_in: true,
  auth_rejected: true,
  key_needs_workspace: true,
  billing_or_quota: true,
  usage_limit: true,
  rate_limited: true,
  overloaded: true,
  invalid_request: true,
  model_not_found: true,
  context_too_long: true,
  refused: true,
  content_filtered: true,
  cut_off: true,
  network: true,
  timeout: true,
  bad_output: true,
  runtime_missing: true,
  runtime_verify_failed: true,
  runtime_outdated: true,
  unsupported: true,
};
export const MODEL_ERROR_KINDS = Object.keys(MODEL_ERROR_SET) as ModelErrorKind[];

// ----- PROVISIONAL gaps ------------------------------------------------------------------------

/** PROVISIONAL: `material_sharing` joins `ai_policy` on the course types with schema v4. */
export type CourseWithSharing = Course & { material_sharing?: MaterialSharing | null };

export function materialSharing(course: Course): MaterialSharing {
  return (course as CourseWithSharing).material_sharing ?? "unanswered";
}

/**
 * The reasons that only wait for question (b) (Rust's `awaits_sharing_answer`): the student can
 * lift them by answering, so a screen asks instead of refusing.
 */
export type AwaitsSharingAnswer = Extract<
  BlockReason,
  "material_sharing_unanswered" | "material_sharing_not_sure"
>;

export function awaitsSharingAnswer(
  reason: BlockReason | null | undefined,
): reason is AwaitsSharingAnswer {
  return reason === "material_sharing_unanswered" || reason === "material_sharing_not_sure";
}

// ----- helpers ------------------------------------------------------------------------------------

/** Same backend? (BackendRef is a tagged union, so compare by value.) */
export function sameBackend(a: BackendRef, b: BackendRef): boolean {
  return backendKey(a) === backendKey(b);
}

/** A stable string for a backend: a React key, a Map key, a query key part. */
export function backendKey(backend: BackendRef): string {
  return backend.kind === "provider" ? `provider:${backend.provider_id}` : backend.kind;
}

/** The provider record behind an API-key or local backend (`ai_status` lists them apart). */
export function providerOf(
  status: Pick<AiStatus, "providers">,
  backend: Pick<AiBackendStatus, "backend">,
): ModelProviderRecord | null {
  const ref = backend.backend;
  if (ref.kind !== "provider") return null;
  return status.providers.find((p) => p.provider_id === ref.provider_id) ?? null;
}

/** The backend's own note is accepted, as it is now. */
export function ownNoteRead(status: AiBackendStatus): boolean {
  return status.disclosure_acknowledged === status.disclosure.version;
}

/** The note about the cloud models of a server here is accepted, as it is now. */
export function cloudNoteRead(status: AiBackendStatus): boolean {
  const cloud = status.cloud_disclosure;
  return !!cloud && status.cloud_disclosure_acknowledged === cloud.version;
}

/** The keychain asks the student before it gives out the backend's key (macOS). */
export function keychainAsks(status: AiBackendStatus): boolean {
  return status.problems.includes("keychain_asks");
}

/**
 * Whether the backend's note lets the app ask it for its models by itself, which contacts the
 * provider: only once it is accepted. A server here has two notes; with one accepted, it may wait
 * for the other (the one of the model chosen), and another model can be chosen meanwhile.
 * (Where reading the key brings up the keychain's question, `keychainAsks`, a click comes first.)
 */
export function mayListModels(status: AiBackendStatus): boolean {
  return (
    status.state === "ready" ||
    (status.state === "needs_disclosure" && (ownNoteRead(status) || cloudNoteRead(status)))
  );
}
