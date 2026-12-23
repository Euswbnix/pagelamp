/**
 * Mock mode shows the screens that no release shows yet (AI_WRITING_ENABLED below), so they can
 * be built and tested. `?shipped` on a mock URL, or VITE_PAGELAMP_SHIPPED=1, shows the mock as the
 * release ships instead: screenshots for the owner use it unless they show unreleased screens on
 * purpose (scripts/shoot-lamplight.mjs).
 */
export function mockScreensEnabled(
  env: Record<string, unknown>,
  search: string = typeof location === "undefined" ? "" : location.search,
): boolean {
  if (env.VITE_API !== "mock") return false;
  return env.VITE_PAGELAMP_SHIPPED !== "1" && !new URLSearchParams(search).has("shipped");
}

/**
 * What a model writes for the student: study plans (the Plan page, "Plan with PageLamp…" and
 * ticking plan items off), the Explain tab, the weekly note, the settings only these use (output
 * language, weekly note), and onboarding's offer to set up a model for them. Setting up models, AI
 * usage, the sharing question and reading a syllabus with AI ship without a switch
 * (app/releaseScreens.test.tsx). Where they name what is hidden here, that part needs this switch
 * too: in Settings → AI models, the row of each such feature (AI_FEATURES in api/ai.ts), the
 * description and the hint; and in the AI disclosure, the weekly note for Mondays (AiDisclosure).
 * Off in every release build until the release that ships them; VITE_PAGELAMP_AI_WRITING=1 turns
 * them on in a real build for testing. Delete this switch in the commit that ships them, and the
 * wording for without it (common.json disclosure.*OnAsk, ai.json features.hintReading).
 */
export function aiWritingEnabled(env: Record<string, unknown>, search?: string): boolean {
  return mockScreensEnabled(env, search) || env.VITE_PAGELAMP_AI_WRITING === "1";
}

export const AI_WRITING_ENABLED = aiWritingEnabled(import.meta.env);
