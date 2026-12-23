import { screen, within } from "@testing-library/react";
import { afterAll, expect, it, vi } from "vitest";
import { DEMO101 } from "@/features/course/testing";
import i18n from "@/i18n";
import { AI_WRITING_ENABLED } from "@/lib/features";
import { paths } from "@/lib/routes";
import { renderRoute } from "@/test/render";

// The other tests run with every mock-only screen on, so they can't tell a screen that ships from
// one behind a switch. This file runs as the release ships (the mock's ?shipped): what is listed
// here must show without any switch.
vi.hoisted(() => vi.stubEnv("VITE_PAGELAMP_SHIPPED", "1"));
afterAll(() => {
  vi.unstubAllEnvs();
});

// Course 332 of the "proposals" scenario has dates to decide.
const WITH_PROPOSAL = "canvas:canvas.demo.test/course/332";

it.each([
  ["Settings: AI models", paths.settings, "ai-key", "AI models"],
  ["Settings: AI usage", paths.settings, "ai-key", "AI usage"],
  [
    "the sharing question on the AI policy tab",
    `${paths.course(DEMO101)}?tab=policy`,
    "ai-key",
    "Sharing materials with AI services",
  ],
  [
    "the syllabus on the Timeline tab",
    `${paths.course(DEMO101)}?tab=timeline`,
    "ai-key",
    "Read with AI",
  ],
  [
    "the proposed dates on the Timeline tab",
    `${paths.course(WITH_PROPOSAL)}?tab=timeline`,
    "proposals",
    "Proposed dates",
  ],
  ["the syllabi card on the Courses page", paths.courses, "ai-key", "Read syllabi with AI"],
] as const)("a release shows %s", async (_, path, scenario, heading) => {
  expect(AI_WRITING_ENABLED).toBe(false);
  renderRoute(path, { scenario });
  expect(await screen.findByRole("heading", { name: heading })).toBeInTheDocument();
});

// The weekly note for Mondays has no switch in a release yet, so no page offers it.
it.each([
  ["Settings: Privacy", paths.settings, "disclosure.fullOnAsk"],
  ["Sources & sync", paths.sources, "disclosure.shortOnAsk"],
  ["Connect your AI app", paths.connect, "disclosure.fullOnAsk"],
] as const)("%s doesn't speak of a weekly note on Mondays", async (_, path, words) => {
  renderRoute(path, { scenario: "demo" });
  expect(await screen.findByText(i18n.t(words))).toBeInTheDocument();
  expect(screen.queryByText(/Monday/)).toBeNull();
});

it("Settings: AI models gives advice only for what it lists", async () => {
  renderRoute(paths.settings, { scenario: "ai-key" });
  expect(await screen.findByText(i18n.t("ai:features.hintReading"))).toBeInTheDocument();
  expect(screen.queryByText(/[Ee]xplanations? read/)).toBeNull();
});

it("What's new names only what the release has", async () => {
  renderRoute(paths.courses, { scenario: "upgrader-from-alpha1" });
  const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
  expect(
    within(sheet)
      .getAllByRole("heading", { level: 3 })
      .map((heading) => heading.textContent),
  ).toEqual([
    "Remove finished courses",
    "Weeks can follow your school's term dates",
    "Course dates from the syllabus",
  ]);
});
