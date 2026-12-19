/**
 * Mock mode shows the screens that no release shows yet (AI_SETUP_ENABLED here, DATES_V2_UI,
 * CALENDAR_UI), so they can be built and tested. `?shipped` on a mock URL, or
 * VITE_PAGELAMP_SHIPPED=1, shows the mock as the release ships instead: screenshots for the owner
 * use it unless they show unreleased screens on purpose (scripts/shoot-lamplight.mjs).
 */
export function mockScreensEnabled(
  env: Record<string, unknown>,
  search: string = typeof location === "undefined" ? "" : location.search,
): boolean {
  if (env.VITE_API !== "mock") return false;
  return env.VITE_PAGELAMP_SHIPPED !== "1" && !new URLSearchParams(search).has("shipped");
}

/**
 * The AI screens: M1's setup (Settings → AI models and usage, question (b) on the course's policy
 * tab) and what M3 writes with it (Plan, the Explain tab, ticking plan items off, the output
 * language, onboarding's offer). Their commands are real (src-tauri); the screens stay behind this
 * switch, off in every release build, until the release that ships them.
 * VITE_PAGELAMP_AI_SETUP=1 turns them on in a real build for testing. Delete this switch in the
 * commit that ships them.
 */
export function aiSetupEnabled(env: Record<string, unknown>, search?: string): boolean {
  return mockScreensEnabled(env, search) || env.VITE_PAGELAMP_AI_SETUP === "1";
}

export const AI_SETUP_ENABLED = aiSetupEnabled(import.meta.env);
