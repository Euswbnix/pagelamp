/**
 * Mock mode shows the screens that no release shows yet (the reminders,
 * features/reminders/availability.ts), so they can be built and tested. `?shipped` on a mock URL,
 * or VITE_PAGELAMP_SHIPPED=1, shows the mock as the release ships instead: screenshots for the
 * owner use it unless they show unreleased screens on purpose (scripts/shoot-lamplight.mjs).
 */
export function mockScreensEnabled(
  env: Record<string, unknown>,
  search: string = typeof location === "undefined" ? "" : location.search,
): boolean {
  if (env.VITE_API !== "mock") return false;
  return env.VITE_PAGELAMP_SHIPPED !== "1" && !new URLSearchParams(search).has("shipped");
}
