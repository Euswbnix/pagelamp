import { mockScreensEnabled } from "@/lib/features";

/**
 * The course calendar proposal screens (F3: proposal cards, the candidate picker, syllabus
 * reading, the stale banner). Their commands are real (src-tauri, B6–B9); like AI_SETUP_ENABLED's
 * screens, they stay behind this switch, off in every release build, until the release that ships
 * them. VITE_PAGELAMP_CALENDAR_UI=1 turns them on in a real build for testing (and
 * VITE_PAGELAMP_AI_SETUP=1 the settings where its model is chosen). Delete this switch in the
 * commit that ships them. `?shipped` hides them in the mock (lib/features.ts).
 */
export function calendarUiEnabled(env: Record<string, unknown>, search?: string): boolean {
  return mockScreensEnabled(env, search) || env.VITE_PAGELAMP_CALENDAR_UI === "1";
}

export const CALENDAR_UI = calendarUiEnabled(import.meta.env);
