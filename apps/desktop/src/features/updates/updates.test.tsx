import { act, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, onTestFinished, vi } from "vitest";
import type { AvailableUpdate } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { MOCK_APP_VERSION, MOCK_UPDATE_VERSION } from "@/api/mock/fixtures";
import { queryKeys } from "@/api/queries";
import type { ActivityItem, WhatsNewTopic } from "@/api/types";
import enCalendar from "@/i18n/locales/en/calendar.json";
import enCommon from "@/i18n/locales/en/common.json";
import enCourse from "@/i18n/locales/en/course.json";
import enUpdates from "@/i18n/locales/en/updates.json";
import zhCalendar from "@/i18n/locales/zh-CN/calendar.json";
import zhCommon from "@/i18n/locales/zh-CN/common.json";
import zhCourse from "@/i18n/locales/zh-CN/course.json";
import zhUpdates from "@/i18n/locales/zh-CN/updates.json";
import { useSyncStore } from "@/stores/sync";
import { useUpdateStore } from "@/stores/updates";
import { renderRoute } from "@/test/render";

function mockApi(options: Parameters<typeof createMockApi>[0] = {}) {
  return createMockApi({ latencyMs: 0, syncStepMs: 0, ...options });
}

const RELEASE_PAGE = `https://github.com/Euswbnix/pagelamp/releases/tag/v${MOCK_UPDATE_VERSION}`;

/** What a check finds, as the launch check of "update-available" would. */
function foundUpdate(over: Partial<AvailableUpdate>): AvailableUpdate {
  return {
    version: MOCK_UPDATE_VERSION,
    notes: "- Finished courses move to a “Past” group.",
    release_page: RELEASE_PAGE,
    ...over,
  };
}

async function updatesSection() {
  const heading = await screen.findByRole("heading", { level: 2, name: "Updates" });
  const region = heading.closest("section");
  if (!region) throw new Error("no Updates section");
  return region;
}

describe("onboarding", () => {
  it("discloses the update check with a switch that's on, and records the choice", async () => {
    const api = mockApi({ scenario: "empty" });
    const setPrefs = vi.spyOn(api, "setUpdatePrefs");
    const acknowledge = vi.spyOn(api, "acknowledgeUpdateDisclosure");
    const { user } = renderRoute("/welcome", { api });

    const toggle = await screen.findByRole("switch", { name: "Check for updates automatically" });
    expect(toggle).toBeChecked();
    expect(toggle).toHaveAccessibleDescription(
      /GitHub sees your IP address and your PageLamp version, as with any download/,
    );
    await user.click(toggle);
    await user.click(screen.getByRole("checkbox", { name: "I understand" }));
    await user.click(screen.getByRole("button", { name: "Get started" }));

    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
    expect(setPrefs).toHaveBeenCalledWith({ auto_check: false, channel: null });
  });

  it("records the disclosure when the student skips too", async () => {
    const api = mockApi({ scenario: "empty" });
    const acknowledge = vi.spyOn(api, "acknowledgeUpdateDisclosure");
    const setPrefs = vi.spyOn(api, "setUpdatePrefs");
    const { user } = renderRoute("/welcome", { api });
    await user.click(await screen.findByRole("button", { name: "Skip for now" }));
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
    // Left on: nothing to change.
    expect(setPrefs).not.toHaveBeenCalled();
  });
});

describe("What's new (upgraders)", () => {
  it("explains the update check before the first automatic check, then runs it", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const check = vi.spyOn(api, "checkForUpdate");
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const { user } = renderRoute("/courses", { api });

    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    expect(within(sheet).getByText("Since version 0.3.0-alpha.0")).toBeInTheDocument();
    expect(within(sheet).getByText("PageLamp now looks for new versions")).toBeInTheDocument();
    expect(within(sheet).getByText("Weeks and phases for every course")).toBeInTheDocument();
    // From before alpha.1: every topic.
    expect(within(sheet).getAllByRole("heading", { level: 3 })).toHaveLength(10);
    expect(within(sheet).getByText("PageLamp now syncs by itself")).toBeInTheDocument();
    expect(
      within(sheet).getByText("PageLamp reads more of each Canvas course"),
    ).toBeInTheDocument();
    expect(
      within(sheet).getByRole("switch", { name: "Check for updates automatically" }),
    ).toBeChecked();
    expect(within(sheet).getByRole("switch", { name: "Sync automatically" })).toBeChecked();
    // Nothing is checked while the student is still reading about it.
    expect(check).not.toHaveBeenCalled();

    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(acknowledge).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(check).toHaveBeenCalledTimes(1));
  });

  it("never checks if the student turns it off there", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const check = vi.spyOn(api, "checkForUpdate");
    const setPrefs = vi.spyOn(api, "setUpdatePrefs");
    const { user } = renderRoute("/courses", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    await user.click(
      within(sheet).getByRole("switch", { name: "Check for updates automatically" }),
    );
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() =>
      expect(setPrefs).toHaveBeenCalledWith({ auto_check: false, channel: null }),
    );
    // The facade no longer reports a check as due.
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(check).not.toHaveBeenCalled();
  });

  it("says what automatic sync does and what Canvas may record, before the first one", async () => {
    renderRoute("/courses", { scenario: "upgrader" });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    const row = within(sheet).getByText("PageLamp now syncs by itself").closest("li");
    expect(row).toHaveTextContent("It never downloads Canvas files by itself.");
    expect(row).toHaveTextContent("Canvas may record a full sync as your activity in each course.");
    expect(row).toHaveTextContent("about twice a day");
    expect(row).toHaveTextContent("go to Sources & sync → Automatic sync.");
  });

  it("says what a Canvas sync reads now and what it leaves, with nothing to switch", async () => {
    renderRoute("/courses", { scenario: "upgrader" });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    const rows = within(sheet).getAllByRole("listitem");
    expect(rows).toHaveLength(10);
    // After the rows that each ask for a decision; the rows of the later versions come last.
    const row = rows[3] as HTMLElement;
    expect(row).toHaveTextContent("PageLamp reads more of each Canvas course");
    expect(row).toHaveTextContent("also reads a course's Home page");
    expect(row).toHaveTextContent("Files they link to are listed, not downloaded.");
    expect(row).toHaveTextContent("isn't read until you have viewed it in Canvas");
    expect(row).toHaveTextContent("Canvas may record a page that PageLamp reads as viewed by you.");
    expect(row).toHaveTextContent("the sync's warnings say so.");
    expect(row).toHaveTextContent("“What PageLamp didn't read”");
    // Nothing turns it off.
    expect(within(row).queryByRole("switch")).toBeNull();
    expect(within(sheet).getAllByRole("switch")).toHaveLength(2);
  });

  it.each([
    ["en", enUpdates, enCourse],
    ["zh-CN", zhUpdates, zhCourse],
  ] as const)(
    "names the course page's card by its own title (%s)",
    (_language, updates, course) => {
      // The row sends the student to that card: the two must not drift apart.
      expect(updates.whatsNew.topics.canvas_coverage.body).toContain(`“${course.notRead.title}”`);
    },
  );

  it("says why weeks can change and opens Courses, which counts as read", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const { user } = renderRoute("/settings", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    const row = within(sheet)
      .getByText("Weeks can follow your school's term dates")
      .closest("li") as HTMLElement;
    expect(row).toHaveTextContent("So a course's week can change");
    // Also a course with dates of its own, or with only its first day set; and only where the
    // school's dates are known.
    expect(row).toHaveTextContent("take the reading week from your school's dates");
    expect(row).toHaveTextContent("also takes its end from them");
    expect(row).toHaveTextContent("At such a school you can also use the dates you set for one");
    expect(acknowledge).not.toHaveBeenCalled();
    await user.click(within(row).getByRole("button", { name: "Open Courses" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Courses" })).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
  });

  it("opens the Deadlines page from its topic, with the focus on its heading", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const { user } = renderRoute("/settings", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    const row = within(sheet).getByText("Tick off your deadlines").closest("li") as HTMLElement;
    await user.click(within(row).getByRole("button", { name: "Open Deadlines" }));
    const heading = await screen.findByRole("heading", { level: 1, name: "Deadlines" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(heading).toHaveFocus());
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
  });

  it.each([
    ["from another page", "/settings", false],
    ["from Courses itself", "/courses", false],
    ["when the page takes longer than a frame to render", "/settings", true],
  ])(
    "leaves the focus on the Courses heading after Open Courses (%s)",
    async (_case, path, slow) => {
      if (slow) {
        // The next frame comes before the router has rendered anything.
        const frames = vi.spyOn(window, "requestAnimationFrame").mockImplementation((frame) => {
          frame(0);
          return 0;
        });
        onTestFinished(() => frames.mockRestore());
      }
      const { user, router } = renderRoute(path, { scenario: "upgrader" });
      const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
      await user.click(within(sheet).getByRole("button", { name: "Open Courses" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(router.state.location.pathname).toBe("/courses");
      const heading = () => screen.getByRole("heading", { level: 1, name: "Courses" });
      await waitFor(() => expect(heading()).toHaveFocus());
      // And it stays there: nothing that still settles takes it away.
      await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
      expect(heading()).toHaveFocus();
    },
  );

  it.each([
    ["en", enUpdates, enCourse, enCalendar, enCommon],
    ["zh-CN", zhUpdates, zhCourse, zhCalendar, zhCommon],
  ] as const)(
    "names the tab, the section and the page as they are named there (%s)",
    (_language, updates, course, calendar, common) => {
      const { body } = updates.whatsNew.topics.term_dates;
      expect(body).toContain(course.tabs.timeline);
      expect(body).toContain(calendar.form.title);
      expect(updates.whatsNew.openCourses).toContain(common.nav.courses);
      expect(updates.whatsNew.openDeadlines).toContain(common.nav.deadlines);
      expect(updates.whatsNew.topics.deadlines.body).toContain(common.nav.deadlines);
      expect(updates.whatsNew.topics.deadlines.body).toMatch(/This week|本周/);
    },
  );

  it("turns automatic sync off from there, before What's new counts as read", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const setSync = vi.spyOn(api, "setSyncPrefs");
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const { user } = renderRoute("/courses", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    await user.click(within(sheet).getByRole("switch", { name: "Sync automatically" }));
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
    expect(setSync).toHaveBeenCalledWith({ auto_sync: "off" });
    expect(await api.syncPrefs()).toEqual({ auto_sync: "off" });
  });

  it("waits for 'off' to be saved before What's new counts as read", async () => {
    const api = mockApi({ scenario: "upgrader" });
    let saved: () => void = () => {};
    const setSync = vi.spyOn(api, "setSyncPrefs").mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          saved = resolve;
        }),
    );
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const { user } = renderRoute("/courses", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    await user.click(within(sheet).getByRole("switch", { name: "Sync automatically" }));
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(setSync).toHaveBeenCalledTimes(1));
    // While the save is still out, the facade isn't told yet: no sync can become due.
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(acknowledge).not.toHaveBeenCalled();

    saved();
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
  });

  it("writes nothing when the setting couldn't be read and the switch ends where it began", async () => {
    const api = mockApi({ scenario: "upgrader" });
    vi.spyOn(api, "syncPrefs").mockRejectedValue(new ApiError("internal", "Synthetic failure"));
    const setSync = vi.spyOn(api, "setSyncPrefs");
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const { user } = renderRoute("/courses", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    const toggle = within(sheet).getByRole("switch", { name: "Sync automatically" });
    await user.click(toggle);
    await user.click(toggle);
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
    // Off and on again isn't a choice: a stored "once a day" or "off" isn't overwritten.
    expect(setSync).not.toHaveBeenCalled();
  });

  it("saves 'off' even when the setting couldn't be read", async () => {
    const api = mockApi({ scenario: "upgrader" });
    vi.spyOn(api, "syncPrefs").mockRejectedValue(new ApiError("internal", "Synthetic failure"));
    const setSync = vi.spyOn(api, "setSyncPrefs");
    const { user } = renderRoute("/courses", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    await user.click(within(sheet).getByRole("switch", { name: "Sync automatically" }));
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(setSync).toHaveBeenCalledWith({ auto_sync: "off" }));
  });

  it("leaves automatic sync as it is when its switch isn't touched", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const setSync = vi.spyOn(api, "setSyncPrefs");
    const { user } = renderRoute("/courses", { api });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(setSync).not.toHaveBeenCalled();
    expect(await api.syncPrefs()).toEqual({ auto_sync: "twice_daily" });
  });

  it("works for upgraders from 0.1, whose previous version is unknown", async () => {
    const { user } = renderRoute("/courses", { scenario: "upgrader-from-01" });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    expect(within(sheet).getByText("PageLamp now looks for new versions")).toBeInTheDocument();
    expect(within(sheet).queryByText(/^Since version/)).toBeNull();
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    // They reinstalled: their AI app still runs the old PageLamp. No "from" version is shown.
    expect(
      await screen.findByRole("region", { name: `PageLamp was updated to ${MOCK_APP_VERSION}` }),
    ).toBeInTheDocument();
  });

  it("shows an upgrader from alpha.1 only what's new since, as headings, read from the top", async () => {
    const { user } = renderRoute("/courses", { scenario: "upgrader-from-alpha1" });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    expect(within(sheet).getByText("Since version 0.3.0-alpha.1")).toBeInTheDocument();
    expect(
      within(sheet)
        .getAllByRole("heading", { level: 3 })
        .map((h) => h.textContent),
    ).toEqual([
      "Remove finished courses",
      "Weeks can follow your school's term dates",
      "Course dates from the syllabus",
      "Tick off your deadlines",
      "Study plans and weekly explanations",
      "Reminders",
    ]);
    // The update check was explained in alpha.1: no switch again.
    expect(within(sheet).queryByRole("switch")).toBeNull();
    await waitFor(() => expect(within(sheet).getByRole("heading", { level: 2 })).toHaveFocus());
    await user.click(within(sheet).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("is read from the top: the title takes the focus, each topic is a heading", async () => {
    renderRoute("/courses", { scenario: "upgrader" });
    const sheet = await screen.findByRole("dialog", { name: "What's new in PageLamp" });
    await waitFor(() => expect(within(sheet).getByRole("heading", { level: 2 })).toHaveFocus());
    expect(
      within(sheet)
        .getAllByRole("heading", { level: 3 })
        .map((h) => h.textContent),
    ).toContain("PageLamp now looks for new versions");
  });

  it("never holds the update check on a topic this build can't show", async () => {
    const api = mockApi({ scenario: "upgrader" });
    const original = api.startupTasks;
    vi.spyOn(api, "startupTasks").mockImplementationOnce(async () => ({
      ...(await original()),
      whats_new: { since: null, topics: ["not_a_topic" as WhatsNewTopic] },
    }));
    const acknowledge = vi.spyOn(api, "acknowledgeWhatsNew");
    const check = vi.spyOn(api, "checkForUpdate");
    renderRoute("/courses", { api });
    await waitFor(() => expect(acknowledge).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("dialog", { name: "What's new in PageLamp" })).toBeNull();
    await waitFor(() => expect(check).toHaveBeenCalledTimes(1));
  });

  it("isn't shown to anyone else", async () => {
    const api = mockApi();
    const tasks = vi.spyOn(api, "startupTasks");
    renderRoute("/courses", { api });
    await waitFor(() => expect(tasks).toHaveBeenCalled());
    expect(screen.queryByRole("dialog", { name: "What's new in PageLamp" })).toBeNull();
  });
});

describe("installing an update", () => {
  it("offers the update, asks first, then installs with progress", async () => {
    const api = mockApi({ scenario: "update-available" });
    const install = vi.spyOn(api, "installUpdate");
    const { user } = renderRoute("/courses", { api });

    const notice = await screen.findByRole("region", {
      name: `PageLamp ${MOCK_UPDATE_VERSION} is available.`,
    });
    expect(install).not.toHaveBeenCalled();
    await user.click(within(notice).getByRole("button", { name: "Install…" }));

    const dialog = await screen.findByRole("alertdialog", {
      name: `Install PageLamp ${MOCK_UPDATE_VERSION}?`,
    });
    expect(within(dialog).getByText(/quit and reopen your AI app/)).toBeInTheDocument();
    expect(install).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));

    expect(await within(dialog).findByText("Restarting PageLamp…")).toBeInTheDocument();
    expect(install).toHaveBeenCalledTimes(1);
    // Mid-install it can't be cancelled.
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeDisabled();
  });

  it("waits while a sync runs, and says so", async () => {
    const api = mockApi({ scenario: "update-available" });
    const install = vi.spyOn(api, "installUpdate");
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");

    act(() => useSyncStore.setState({ running: true }));
    const button = within(dialog).getByRole("button", { name: "Install and restart" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).toHaveAccessibleDescription("Available when the sync finishes");
    await user.click(button);
    expect(install).not.toHaveBeenCalled();
  });

  it("names the other process when the CLI (or another window) is syncing", async () => {
    const api = mockApi({ scenario: "update-available" });
    const status = api.status.bind(api);
    // Another process holds sync.lock: the status reports a sync this window didn't start.
    api.status = async () => ({ ...(await status()), sync_in_progress: true });
    const install = vi.spyOn(api, "installUpdate");
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");
    const button = within(dialog).getByRole("button", { name: "Install and restart" });
    expect(button).toHaveAccessibleDescription(
      "Available when the other sync (from the command line or another window) finishes",
    );
    await user.click(button);
    expect(install).not.toHaveBeenCalled();
  });

  it.each([
    [
      "generation",
      "Available when the AI finishes reading a syllabus or writing a study plan, an explanation or a weekly note",
    ],
    ["codex_install", "Available when the Codex download finishes"],
  ] as const)("waits while a %s runs, and says so", async (kind, hint) => {
    const api = mockApi({ scenario: "update-available" });
    let items: ActivityItem[] = [
      { kind, source_id: null, generation_id: null, started_at: "2026-09-28T10:00:00Z" },
    ];
    api.activity = async () => ({ items, other_process_syncing: false });
    const install = vi.spyOn(api, "installUpdate");
    const { user, queryClient } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");

    const button = within(dialog).getByRole("button", { name: "Install and restart" });
    await waitFor(() => expect(button).toHaveAttribute("aria-disabled", "true"));
    expect(button).toHaveAccessibleDescription(hint);
    expect(within(dialog).queryByRole("button", { name: "Stop the sync" })).not.toBeInTheDocument();
    await user.click(button);
    expect(install).not.toHaveBeenCalled();

    // It ends (a reading refreshes every query when it does).
    items = [];
    await act(() => queryClient.invalidateQueries());
    await waitFor(() => expect(button).not.toHaveAttribute("aria-disabled"));
  });

  /** An install the app holds back after the download: a sync started meanwhile. */
  function heldOnce(api: ReturnType<typeof mockApi>) {
    return vi.spyOn(api, "installUpdate").mockImplementationOnce(async (onEvent) => {
      onEvent({ type: "download_started", total_bytes: 100 });
      onEvent({ type: "progress", downloaded_bytes: 100, total_bytes: 100 });
      act(() => useSyncStore.setState({ running: true }));
      throw new ApiError("busy", "A sync is running. Install the update when it finishes.");
    });
  }

  it("installs once a sync that started during the download finishes", async () => {
    const api = mockApi({ scenario: "update-available" });
    const install = heldOnce(api);
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));

    const held = "PageLamp will install the update when the sync finishes.";
    expect(await within(dialog).findByText(held)).toBeInTheDocument();
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
    const button = within(dialog).getByRole("button", { name: "Install and restart" });
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).toHaveAccessibleDescription(held);

    act(() => useSyncStore.setState({ running: false }));
    expect(await within(dialog).findByText("Restarting PageLamp…")).toBeInTheDocument();
    expect(install).toHaveBeenCalledTimes(2);
  });

  it("says a held install waits for the AI, and goes on when the reading ends", async () => {
    const api = mockApi({ scenario: "update-available" });
    let items: ActivityItem[] = [];
    api.activity = async () => ({ items, other_process_syncing: false });
    const install = vi.spyOn(api, "installUpdate").mockImplementationOnce(async () => {
      // A syllabus reading started during the download.
      items = [
        {
          kind: "generation",
          source_id: null,
          generation_id: "g",
          started_at: "2026-09-28T10:00:00Z",
        },
      ];
      throw new ApiError("busy", "The AI is still working. Install the update when it finishes.");
    });
    const { user, queryClient } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));

    const held =
      "PageLamp will install the update when the AI finishes reading a syllabus or writing a study plan, an explanation or a weekly note.";
    expect(await within(dialog).findByText(held)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Install and restart" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );

    items = [];
    await act(() => queryClient.invalidateQueries());
    expect(await within(dialog).findByText("Restarting PageLamp…")).toBeInTheDocument();
    expect(install).toHaveBeenCalledTimes(2);
  });

  it("installs nothing later once the student closes a held install", async () => {
    const api = mockApi({ scenario: "update-available" });
    const install = heldOnce(api);
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));
    await within(dialog).findByText(/will install the update when the sync finishes/);

    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    act(() => useSyncStore.setState({ running: false }));
    // The notice offers it again; nothing was installed.
    expect(await screen.findByRole("region", { name: /is available\./ })).toBeInTheDocument();
    expect(install).toHaveBeenCalledTimes(1);
  });

  it("offers the update again when the student closes a failed install", async () => {
    const api = mockApi({ scenario: "update-available" });
    const install = vi
      .spyOn(api, "installUpdate")
      .mockRejectedValue(new ApiError("network", "error sending request"));
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));
    const failed = await within(dialog).findByRole("alert");
    expect(failed).toHaveTextContent("The update couldn't be installed.");
    // A line of its own: nothing here has an address that the student typed.
    expect(failed).toHaveTextContent(
      "Couldn't reach the update server. Check your internet connection.",
    );
    expect(failed).not.toHaveTextContent("the address");
    expect(within(dialog).getByRole("button", { name: "Try again" })).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    // Not gone until the next launch: the notice is back, and asks from the start.
    const again = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(again).getByRole("button", { name: "Install…" }));
    const reopened = await screen.findByRole("alertdialog");
    expect(within(reopened).queryByRole("alert")).toBeNull();
    expect(
      within(reopened).getByRole("button", { name: "Install and restart" }),
    ).toBeInTheDocument();
    expect(install).toHaveBeenCalledTimes(1);
  });

  it("hides the notice during an install only, not after one that failed or is held", async () => {
    renderRoute("/courses", { scenario: "update-available" });
    const notice = () => screen.queryByRole("region", { name: /is available\./ });
    await waitFor(() => expect(notice()).toBeInTheDocument());
    // Their dialog can be gone without having been closed (it sat on another screen).
    act(() =>
      useUpdateStore.setState({
        install: { phase: "failed", error: new ApiError("network", "timed out") },
      }),
    );
    expect(notice()).toBeInTheDocument();
    act(() => useUpdateStore.setState({ install: { phase: "held" } }));
    expect(notice()).toBeInTheDocument();
    act(() =>
      useUpdateStore.setState({ install: { phase: "downloading", downloaded: 0, total: null } }),
    );
    expect(notice()).toBeNull();
  });

  it("keeps the shared line for an install that failed for another reason", async () => {
    const api = mockApi({ scenario: "update-available" });
    vi.spyOn(api, "installUpdate").mockRejectedValue(
      new ApiError("internal", "the signature doesn't match"),
    );
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Install…" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));
    const failed = await within(dialog).findByRole("alert");
    expect(failed).toHaveTextContent("Something unexpected went wrong.");
    expect(failed).toHaveTextContent("the signature doesn't match");
    expect(failed).not.toHaveTextContent("update server");
  });

  it("hides the notice for this launch with Later", async () => {
    const { user } = renderRoute("/courses", { scenario: "update-available" });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    await user.click(within(notice).getByRole("button", { name: "Later" }));
    expect(screen.queryByRole("region", { name: /is available\./ })).toBeNull();
  });

  it("links deb/rpm installs to the download instead", async () => {
    const api = mockApi({ scenario: "deb" });
    const openExternal = vi.spyOn(api, "openExternal");
    const { user } = renderRoute("/courses", { api });
    const notice = await screen.findByRole("region", { name: /is available\./ });
    expect(within(notice).queryByRole("button", { name: "Install…" })).toBeNull();
    await user.click(within(notice).getByRole("button", { name: "Download" }));
    expect(openExternal).toHaveBeenCalledWith(
      `https://github.com/Euswbnix/pagelamp/releases/tag/v${MOCK_UPDATE_VERSION}`,
    );
  });
});

describe("after an update", () => {
  it("asks the student to reopen their AI app, until dismissed", async () => {
    const { user } = renderRoute("/courses", { scenario: "updated" });
    const banner = await screen.findByRole("region", {
      name: `PageLamp was updated to ${MOCK_APP_VERSION}`,
    });
    expect(within(banner).getByText(/Quit and reopen your AI app/)).toBeInTheDocument();
    await user.click(within(banner).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("region", { name: /was updated to/ })).toBeNull();
  });
});

describe("Settings → Updates", () => {
  it("shows the version and preferences, and checks on request", async () => {
    const api = mockApi();
    const setPrefs = vi.spyOn(api, "setUpdatePrefs");
    const { user } = renderRoute("/settings", { api });
    const section = await updatesSection();

    expect(await within(section).findByText(MOCK_APP_VERSION)).toBeInTheDocument();
    expect(await within(section).findByText(/^Last checked/)).toBeInTheDocument();
    // A pre-release build defaults to the beta channel.
    expect(within(section).getByRole("radio", { name: "Beta" })).toBeChecked();
    await user.click(within(section).getByRole("button", { name: "Check now" }));
    expect(await within(section).findByText("PageLamp is up to date.")).toBeInTheDocument();

    await user.click(within(section).getByRole("radio", { name: "Stable" }));
    expect(setPrefs).toHaveBeenCalledWith({ auto_check: true, channel: "stable" });
  });

  it("says Stable has no release yet, not that the check failed", async () => {
    const { user } = renderRoute("/settings");
    const section = await updatesSection();
    await user.click(await within(section).findByRole("radio", { name: "Stable" }));
    await waitFor(() =>
      expect(within(section).getByRole("radio", { name: "Stable" })).toBeChecked(),
    );
    await user.click(within(section).getByRole("button", { name: "Check now" }));
    const line = await within(section).findByText(
      "PageLamp didn't find a stable release with update information yet. Early versions for testing are on the Beta channel.",
    );
    expect(line.closest(".text-destructive")).toBeNull();
    expect(within(section).queryByText("Couldn't check for updates.")).toBeNull();
    expect(within(section).queryByText("We couldn't find that.")).toBeNull();
  });

  it("offers the update it finds, with its release notes", async () => {
    const { user } = renderRoute("/settings", { scenario: "update-available" });
    const section = await updatesSection();
    // The launch check already found it (no check in the last day).
    expect(
      await within(section).findByText(`PageLamp ${MOCK_UPDATE_VERSION} is available.`),
    ).toBeInTheDocument();
    await user.click(within(section).getByText("Release notes"));
    expect(within(section).getByText(/Finished courses move to a “Past” group/)).toBeVisible();
    expect(within(section).getByRole("button", { name: "Install and restart…" })).toBeVisible();
  });

  it("shows the notes as text in a box that scrolls, with a link to the release page", async () => {
    const api = mockApi({ scenario: "update-available" });
    // Notes as a release has them: Markdown, and longer than the box.
    const notes = `## What's new\n\n- **Weeks** for [every course](https://example.test/weeks)\n${"- One more line.\n".repeat(60)}`;
    vi.spyOn(api, "checkForUpdate").mockResolvedValue(foundUpdate({ notes }));
    const openExternal = vi.spyOn(api, "openExternal");
    const { user } = renderRoute("/settings", { api });
    const section = await updatesSection();
    await user.click(await within(section).findByText("Release notes"));

    const box = within(section).getByRole("region", { name: "Release notes" });
    // Text, not a rendering of it: the marks stay, and nothing in the notes is a link.
    expect(box).toHaveTextContent("## What's new");
    expect(box).toHaveTextContent("- **Weeks** for [every course](https://example.test/weeks)");
    expect(within(box).queryByRole("link")).toBeNull();
    // It scrolls inside itself, and the keyboard reaches it.
    expect(box).toHaveClass("max-h-64", "overflow-y-auto");
    expect(box).toHaveAttribute("tabindex", "0");

    await user.click(within(section).getByRole("link", { name: "Read these notes on GitHub" }));
    expect(openExternal).toHaveBeenCalledWith(RELEASE_PAGE);
  });

  it("gives no link when the release page isn't a web address", async () => {
    const api = mockApi({ scenario: "update-available" });
    vi.spyOn(api, "checkForUpdate").mockResolvedValue(
      foundUpdate({ release_page: "file:///notes" }),
    );
    const { user } = renderRoute("/settings", { api });
    const section = await updatesSection();
    await user.click(await within(section).findByText("Release notes"));
    expect(within(section).getByText(/Finished courses move to a “Past” group/)).toBeVisible();
    expect(within(section).queryByText("Read these notes on GitHub")).toBeNull();
  });

  it("says when a check fails", async () => {
    const api = mockApi();
    vi.spyOn(api, "checkForUpdate").mockRejectedValue(new ApiError("network", "offline"));
    const { user } = renderRoute("/settings", { api });
    const section = await updatesSection();
    await user.click(within(section).getByRole("button", { name: "Check now" }));
    expect(await within(section).findByText("Couldn't check for updates.")).toBeInTheDocument();
    // A line of its own: nothing here has an address that the student typed.
    expect(
      within(section).getByText(
        "Couldn't reach the update server. Check your internet connection.",
      ),
    ).toBeInTheDocument();
    expect(within(section).queryByText(/the address/)).toBeNull();
  });

  it("keeps the install dialog open when the daily check starts by itself", async () => {
    const api = mockApi({ scenario: "update-available" });
    // Due at launch, not due once that check is recorded, due again a day later.
    let due = true;
    const tasks = api.startupTasks.bind(api);
    api.startupTasks = async () => ({ ...(await tasks()), update_check_due: due });
    let answer: (found: AvailableUpdate) => void = () => {};
    const later = new Promise<AvailableUpdate>((resolve) => {
      answer = resolve;
    });
    const check = vi
      .spyOn(api, "checkForUpdate")
      .mockResolvedValueOnce(foundUpdate({}))
      .mockReturnValueOnce(later);
    vi.spyOn(api, "installUpdate").mockRejectedValue(new ApiError("network", "timed out"));
    const { user, queryClient } = renderRoute("/settings", { api });
    const section = await updatesSection();
    await user.click(await within(section).findByRole("button", { name: "Install and restart…" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Install and restart" }));
    await within(dialog).findByRole("alert");
    due = false;
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    expect(check).toHaveBeenCalledTimes(1);

    due = true;
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.startupTasks() }));
    await waitFor(() => expect(check).toHaveBeenCalledTimes(2));
    expect(useUpdateStore.getState().checking).toBe(true);
    // Still there, with what it said: the check doesn't take the found update away.
    expect(
      within(screen.getByRole("alertdialog")).getByRole("button", { name: "Try again" }),
    ).toBeInTheDocument();

    answer(foundUpdate({}));
    await waitFor(() => expect(useUpdateStore.getState().checking).toBe(false));
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
  });

  it("says once a day, not at launch, for the automatic check", async () => {
    renderRoute("/settings", { api: mockApi() });
    const section = await updatesSection();
    expect(
      await within(section).findByText(/^Once a day, while PageLamp is open\./),
    ).toBeInTheDocument();
    expect(within(section).queryByText(/At launch/)).toBeNull();
  });
});

describe("database from another version", () => {
  it("offers the update that can open data saved by a newer PageLamp", async () => {
    const api = mockApi({ scenario: "update-available" });
    vi.spyOn(api, "status").mockRejectedValue(
      new ApiError("schema_too_new", "The database is at schema 4; this build reads 3."),
    );
    const { user } = renderRoute("/", { api });
    expect(
      await screen.findByRole("heading", { level: 1, name: "This data needs a newer PageLamp" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/nothing has been changed/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(
      await screen.findByText(`PageLamp ${MOCK_UPDATE_VERSION} is available.`),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Install and restart…" }));
    expect(
      await screen.findByRole("alertdialog", { name: `Install PageLamp ${MOCK_UPDATE_VERSION}?` }),
    ).toBeInTheDocument();
  });

  it("says so when no newer version is out yet", async () => {
    const api = mockApi();
    vi.spyOn(api, "status").mockRejectedValue(new ApiError("schema_too_new", "schema 4 > 3"));
    const { user } = renderRoute("/", { api });
    await user.click(await screen.findByRole("button", { name: "Check for updates" }));
    expect(
      await screen.findByText(/No newer version is available on your update channel yet/),
    ).toBeInTheDocument();
    // Still a way to get help.
    expect(screen.getByRole("button", { name: "Copy diagnostic report…" })).toBeInTheDocument();
  });

  it("says the same when the channel has no release with update information", async () => {
    const api = mockApi();
    vi.spyOn(api, "status").mockRejectedValue(new ApiError("schema_too_new", "schema 4 > 3"));
    vi.spyOn(api, "checkForUpdate").mockRejectedValue(new ApiError("not_found", "no release"));
    const { user } = renderRoute("/", { api });
    await user.click(await screen.findByRole("button", { name: "Check for updates" }));
    expect(
      await screen.findByText(/No newer version is available on your update channel yet/),
    ).toBeInTheDocument();
    expect(screen.queryByText("Couldn't check for updates.")).toBeNull();
  });

  it("points data too old to open at the backups", async () => {
    const api = mockApi();
    vi.spyOn(api, "status").mockRejectedValue(new ApiError("schema_too_old", "schema 1 < 3"));
    const reveal = vi.spyOn(api, "revealDataDir");
    const { user } = renderRoute("/", { api });
    expect(
      await screen.findByRole("heading", { level: 1, name: "This data is too old to open" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/pagelamp\.db\.v….bak/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show data folder" }));
    expect(reveal).toHaveBeenCalledTimes(1);
  });
});
