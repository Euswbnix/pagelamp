import { screen, waitFor, within } from "@testing-library/react";
import { afterAll, expect, it, vi } from "vitest";
import { DEMO101 } from "@/features/course/testing";
import { REMINDERS_UI } from "@/features/reminders/availability";
import i18n from "@/i18n";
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
  ["the Deadlines page", paths.deadlines, "demo", "Deadlines"],
  // What a model writes for the student.
  ["the Plan page", paths.plan, "ai-key", "Plan your study"],
  ["the weekly note on the Courses page", paths.courses, "ai-key", "Weekly note"],
  ["Settings: language of explanations", paths.settings, "ai-key", "Language of AI explanations"],
  ["Settings: Weekly note", paths.settings, "ai-key", "Weekly note"],
] as const)("a release shows %s", async (_, path, scenario, heading) => {
  expect(REMINDERS_UI).toBe(false);
  renderRoute(path, { scenario });
  expect(await screen.findByRole("heading", { name: heading })).toBeInTheDocument();
});

it("a release has the ways to what a model writes", async () => {
  const first = renderRoute(paths.courses, { scenario: "ai-key" });
  const plan = await screen.findByRole("region", { name: "Your study plan" });
  expect(within(plan).getByRole("link", { name: "Plan with PageLamp…" })).toBeInTheDocument();
  // Items of a plan are ticked off, not only shown.
  expect((await within(plan).findAllByRole("checkbox")).length).toBeGreaterThan(0);
  expect(await screen.findByRole("button", { name: "Write my weekly note" })).toBeInTheDocument();
  first.unmount();

  renderRoute(`${paths.course(DEMO101)}?tab=explain`, { scenario: "ai-key" });
  expect(await screen.findByRole("tab", { name: "Explain", selected: true })).toBeInTheDocument();
  expect(screen.getByRole("tabpanel", { name: "Explain" })).toBeInTheDocument();
});

it("Settings: AI models has a row for each thing a model does", async () => {
  renderRoute(paths.settings, { scenario: "ai-key" });
  const section = await screen.findByRole("region", { name: "Which model does what" });
  for (const name of [
    "Study plans",
    "Weekly explanations",
    "Weekly notes",
    "Reading course calendars",
  ]) {
    expect(within(section).getByText(name)).toBeInTheDocument();
  }
  expect(screen.getByText(i18n.t("ai:features.hint"))).toBeInTheDocument();
});

it("after the first sync, a release offers to set up a model", async () => {
  const { user } = renderRoute(paths.welcome, { scenario: "empty" });
  await user.click(await screen.findByRole("checkbox", { name: "I understand" }));
  await user.click(screen.getByRole("button", { name: "Get started" }));
  await user.type(await screen.findByLabelText("Folder path"), "/Users/demo/Courses");
  await user.click(screen.getByRole("button", { name: "Add and continue" }));
  const offer = { name: "Let PageLamp write plans and explanations" };
  expect(await screen.findByRole("region", offer, { timeout: 5000 })).toBeInTheDocument();
  expect(screen.queryByText(/remind me/i)).toBeNull();
});

// The one model run that no click starts: every page that says when AI reads says it too.
it.each([
  ["Settings: Privacy", paths.settings, "disclosure.full"],
  ["Sources & sync", paths.sources, "disclosure.short"],
  ["Connect your AI app", paths.connect, "disclosure.full"],
] as const)("%s names the weekly note on Mondays", async (_, path, words) => {
  renderRoute(path, { scenario: "demo" });
  const text = await screen.findByText(i18n.t(words));
  expect(text).toHaveTextContent(/on a Monday for the weekly note|weekly note for Mondays/);
});

it("Deadlines can be ticked off and saved as a file, with no word of reminders", async () => {
  expect(REMINDERS_UI).toBe(false);
  const { user } = renderRoute(paths.courses, { scenario: "demo" });
  const nav = await screen.findByRole("navigation", { name: "Main" });
  await user.click(within(nav).getByRole("link", { name: "Deadlines" }));
  const box = await screen.findByRole("checkbox", { name: /Problem Set 2$/ });
  await user.click(box);
  await waitFor(() => expect(box).toBeChecked());
  expect(screen.getByRole("button", { name: "Save as calendar file…" })).toBeEnabled();
  expect(document.body).not.toHaveTextContent(/remind/i);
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
    "Tick off your deadlines",
    "Study plans and weekly explanations",
  ]);
});
