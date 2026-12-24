import { act, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createMockApi } from "@/api/mock";
import { MOCK_REMINDER_CHECK_EVENT } from "@/api/mock/reminders";
import type { Reminder } from "@/api/reminders";
import { renderRoute, renderWithProviders } from "@/test/render";
import { RemindMeCard } from "./RemindMeCard";

function mockApi(options: Parameters<typeof createMockApi>[0] = {}) {
  return createMockApi({ latencyMs: 0, syncStepMs: 0, ...options });
}

async function remindersSection() {
  const heading = await screen.findByRole("heading", { level: 2, name: "Reminders" });
  const region = heading.closest("section");
  if (!region) throw new Error("no Reminders section");
  return region;
}

const REMIND_ME = "Keep PageLamp in the tray and start it at login";

describe("Settings → Reminders", () => {
  it("is off by default; turning it on shows the kinds and sends the one notice", async () => {
    const api = mockApi();
    const save = vi.spyOn(api, "setReminderSettings");
    const notice = vi.spyOn(api, "showRemindersOnNotice");
    const { user } = renderRoute("/settings", { api });
    const section = await remindersSection();

    const remindMe = await within(section).findByRole("switch", { name: REMIND_ME });
    expect(remindMe).not.toBeChecked();
    expect(within(section).queryByRole("switch", { name: "Your week" })).toBeNull();

    await user.click(remindMe);
    await waitFor(() => expect(notice).toHaveBeenCalledTimes(1));
    expect(notice).toHaveBeenCalledWith(
      "Reminders are on",
      "PageLamp will remind you here about deadlines and your week.",
    );
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ run_in_background: true }));
    expect(within(section).getByRole("switch", { name: "Deadlines coming up" })).toBeChecked();
    expect(within(section).getByRole("switch", { name: "Your week" })).toBeChecked();
    expect(within(section).getByRole("switch", { name: "Today's study plan" })).not.toBeChecked();
    // Whether notifications are allowed can't be read: say where to look.
    expect(within(section).getByText(/Not seeing reminders\?/)).toBeInTheDocument();
    const settings = vi.spyOn(api, "openNotificationSettings");
    await user.click(within(section).getByRole("button", { name: "Open notification settings" }));
    expect(settings).toHaveBeenCalled();

    // Another change keeps it on and sends no second notice.
    await user.click(within(section).getByRole("switch", { name: "Deadlines coming up" }));
    await waitFor(() =>
      expect(save).toHaveBeenLastCalledWith(
        expect.objectContaining({ run_in_background: true, deadline_soon: false }),
      ),
    );
    expect(notice).toHaveBeenCalledTimes(1);
  });

  it("saves the digest time when a valid time is left, and says what a valid one looks like", async () => {
    const api = mockApi();
    await api.setReminderSettings({ ...(await api.reminderSettings()), run_in_background: true });
    const save = vi.spyOn(api, "setReminderSettings");
    const { user } = renderRoute("/settings", { api });
    const section = await remindersSection();

    const time = await within(section).findByLabelText("Time for Your week");
    expect(time).toHaveValue("09:00");
    await user.clear(time);
    expect(within(section).getByText("Use a time like 09:00.")).toBeInTheDocument();
    expect(time).toHaveAttribute("aria-invalid", "true");
    await user.type(time, "07:30");
    await user.tab();
    await waitFor(() =>
      expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ digest_time: "07:30" })),
    );
    expect((await api.reminderSettings()).digest_time).toBe("07:30");
  });

  it("tells a login item that is turned off in the system's settings from one that isn't there", async () => {
    const OFF = /Starting at login is turned off in your system's settings/;
    const MISSING =
      /isn't among the programs that start when you log in.+turn this off and on again/;
    for (const [missing, says, not] of [
      [false, OFF, MISSING],
      [true, MISSING, OFF],
    ] as const) {
      const api = mockApi();
      await api.setReminderSettings({ ...(await api.reminderSettings()), run_in_background: true });
      api.backgroundStatus = async () => ({
        run_in_background: true,
        tray: true,
        tray_unavailable: false,
        login_item: false,
        must_move: false,
        login_item_missing: missing,
      });
      const { unmount } = renderRoute("/settings", { api });
      const section = await remindersSection();
      expect(await within(section).findByText(says)).toBeInTheDocument();
      expect(within(section).queryByText(not)).toBeNull();
      unmount();
    }
  });

  it("asks to move PageLamp to Applications when it runs from its disk image", async () => {
    const api = mockApi({ scenario: "reminders-from-image" });
    const { user } = renderRoute("/settings", { api });
    const section = await remindersSection();
    const MOVE =
      /hasn't been moved to your Applications folder yet, so it can't start when you log in\. Quit/;
    const remindMe = await within(section).findByRole("switch", { name: REMIND_ME });
    expect(within(section).queryByText(MOVE)).toBeNull();
    await user.click(remindMe);
    // On all the same: it reminds while it runs.
    expect(await within(section).findByText(MOVE)).toBeInTheDocument();
    expect(remindMe).toBeChecked();
    expect(within(section).queryByText(/turned off in your system's settings/)).toBeNull();
    await user.click(remindMe);
    await waitFor(() => expect(within(section).queryByText(MOVE)).toBeNull());
  });

  it("says when this system can't show a tray icon", async () => {
    renderRoute("/settings", { scenario: "reminders-no-tray" });
    const section = await remindersSection();
    expect(
      await within(section).findByText(
        /The tray isn't available on this system; install libayatana-appindicator3-1/,
      ),
    ).toBeInTheDocument();
  });
});

describe("onboarding: Remind me", () => {
  it("turns running in the background on with Yes, and says where to change it", async () => {
    const api = mockApi();
    const notice = vi.spyOn(api, "showRemindersOnNotice");
    const { user } = renderWithProviders(<RemindMeCard />, { api });
    await user.click(await screen.findByRole("button", { name: "Yes, remind me" }));
    const answered = await screen.findByRole("status");
    expect(answered).toHaveTextContent(
      "PageLamp will remind you. You can change this in Settings → Reminders.",
    );
    // It replaces the buttons, so it takes the focus.
    expect(answered).toHaveFocus();
    expect((await api.reminderSettings()).run_in_background).toBe(true);
    expect(notice).toHaveBeenCalledTimes(1);
  });

  it("puts the focus on the error when the answer couldn't be saved", async () => {
    const api = mockApi();
    vi.spyOn(api, "setReminderSettings").mockRejectedValue(new Error("disk full"));
    const { user } = renderWithProviders(<RemindMeCard />, { api });
    await user.click(await screen.findByRole("button", { name: "Yes, remind me" }));
    expect(await screen.findByRole("alert")).toHaveFocus();
  });

  it("says to move PageLamp too, when it was opened from its disk image", async () => {
    const { user } = renderWithProviders(<RemindMeCard />, {
      api: mockApi({ scenario: "reminders-from-image" }),
    });
    await user.click(await screen.findByRole("button", { name: "Yes, remind me" }));
    const answer = await screen.findByRole("status");
    await waitFor(() =>
      expect(answer).toHaveTextContent(
        /^PageLamp will remind you\. .+Quit PageLamp, move it there and open it from there\.$/,
      ),
    );
    expect(answer).toHaveFocus();
  });

  it("leaves it off with Not now, and sends no notification", async () => {
    const api = mockApi();
    const notice = vi.spyOn(api, "showRemindersOnNotice");
    const { user } = renderWithProviders(<RemindMeCard />, { api });
    await user.click(await screen.findByRole("button", { name: "Not now" }));
    expect(await screen.findByRole("status")).toHaveTextContent(
      "No reminders. You can turn them on in Settings → Reminders.",
    );
    expect((await api.reminderSettings()).run_in_background).toBe(false);
    expect(notice).not.toHaveBeenCalled();
  });
});

describe("reminder delivery", () => {
  it("shows nothing until the student said Remind me", async () => {
    const api = mockApi({ scenario: "reminders-due" });
    const show = vi.spyOn(api, "showReminders");
    const due = vi.spyOn(api, "dueReminders");
    renderRoute("/courses", { api });
    await screen.findByRole("heading", { level: 1 });
    act(() => {
      window.dispatchEvent(new Event(MOCK_REMINDER_CHECK_EVENT));
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(due).not.toHaveBeenCalled();
    expect(show).not.toHaveBeenCalled();
  });

  it("shows what is due at launch, worded, and each reminder only once", async () => {
    const api = mockApi({ scenario: "reminders-due" });
    await api.setReminderSettings({ ...(await api.reminderSettings()), run_in_background: true });
    const show = vi.spyOn(api, "showReminders");
    const due = vi.spyOn(api, "dueReminders");
    renderRoute("/courses", { api });

    await waitFor(() => expect(show).toHaveBeenCalledTimes(1));
    const [shown] = show.mock.calls[0] ?? [];
    expect(shown?.map((n) => n.id)).toEqual([
      "deadline_soon:demo-ps3:24",
      "weekly_digest:2026-W40",
    ]);
    expect(shown?.[0]?.title).toMatch(/^[A-Z]+\d+: Problem set 3$/);
    expect(shown?.[1]).toMatchObject({
      title: "Your week in PageLamp",
      body: "2 deadlines in the next 7 days",
    });

    // The shell asks again: nothing new is due, so nothing is shown twice.
    act(() => {
      window.dispatchEvent(new Event(MOCK_REMINDER_CHECK_EVENT));
    });
    await waitFor(() => expect(due).toHaveBeenCalledTimes(2));
    expect(show).toHaveBeenCalledTimes(1);
  });
});

describe("reminders while they're off: the catch-up card", () => {
  async function card() {
    return screen.findByRole("region", { name: "Since you last opened PageLamp" });
  }

  it("lists what came due, and Got it marks them all shown", async () => {
    const api = mockApi({ scenario: "reminders-due" });
    const mark = vi.spyOn(api, "markRemindersShown");
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    expect(within(region).getByText(/^[A-Z]+\d+: Problem set 3$/)).toBeInTheDocument();
    expect(within(region).getByText("Your week in PageLamp")).toBeInTheDocument();

    expect(
      within(region).getByRole("link", { name: "Get these as notifications" }),
    ).toHaveAttribute("href", "/settings#reminders");

    await user.click(within(region).getByRole("button", { name: "Got it" }));
    expect(mark).toHaveBeenCalledWith(["deadline_soon:demo-ps3:24", "weekly_digest:2026-W40"]);
    expect(screen.queryByRole("region", { name: "Since you last opened PageLamp" })).toBeNull();
    // The card went with the focused button: the page's heading takes the focus.
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 })).toHaveFocus());
    expect((await api.startupTasks()).due_reminders).toEqual([]);
  });

  it("opens a deadline's course and marks only that one", async () => {
    const api = mockApi({ scenario: "reminders-due" });
    const mark = vi.spyOn(api, "markRemindersShown");
    const { user, router } = renderRoute("/courses", { api });
    const region = await card();
    const [open] = within(region).getAllByRole("link", { name: /^Open [A-Z]+\d+: Problem set 3$/ });
    if (!open) throw new Error("no Open link");
    await user.click(open);
    expect(mark).toHaveBeenCalledWith(["deadline_soon:demo-ps3:24"]);
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/courses\/.+/));
  });

  it("keeps the focus in the card when an Open on this page leaves other rows", async () => {
    const { user } = renderRoute("/courses", { scenario: "reminders-due" });
    const region = await card();
    await user.click(within(region).getByRole("link", { name: /^Open Your week in PageLamp$/ }));
    await waitFor(() =>
      expect(within(region).getByText("Since you last opened PageLamp")).toHaveFocus(),
    );
  });

  it("isn't brought back by turning reminders off after a launch with them on", async () => {
    const api = mockApi({ scenario: "reminders-due" });
    await api.setReminderSettings({ ...(await api.reminderSettings()), run_in_background: true });
    const { user } = renderRoute("/settings", { api });
    // Sent at the launch; the student has read them.
    await user.click(within(await card()).getByRole("button", { name: "Got it" }));
    const on = await screen.findByRole("switch", {
      name: "Keep PageLamp in the tray and start it at login",
    });
    await waitFor(() => expect(on).toBeChecked());
    await user.click(on);
    await waitFor(() => expect(on).not.toBeChecked());
    expect(screen.queryByRole("region", { name: "Since you last opened PageLamp" })).toBeNull();
  });
});

describe("reminders while they're on: the card with what may not have been seen", () => {
  const TITLE = "Since you last opened PageLamp";
  const card = () => screen.findByRole("region", { name: TITLE });
  const noCard = () => expect(screen.queryByRole("region", { name: TITLE })).toBeNull();

  async function on(options: Parameters<typeof createMockApi>[0] = { scenario: "reminders-due" }) {
    const api = mockApi(options);
    await api.setReminderSettings({ ...(await api.reminderSettings()), run_in_background: true });
    return api;
  }
  const QUIZ: Reminder = {
    id: "deadline_soon:24h:quiz@1",
    kind: "deadline_soon",
    local_time: "2026-10-01T12:00",
    time_zone: "UTC",
    fire_at: "2026-10-01T12:00:00Z",
    title: "Quiz 4",
    course_code: "DEMO101",
    due_at: "2026-10-02T12:00:00Z",
    hours_before: 24,
  };

  it("lists what was sent, and Got it takes it all away for good", async () => {
    const api = await on();
    const seen = vi.spyOn(api, "markRemindersSeen");
    const shown = vi.spyOn(api, "markRemindersShown");
    const { user, unmount } = renderRoute("/courses", { api });
    const region = await card();
    expect(within(region).getByText(/^[A-Z]+\d+: Problem set 3$/)).toBeInTheDocument();
    expect(within(region).getByText("Your week in PageLamp")).toBeInTheDocument();
    // They were refused, perhaps: the way to the system's settings is there.
    expect(
      within(region).getByRole("link", { name: "Not seeing these as notifications?" }),
    ).toHaveAttribute("href", "/settings#reminders");
    expect(within(region).queryByText("Get these as notifications")).toBeNull();

    await user.click(within(region).getByRole("button", { name: "Got it" }));
    expect(seen).toHaveBeenCalledWith(["deadline_soon:demo-ps3:24", "weekly_digest:2026-W40"]);
    expect(shown).not.toHaveBeenCalled();
    noCard();
    expect(await api.unseenReminders()).toEqual([]);
    unmount();
    renderRoute("/courses", { api });
    await screen.findByRole("heading", { level: 1 });
    await new Promise((resolve) => setTimeout(resolve, 50));
    noCard();
  });

  it("opens a deadline's course and takes only that one away", async () => {
    const api = await on();
    const seen = vi.spyOn(api, "markRemindersSeen");
    const { user, router } = renderRoute("/courses", { api });
    const [open] = within(await card()).getAllByRole("link", { name: /^Open .+: Problem set 3$/ });
    if (!open) throw new Error("no Open link");
    await user.click(open);
    expect(seen).toHaveBeenCalledWith(["deadline_soon:demo-ps3:24"]);
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/courses\/.+/));
    expect((await api.unseenReminders()).map((r) => r.id)).toEqual(["weekly_digest:2026-W40"]);
  });

  it("isn't there while nothing was missed, and comes as the student returns to the window", async () => {
    const api = await on({});
    const unseen = vi.spyOn(api, "unseenReminders").mockResolvedValue([]);
    renderRoute("/courses", { api });
    await screen.findByRole("heading", { level: 1 });
    await waitFor(() => expect(unseen).toHaveBeenCalledTimes(1));
    noCard();
    // Sent while the window was in the tray.
    unseen.mockResolvedValue([QUIZ]);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(within(await card()).getByText("DEMO101: Quiz 4")).toBeInTheDocument();
  });

  it("shows the five nearest and says how many more; Got it takes all of them away", async () => {
    const api = await on({});
    const digest: Reminder = {
      id: "weekly_digest:2026-10-05",
      kind: "weekly_digest",
      local_time: "2026-10-05T09:00",
      time_zone: "UTC",
      fire_at: "2026-10-05T09:00:00Z",
      count: 7,
    };
    const quiz = (n: number): Reminder => ({
      ...QUIZ,
      id: `deadline_soon:24h:quiz-${n}@${n}`,
      title: `Quiz ${n}`,
      due_at: `2026-10-0${n}T12:00:00Z`,
    });
    // As they were sent, not as they are due.
    const all = [digest, ...[7, 2, 5, 1, 4, 3, 6].map(quiz)];
    vi.spyOn(api, "unseenReminders").mockResolvedValue(all);
    const seen = vi.spyOn(api, "markRemindersSeen").mockResolvedValue();
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    expect(
      within(region)
        .getAllByText(/^DEMO101: Quiz/)
        .map((e) => e.textContent),
    ).toEqual([1, 2, 3, 4, 5].map((n) => `DEMO101: Quiz ${n}`));
    expect(within(region).queryByText("Your week in PageLamp")).toBeNull();
    expect(
      within(region).getByRole("link", { name: "and 3 more, under Deadlines" }),
    ).toHaveAttribute("href", "/deadlines");
    await user.click(within(region).getByRole("button", { name: "Got it" }));
    expect([...(seen.mock.calls[0]?.[0] ?? [])].sort()).toEqual(all.map((r) => r.id).sort());
    noCard();
  });

  it("looks again when a deadline is ticked off", async () => {
    const api = await on({});
    const unseen = vi.spyOn(api, "unseenReminders");
    const { user } = renderRoute("/courses", { api });
    const [box] = await screen.findAllByRole("checkbox");
    if (!box) throw new Error("no deadline to tick");
    const before = unseen.mock.calls.length;
    await user.click(box);
    await waitFor(() => expect(unseen.mock.calls.length).toBeGreaterThan(before));
  });

  it("stays when reminders are turned off, each only once", async () => {
    // Due at the launch with reminders off, then sent as they were on for a while.
    const api = mockApi({ scenario: "reminders-due" });
    renderRoute("/courses", { api });
    const region = await card();
    expect(within(region).getAllByRole("listitem")).toHaveLength(2);
    const due = await api.dueReminders();
    vi.spyOn(api, "unseenReminders").mockResolvedValue(due);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(api.unseenReminders).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(within(await card()).getAllByRole("listitem")).toHaveLength(2);
    expect(
      within(await card()).getByRole("link", { name: "Get these as notifications" }),
    ).toBeInTheDocument();
  });
});
