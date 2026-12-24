import { screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createMockApi } from "@/api/mock";
import { DEMO101 } from "@/features/course/testing";
import i18n from "@/i18n";
import { paths } from "@/lib/routes";
import { renderRoute } from "@/test/render";

// What a release shows. A screen that isn't finished may hide behind a switch that only the mock
// turns on; then this file has to run with that switch off. No screen has one now.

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
  ["Settings: Reminders", paths.settings, "demo", "Reminders"],
] as const)("a release shows %s", async (_, path, scenario, heading) => {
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

it("after the first sync, a release offers to set up a model, and asks about reminders", async () => {
  const { user } = renderRoute(paths.welcome, { scenario: "empty" });
  await user.click(await screen.findByRole("checkbox", { name: "I understand" }));
  await user.click(screen.getByRole("button", { name: "Get started" }));
  await user.type(await screen.findByLabelText("Folder path"), "/Users/demo/Courses");
  await user.click(screen.getByRole("button", { name: "Add and continue" }));
  const offer = { name: "Let PageLamp write plans and explanations" };
  expect(await screen.findByRole("region", offer, { timeout: 5000 })).toBeInTheDocument();
  const remind = within(screen.getByRole("region", { name: "Remind me" }));
  expect(remind.getByText(/without opening its window/)).toBeInTheDocument();
  expect(remind.getByRole("button", { name: "Yes, remind me" })).toBeInTheDocument();
  expect(remind.getByRole("button", { name: "Not now" })).toBeInTheDocument();
});

describe("Monday's note, which no click starts", () => {
  const now = () => new Date(2026, 8, 28, 9, 0); // a Monday
  const api = (scenario: "weekly-note-monday" | "ai-key") =>
    createMockApi({ scenario, latencyMs: 0, syncStepMs: 0, now });

  it("is written in a release where the student turned it on", async () => {
    const on = api("weekly-note-monday");
    const write = vi.spyOn(on, "writeWeeklyNote");
    renderRoute(paths.courses, { api: on });
    expect(await screen.findByText(/Prepared on Monday/)).toBeInTheDocument();
    expect(write).toHaveBeenCalledTimes(1);
    expect(write.mock.calls[0]?.[1]).toMatchObject({ automatic: true, override_budget: false });
  });

  it("says in a release when PageLamp was closed before the note was there", async () => {
    renderRoute(paths.courses, { scenario: "weekly-note-cut-off" });
    const line = "Monday's note was cut off when PageLamp closed. You can write it now.";
    expect(await screen.findByText(line)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Write my weekly note" })).toBeInTheDocument();
  });

  it("isn't written as PageLamp comes: a model for notes, and the setting off", async () => {
    const off = api("ai-key");
    const write = vi.spyOn(off, "writeWeeklyNote");
    const tasks = vi.spyOn(off, "startupTasks");
    renderRoute(paths.courses, { api: off });
    expect(await screen.findByRole("button", { name: "Write my weekly note" })).toBeVisible();
    await waitFor(() => expect(tasks).toHaveBeenCalled());
    expect(await off.weeklyNoteSettings()).toMatchObject({
      prepare_on_monday: false,
      prepare_on_monday_allowed: true,
    });
    expect(write).not.toHaveBeenCalled();
  });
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

it("Deadlines can be ticked off and saved as a file", async () => {
  const { user } = renderRoute(paths.courses, { scenario: "demo" });
  const nav = await screen.findByRole("navigation", { name: "Main" });
  await user.click(within(nav).getByRole("link", { name: "Deadlines" }));
  const box = await screen.findByRole("checkbox", { name: /Problem Set 2$/ });
  await user.click(box);
  await waitFor(() => expect(box).toBeChecked());
  expect(screen.getByRole("button", { name: "Save as calendar file…" })).toBeEnabled();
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
    "Reminders",
  ]);
});

it("no notification, tray icon or login item before the student said yes", async () => {
  const api = createMockApi({ scenario: "reminders-due", latencyMs: 0, syncStepMs: 0 });
  const show = vi.spyOn(api, "showReminders");
  const save = vi.spyOn(api, "setReminderSettings");
  renderRoute(paths.settings, { api });
  const remindMe = { name: "Keep PageLamp in the tray and start it at login" };
  expect(await screen.findByRole("switch", remindMe)).not.toBeChecked();
  // Said before it is pressed: what then happens without a window.
  const ALSO = /also syncs by itself, and writes your Monday note if you turned that on/;
  expect(screen.getByText(ALSO)).toBeInTheDocument();
  // What is due shows inside PageLamp instead.
  const card = await screen.findByRole("region", { name: "Since you last opened PageLamp" });
  expect(within(card).getAllByRole("listitem").length).toBeGreaterThan(0);
  expect(show).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});
