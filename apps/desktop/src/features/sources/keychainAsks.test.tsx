// macOS asks for the keychain's password before PageLamp may read what another program stored.
// Nobody is asked for something they didn't start: an automatic sync leaves the source out, and the
// app says that it waits, with the sync that asks. The same for an API key and Monday's note.

import { act, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createMockApi } from "@/api/mock";
import { SOURCE_ICAL } from "@/api/mock/fixtures";
import { renderRoute } from "@/test/render";

const SCENARIO = "keychain-asks";
const mock = (options = {}) =>
  createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: SCENARIO, ...options });

async function card(name: string): Promise<HTMLElement> {
  const item = (await screen.findByRole("heading", { name })).closest("li");
  if (!item) throw new Error(`no card for ${name}`);
  return item;
}

describe("a source the keychain asks about", () => {
  it("waits on Sources & sync, with the sync that asks; the others don't", async () => {
    const api = mock();
    const sync = vi.spyOn(api, "syncSource");
    const { user } = renderRoute("/sources", { api });
    const feed = await card("Course calendar");
    const note = await within(feed).findByRole("status");
    expect(note).toHaveTextContent("Waiting for you");
    expect(note).toHaveTextContent("Your Mac asks for your password before PageLamp may read this");
    expect(note).toHaveTextContent("or replace the address: then your Mac doesn't ask again");
    // In words beside the name too, and no "OK" there.
    expect(within(feed).getByText("Waiting")).toBeInTheDocument();
    expect(within(feed).queryByText("OK")).toBeNull();
    expect(await card("Demo Canvas")).not.toHaveTextContent("Waiting");
    expect(sync).not.toHaveBeenCalled();

    // It is the student's own sync of this source, which asks them as before.
    await user.click(within(feed).getByRole("button", { name: "Sync Course calendar now" }));
    await waitFor(() => expect(feed).not.toHaveTextContent("Waiting"));
    expect(sync).toHaveBeenCalledTimes(1);
    expect(sync.mock.calls[0]?.[0]).toBe(SOURCE_ICAL);
    expect(within(feed).getByText("OK")).toBeInTheDocument();
  });

  it("speaks of the token for Canvas, and hides an older error meanwhile", async () => {
    const api = mock();
    const status = api.status.bind(api);
    const sources = api.listSources.bind(api);
    const failed = { last_error: "It said no.", last_error_kind: "other" } as const;
    const canvas = (await sources()).find((s) => s.kind === "canvas");
    if (!canvas) throw new Error("no Canvas source");
    api.listSources = async () =>
      (await sources()).map((s) => (s.id === canvas.id ? { ...s, ...failed } : s));
    api.status = async () => ({ ...(await status()), waits_for_keychain: [canvas.id] });
    renderRoute("/sources", { api });
    const item = await card("Demo Canvas");
    await waitFor(() => expect(item).toHaveTextContent("before PageLamp may read this token"));
    expect(item).not.toHaveTextContent("The last sync didn't work");
    expect(item).not.toHaveTextContent("It said no.");
  });

  // Its token had expired before: that is no longer what keeps it from syncing.
  it("isn't said to be failing anywhere, whatever error it still carries", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "expired" });
    const status = api.status.bind(api);
    const before = await status();
    const canvas = before.sources.find((s) => s.last_error_kind === "auth_expired_or_revoked");
    const course = (await api.listCourses()).find((c) => c.course.source_id === canvas?.id);
    if (!canvas || !course) throw new Error("no course of a failing source");
    const first = renderRoute("/courses", { api });
    expect(await screen.findAllByText("Access expired")).not.toHaveLength(0);
    first.unmount();

    api.status = async () => ({ ...(await status()), waits_for_keychain: [canvas.id] });
    const { unmount } = renderRoute("/courses", { api });
    expect(await screen.findByText("Demo Canvas is waiting for you")).toBeInTheDocument();
    expect(await screen.findAllByText(course.course.code ?? "")).not.toHaveLength(0);
    expect(screen.queryByText("Access expired")).toBeNull();
    // It does need the student, but nothing failed.
    const pill = screen.getByRole("link", { name: /^Sync status: Needs attention\./ });
    expect(pill).not.toHaveClass("text-destructive");
    unmount();

    renderRoute(`/courses/${encodeURIComponent(course.course.id)}`, { api });
    await screen.findByRole("heading", { level: 1 });
    await screen.findByRole("link", { name: /^Sync status: Needs attention\./ });
    expect(screen.queryByText("Your access token has expired")).toBeNull();
  });

  it("is named on Courses, with the same sync", async () => {
    const api = mock();
    const sync = vi.spyOn(api, "syncSource");
    const { user } = renderRoute("/courses", { api });
    expect(await screen.findByText("Course calendar is waiting for you")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Sync Course calendar now" }));
    await waitFor(() => expect(sync).toHaveBeenCalledTimes(1));
    expect(sync.mock.calls[0]?.[0]).toBe(SOURCE_ICAL);
    await waitFor(() => expect(screen.queryByText(/is waiting for you/)).toBeNull());
  });

  it("is still there after an automatic sync, which says nothing else about it", async () => {
    const api = mock();
    renderRoute("/courses", { api });
    await screen.findByText("Course calendar is waiting for you");
    const run = await act(() => api.syncAll({ automatic: "unattended" }, () => {}));
    expect(run.results.find((r) => r.source_id === SOURCE_ICAL)?.ok ?? false).toBe(false);
    expect((await api.status()).waits_for_keychain).toEqual([SOURCE_ICAL]);
    expect((await api.listSources()).every((s) => !s.last_error_kind)).toBe(true);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("isn't there when nothing waits", async () => {
    renderRoute("/courses", { scenario: "demo" });
    await screen.findByRole("heading", { name: "Your courses" });
    expect(screen.queryByText(/is waiting for you/)).toBeNull();
  });
});

describe("an API key the keychain asks about", () => {
  it("is said on its row in Settings; the provider stays ready, and a new key ends it", async () => {
    const api = mock();
    renderRoute("/settings", { api });
    const row = (await screen.findByRole("heading", { name: "OpenAI" })).closest("li");
    if (!row) throw new Error("no row");
    expect(row).toHaveTextContent(
      "Your Mac asks for your password before PageLamp may read this key",
    );
    expect(row).toHaveTextContent("Ready");
    expect(row).not.toHaveTextContent("Key ending in");
    await api.updateModelProviderKey("openai", "sk-demo-111111111111118Rw4");
    expect((await api.aiStatus()).backends[0]?.problems).toEqual([]);
  });

  it("isn't read because Settings was opened: a click lists the models", async () => {
    const api = mock();
    const list = vi.spyOn(api, "listModels");
    const { user } = renderRoute("/settings", { api });
    const ASKS = "Your Mac asks for your password before PageLamp can list the models of OpenAI.";
    const show = await screen.findByRole("button", { name: "Show models of OpenAI" });
    // The line beside the button, and the select's description.
    expect(screen.getAllByText(new RegExp(ASKS))).toHaveLength(2);
    const select = screen.getByRole("combobox", { name: "Model for Study plans" });
    expect(select).toHaveAccessibleDescription(ASKS);
    await user.click(select);
    expect(await screen.findByRole("option", { name: ASKS })).toHaveAttribute("aria-disabled");
    // The model chosen before can still be seen, and nothing was read for all this.
    expect(screen.getByRole("option", { name: /^gpt-6-luna/ })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(list).not.toHaveBeenCalled();

    await user.click(show);
    await waitFor(() => expect(list).toHaveBeenCalledTimes(1));
    expect(list.mock.calls[0]?.[0]).toEqual({ kind: "provider", provider_id: "openai" });
    await waitFor(() => expect(screen.queryByText(new RegExp(ASKS))).toBeNull());
    await user.click(select);
    expect((await screen.findAllByRole("option")).length).toBeGreaterThan(2);
  });

  it("leaves Monday's note unwritten with one quiet line, and a click writes it", async () => {
    const api = mock();
    const write = vi.spyOn(api, "writeWeeklyNote");
    const { user } = renderRoute("/courses", { api });
    expect(
      await screen.findByText(/^Monday's note wasn't prepared: Your Mac asks for your password/),
    ).toBeInTheDocument();
    expect(write.mock.calls.map((call) => call[1].automatic)).toEqual([true]);
    expect(screen.queryByRole("alertdialog")).toBeNull();
    // Nothing was asked: the Monday is still free.
    expect((await api.startupTasks()).prepare_weekly_note).toBe(true);
    await user.click(await screen.findByRole("button", { name: /^Write my weekly note/ }));
    await screen.findByRole("article", { name: /^Weekly note for .+ to / });
    expect(screen.queryByText(/^Monday's note wasn't prepared/)).toBeNull();
  });
});

describe("on Linux, where it is a keyring that is locked", () => {
  const linux = () => {
    const api = mock();
    const updater = api.updaterStatus.bind(api);
    api.updaterStatus = async () => ({ ...(await updater()), platform: "linux" });
    return api;
  };

  it("the words speak of unlocking it, and of no Mac", async () => {
    const api = linux();
    const sources = renderRoute("/sources", { api });
    const feed = await card("Course calendar");
    await waitFor(() =>
      expect(feed).toHaveTextContent(
        "Your keyring is locked, so PageLamp couldn't read this feed address and didn't sync this source by itself. Sync now and unlock the keyring.",
      ),
    );
    expect(document.body).not.toHaveTextContent("Your Mac");
    sources.unmount();

    const courses = renderRoute("/courses", { api });
    await screen.findByText("Course calendar is waiting for you");
    expect(
      await screen.findByText(/^Your keyring is locked, so PageLamp couldn't read what it/),
    ).toBeInTheDocument();
    expect(
      await screen.findByText(
        /^Monday's note wasn't prepared: Your keyring is locked, so PageLamp can't read the API key\./,
      ),
    ).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("Your Mac");
    courses.unmount();

    renderRoute("/settings", { api });
    const row = (await screen.findByRole("heading", { name: "OpenAI" })).closest("li");
    await waitFor(() =>
      expect(row).toHaveTextContent("Your keyring is locked, so PageLamp can't read this key now."),
    );
    expect(
      screen.getAllByText(
        /Your keyring is locked\. PageLamp can list the models of OpenAI once you/,
      ),
    ).toHaveLength(2);
    expect(document.body).not.toHaveTextContent("Your Mac");
  });

  it("speaks of the token for Canvas", async () => {
    const api = linux();
    const status = api.status.bind(api);
    const canvas = (await api.listSources()).find((s) => s.kind === "canvas");
    api.status = async () => ({ ...(await status()), waits_for_keychain: [canvas?.id ?? ""] });
    renderRoute("/sources", { api });
    const item = await card("Demo Canvas");
    await waitFor(() => expect(item).toHaveTextContent("PageLamp couldn't read this token"));
  });
});
