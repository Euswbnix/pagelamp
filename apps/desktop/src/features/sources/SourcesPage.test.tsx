import { act, configure, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ApiError, toApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { queryKeys } from "@/api/queries";
import type { SourceRemovalPreview, SyncEvent } from "@/api/types";
import i18n from "@/i18n";
import { useSyncStore } from "@/stores/sync";
import { useUiStore } from "@/stores/ui";
import { clickTwice } from "@/test/clickTwice";
import { holdBack } from "@/test/holdBack";
import { renderRoute } from "@/test/render";

// The mock adds a fixed 500 ms to token/feed validation; leave headroom on slow CI machines.
// (Per-file setting: Vitest isolates each test file.)
configure({ asyncUtilTimeout: 3000 });

// Synthetic values only. The mock accepts tokens of 8+ characters without "expired".
const NEW_TOKEN = "demo-replacement-token-7f3a91";
const CANVAS = "canvas:canvas.demo.test";

function storageDump(): string {
  const entries: string[] = [];
  for (let i = 0; i < localStorage.length; i++) {
    const key = localStorage.key(i) ?? "";
    entries.push(`${key}=${localStorage.getItem(key)}`);
  }
  return entries.join("\n");
}

describe("SourcesPage", () => {
  it("lists the demo sources with their kind, settings and status", async () => {
    renderRoute("/sources");

    expect(
      await screen.findByRole("heading", { level: 1, name: "Sources & sync" }),
    ).toBeInTheDocument();
    expect(screen.getAllByRole("heading", { level: 1 })).toHaveLength(1);
    await waitFor(() =>
      expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual([
        "Course folder",
        "Course calendar",
        "Demo Canvas",
      ]),
    );
    expect(screen.getByText("/Users/demo/Documents/Courses")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "https://canvas.demo.test" })).toBeInTheDocument();
    expect(screen.getByText("Private feed address (stored in your keychain)")).toBeInTheDocument();
    expect(screen.getAllByText("OK")).toHaveLength(3);
    expect(
      screen.getByRole("button", { name: "Replace token for Demo Canvas" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Replace feed address for Course calendar" }),
    ).toBeInTheDocument();
    // Folder sources have no secret to replace.
    expect(screen.queryByRole("button", { name: /Replace .* for Course folder/ })).toBeNull();
    expect(screen.getByText(/keeps your courses on this computer/)).toBeInTheDocument();
  });

  it("says which Canvas account a source is connected as", async () => {
    renderRoute("/sources");
    const canvas = (await screen.findByRole("heading", { level: 2, name: "Demo Canvas" })).closest(
      "[data-slot=card]",
    );
    if (!(canvas instanceof HTMLElement)) throw new Error("no Canvas card");
    expect(within(canvas).getByText("Canvas · Connected as Demo Student")).toBeInTheDocument();
    // Other kinds just name the kind.
    const folder = screen
      .getByRole("heading", { level: 2, name: "Course folder" })
      .closest("[data-slot=card]");
    if (!(folder instanceof HTMLElement)) throw new Error("no folder card");
    expect(within(folder).queryByText(/Connected as/)).toBeNull();
  });

  it("leaves out the account for Canvas sources added before it was recorded", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const sources = await api.listSources();
    api.listSources = async () =>
      sources.map((s) =>
        s.kind === "canvas" ? { ...s, config: { base_url: s.config.base_url } } : s,
      );
    renderRoute("/sources", { api });
    const canvas = (await screen.findByRole("heading", { level: 2, name: "Demo Canvas" })).closest(
      "[data-slot=card]",
    );
    if (!(canvas instanceof HTMLElement)) throw new Error("no Canvas card");
    expect(within(canvas).getByText("Canvas")).toBeInTheDocument();
    expect(within(canvas).queryByText(/Connected as/)).toBeNull();
  });

  it("shows a skeleton while loading", async () => {
    renderRoute("/sources", { latencyMs: 20 });
    expect(screen.getByText("Loading your sources…")).toBeInTheDocument();
    expect(
      await screen.findByRole("heading", { level: 2, name: "Demo Canvas" }),
    ).toBeInTheDocument();
    expect(screen.queryByText("Loading your sources…")).not.toBeInTheDocument();
  });

  it("shows an error with a retry when the sources can't be loaded", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const listSources = api.listSources;
    let fail = true;
    api.listSources = () =>
      fail ? Promise.reject(new ApiError("internal", "Database is locked")) : listSources();
    const { user } = renderRoute("/sources", { api });

    expect(await screen.findByText("Something went wrong")).toBeInTheDocument();
    expect(screen.getByText("Database is locked")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(
      await screen.findByRole("heading", { level: 2, name: "Demo Canvas" }),
    ).toBeInTheDocument();
  });

  it("shows the token-expired callout, and replacing the token clears the error", async () => {
    const { user, queryClient } = renderRoute("/sources", { scenario: "expired" });

    // The callout title and the card's status badge.
    expect(await screen.findAllByText("Access expired")).toHaveLength(2);
    expect(
      screen.getByText(
        "Your Canvas token has expired or was revoked. Create a new one in Canvas (Account → Settings → Approved Integrations → + New Access Token) and replace it here.",
      ),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Replace token for Demo Canvas" }));
    const dialog = await screen.findByRole("dialog", { name: "Replace token" });
    expect(
      within(dialog).getByText(
        "Personal access tokens are for your own use only, and they expire — Canvas shows the maximum when you create one (often 30–90 days).",
      ),
    ).toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("New access token"), NEW_TOKEN);
    await user.click(within(dialog).getByRole("button", { name: "Replace" }));

    expect(await screen.findByText("Token replaced for Demo Canvas")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() => expect(screen.queryByText("Access expired")).not.toBeInTheDocument());
    // The button that opened the dialog went away with the callout: focus lands on the h1.
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Sources & sync" })).toHaveFocus(),
    );

    // The token was handed to the backend and kept nowhere else.
    expect(document.body.innerHTML).not.toContain(NEW_TOKEN);
    expect(storageDump()).not.toContain(NEW_TOKEN);
    await waitFor(() =>
      expect(
        JSON.stringify(
          queryClient
            .getMutationCache()
            .getAll()
            .map((m) => m.state.variables),
        ),
      ).not.toContain(NEW_TOKEN),
    );
  });

  it("says plainly that a sync is already running when 'Sync now' can't start one", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "expired" });
    const realSyncAll = api.syncAll;
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    api.syncAll = async (req, onEvent: (event: SyncEvent) => void) => {
      await gate;
      return realSyncAll(req, onEvent);
    };
    const { user } = renderRoute("/sources", { api });
    // This window's own sync is in the way (the student's here; it could be an automatic one).
    await user.click(await screen.findByRole("button", { name: "Sync all" }));

    await user.click(screen.getByRole("button", { name: "Replace token for Demo Canvas" }));
    const dialog = await screen.findByRole("dialog", { name: "Replace token" });
    await user.type(within(dialog).getByLabelText("New access token"), NEW_TOKEN);
    await user.click(within(dialog).getByRole("button", { name: "Replace" }));
    await user.click(await screen.findByRole("button", { name: "Sync now" }));

    // Not "(maybe from the command line)": it is this window's.
    expect(
      await screen.findByText("A sync is already running. Try again when it finishes."),
    ).toBeInTheDocument();
    release();
  });

  it("doesn't show a stopped source as syncing while an automatic sync is only on its way", async () => {
    const { user } = renderRoute("/sources");
    const canvas = (await screen.findByRole("heading", { level: 2, name: "Demo Canvas" })).closest(
      "li",
    ) as HTMLElement;
    // The student's sync was stopped in Canvas: its row stays, unfinished.
    act(() => {
      const store = useSyncStore.getState();
      store.begin(1);
      store.apply({ type: "source_started", source_id: CANVAS, label: "Demo Canvas" });
      store.finish(null, new ApiError("cancelled", "Cancelled"));
    });
    // PageLamp starts one by itself; nothing has come back from it yet.
    act(() => useSyncStore.getState().begin(null, null, "unattended"));
    expect(within(canvas).queryByText("Syncing")).toBeNull();
    expect(within(canvas).queryByText("Syncing…")).toBeNull();

    // "Hide" takes away the stopped run's result, not the run in flight.
    await user.click(screen.getByRole("button", { name: "Hide sync results" }));
    expect(useSyncStore.getState()).toMatchObject({ running: true, automatic: "unattended" });
    act(() => useSyncStore.getState().finish(null, new ApiError("busy", "Synthetic refusal")));
  });

  it("keeps the replace dialog open and explains a rejected token", async () => {
    const { user } = renderRoute("/sources", { scenario: "expired" });
    await user.click(await screen.findByRole("button", { name: "Replace token for Demo Canvas" }));
    const dialog = await screen.findByRole("dialog", { name: "Replace token" });

    await user.click(within(dialog).getByRole("button", { name: "Replace" }));
    expect(within(dialog).getByText("Paste the new token first.")).toBeInTheDocument();

    await user.type(within(dialog).getByLabelText("New access token"), "demo-token-expired-01");
    await user.click(within(dialog).getByRole("button", { name: "Replace" }));
    expect(
      await within(dialog).findByText(
        "Canvas didn't accept this token. It may have expired or been revoked — create a new one and try again.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("describes other source errors by kind, with the backend's text under Technical details", async () => {
    const { user } = renderRoute("/sources", { scenario: "error" });
    expect(await screen.findByText("The last sync didn't work")).toBeInTheDocument();
    expect(screen.getByText("Not found")).toBeInTheDocument();
    const raw = "Folder /Users/demo/Documents/Courses was not found.";
    expect(screen.queryByText(raw)).not.toBeInTheDocument();

    const details = screen.getByRole("button", { name: "Technical details for Course folder" });
    expect(details).toHaveTextContent("Technical details");
    await user.click(details);
    expect(details).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText(raw).closest("[lang]")).toHaveAttribute("lang", "en");
    await user.click(
      screen.getByRole("button", { name: "Copy technical details for Course folder" }),
    );
    expect(await navigator.clipboard.readText()).toBe(raw);
  });

  it("keeps the backend's text behind Technical details in Chinese too", async () => {
    useUiStore.setState({ locale: "zh-CN" });
    await i18n.changeLanguage("zh-CN");
    const { user } = renderRoute("/sources", { scenario: "error" });
    expect(await screen.findByText("上次同步没有成功")).toBeInTheDocument();
    const raw = "Folder /Users/demo/Documents/Courses was not found.";
    expect(screen.queryByText(raw)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "技术详情：Course folder" }));
    expect(screen.getByText(raw)).toBeInTheDocument();
  });

  it("wraps a long source label so the status badge stays on the card", async () => {
    const label =
      "University of Example — Canvas (Faculty of Arts & Science, St. George campus, all sections)";
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    await api.addFolderSource("/Users/demo/Documents/Long", null, label);
    // A source that has never synced makes an automatic sync due; this is about its "New" badge.
    await api.setSyncPrefs({ auto_sync: "off" });
    renderRoute("/sources", { api });

    const heading = await screen.findByRole("heading", { level: 2, name: label });
    // jsdom has no layout, so pin what does it: the title (the header grid's first column) may
    // shrink below the label's width, and the label wraps at any character instead of running on.
    expect(heading.closest('[data-slot="card-title"]')).toHaveClass("min-w-0");
    expect(heading).toHaveClass("min-w-0", "[overflow-wrap:anywhere]");
    expect(heading).not.toHaveClass("truncate");
    // The badge is in the same header, in the action column.
    const header = heading.closest('[data-slot="card-header"]') as HTMLElement;
    const action = header.querySelector('[data-slot="card-action"]') as HTMLElement;
    expect(within(action).getByText("New")).toBeInTheDocument();
  });

  it("removes a source after confirmation", async () => {
    const { user } = renderRoute("/sources");
    // What it said in an earlier sync goes with it.
    act(() =>
      useSyncStore.getState().keepWarnings({
        sourceId: "ical:demo-calendar",
        label: "Course calendar",
        warnings: ["Said once"],
      }),
    );

    await user.click(await screen.findByRole("button", { name: "Remove Course calendar" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove Course calendar?" });
    // A feed only brings deadlines and events; it never creates courses.
    expect(within(dialog).getByText(/the deadlines and events synced from it/)).toBeInTheDocument();
    expect(within(dialog).getByText(/its stored feed address/)).toBeInTheDocument();
    expect(within(dialog).getByText(/Your courses aren't affected/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Remove source" }));

    expect(await screen.findByText("Removed Course calendar")).toBeInTheDocument();
    expect(useSyncStore.getState().earlier).toEqual({});
    await waitFor(() =>
      expect(
        screen.queryByRole("heading", { level: 2, name: "Course calendar" }),
      ).not.toBeInTheDocument(),
    );
    expect(screen.getAllByRole("heading", { level: 2 })).toHaveLength(2);
    // The Remove button went away with its card, so focus moves to the page heading.
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Sources & sync" })).toHaveFocus(),
    );
  });

  /** The question before removing the demo Canvas source, with `change` made to its preview. */
  async function askRemoveCanvas(change: Partial<SourceRemovalPreview> | Error = {}) {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const preview = api.sourceRemovalPreview;
    const asked = vi.spyOn(api, "sourceRemovalPreview").mockImplementation(async (id) => {
      if (change instanceof Error) throw change;
      return { ...(await preview(id)), ...change };
    });
    const { user, queryClient } = renderRoute("/sources", { api });
    await user.click(await screen.findByRole("button", { name: "Remove Demo Canvas" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove Demo Canvas?" });
    const remove = () => user.click(within(dialog).getByRole("button", { name: "Remove source" }));
    return { user, dialog, api, asked, remove, queryClient };
  }
  const FILES = { downloaded_files: 3, downloaded_bytes: 4_500_000 };

  it("says before removing Canvas that its download folders go to the Trash, own files too", async () => {
    const { dialog } = await askRemoveCanvas(FILES);
    expect(
      await within(dialog).findByText(
        "The download folders of its courses go to the Trash with everything in them: 3 files (4.5 MB), including any you put there yourself.",
      ),
    ).toBeInTheDocument();
    expect(within(dialog).queryByText(/another source|is a link|Windows/)).toBeNull();
    // Except what the student kept when removing a course.
    expect(
      within(dialog).getByText(
        /Files you chose to keep from removed courses stay in the data folder\./,
      ),
    ).toBeInTheDocument();
    expect(within(dialog).getByText(/Nothing in Canvas changes/)).toBeInTheDocument();
  });

  it("says when not every file could be counted", async () => {
    const folders = { uncounted_folders: ["STA256-205", "PHS150-150"] };
    const { dialog, api, queryClient } = await askRemoveCanvas({ ...FILES, ...folders });
    expect(
      await within(dialog).findByText(
        "The download folders of its courses go to the Trash with everything in them: at least 3 files (4.5 MB), including any you put there yourself.",
      ),
    ).toBeInTheDocument();
    const more =
      "Not everything in STA256-205 and PHS150-150 could be read, so there may be more files.";
    expect(within(dialog).getByText(more)).toBeInTheDocument();
    vi.spyOn(api, "sourceRemovalPreview").mockResolvedValue({
      downloaded_files: 0,
      downloaded_bytes: 0,
      shared_folders: [],
      linked_folders: [],
      ...folders,
    });
    await act(() => queryClient.invalidateQueries({ queryKey: ["source-removal-preview"] }));
    expect(
      await within(dialog).findByText(
        "The download folders of its courses go to the Trash with everything in them, including any files you put there yourself.",
      ),
    ).toBeInTheDocument();
    expect(within(dialog).getByText(more)).toBeInTheDocument();
  });

  it("counts the files again when the student comes back to the window", async () => {
    const { dialog, asked } = await askRemoveCanvas(FILES);
    expect(await within(dialog).findByText(/ 3 files \(4\.5 MB\)/)).toBeInTheDocument();
    asked.mockResolvedValue({
      downloaded_files: 4,
      downloaded_bytes: 4_500_000,
      uncounted_folders: [],
      shared_folders: [],
      linked_folders: [],
    });
    // (The mock's window is the browser's.)
    act(() => void window.dispatchEvent(new Event("focus")));
    expect(await within(dialog).findByText(/ 4 files \(4\.5 MB\)/)).toBeInTheDocument();
  });

  it("says on Windows what to answer when it asks about a folder that goes to the Trash", async () => {
    document.documentElement.dataset.platform = "windows";
    try {
      const { dialog, queryClient, asked } = await askRemoveCanvas(FILES);
      const note = /^If Windows asks whether to delete a folder permanently, answer No: /;
      expect(within(dialog).getByText(note)).toBeInTheDocument();
      expect(await within(dialog).findByText(/ 3 files /)).toBeInTheDocument();
      expect(within(dialog).getByText(note)).toBeInTheDocument();
      asked.mockResolvedValue({
        downloaded_files: 0,
        downloaded_bytes: 0,
        uncounted_folders: [],
        shared_folders: ["STA256-205"],
        linked_folders: [],
      });
      await act(() => queryClient.invalidateQueries({ queryKey: ["source-removal-preview"] }));
      await waitFor(() => expect(within(dialog).queryByText(note)).toBeNull());
    } finally {
      delete document.documentElement.dataset.platform;
    }
  });

  it("names the folders that stay: another source's, and links", async () => {
    const { dialog } = await askRemoveCanvas({
      downloaded_files: 0,
      downloaded_bytes: 0,
      shared_folders: ["STA256-205"],
      linked_folders: ["PHS150-150", "PHS190-190"],
    });
    expect(
      await within(dialog).findByText(
        "The folder STA256-205 stays where it is as long as a course of another source uses it. A removed course still counts until its data is deleted.",
      ),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText(
        "PHS150-150 and PHS190-190 are links to folders somewhere else. They stay as they are, with the files there.",
      ),
    ).toBeInTheDocument();
    // Nothing goes to the Trash then.
    expect(within(dialog).queryByText(/go to the Trash/)).toBeNull();
  });

  it("says the same without a count when the files can't be counted", async () => {
    const { dialog, asked, remove } = await askRemoveCanvas(
      new ApiError("internal", "Synthetic failure"),
    );
    await waitFor(() => expect(asked).toHaveBeenCalled());
    expect(
      within(dialog).getByText(
        "The download folders of its courses go to the Trash with everything in them, including any files you put there yourself.",
      ),
    ).toBeInTheDocument();
    // The question doesn't wait for the count.
    await remove();
    expect(await screen.findByText("Removed Demo Canvas")).toBeInTheDocument();
  });

  it("says where each folder is after removing Canvas, until the student closes it", async () => {
    const { user, dialog, api, asked, remove } = await askRemoveCanvas(FILES);
    const path = (name: string) => `~/PageLamp/files/${name}`;
    const real = api.removeSource;
    const { held, arrive } = holdBack();
    vi.spyOn(api, "removeSource").mockImplementation(async (id) => {
      await held;
      await real(id);
      return {
        folders: [
          { name: "DEMO101-101", outcome: "in_trash", path: null },
          { name: "DEMO102-102", outcome: "kept", path: path("DEMO102-102 (kept)") },
          { name: "DEMO103-103", outcome: "not_moved", path: path("DEMO103-103") },
          { name: "DEMO104-104", outcome: "link", path: path("DEMO104-104") },
          { name: "DEMO105-105", outcome: "shared", path: path("DEMO105-105") },
          { name: "DEMO106-106", outcome: "not_copied", path: path("DEMO106-106") },
          { name: "files", outcome: "unreadable", path: "~/PageLamp/files" },
        ],
        secret_left: false,
        backup_left: false,
      };
    });
    await within(dialog).findByText(/3 files/);
    const before = asked.mock.calls.length;
    await remove();
    // Closing it now would hide what happened to the folders.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await user.keyboard("{Escape}");
    expect(screen.getByRole("alertdialog")).toBe(dialog);
    await arrive();

    const result = await screen.findByRole("alertdialog", { name: "Demo Canvas was removed" });
    expect(within(result).getByText("Where its download folders are now:")).toBeInTheDocument();
    expect(
      within(result)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual([
      "DEMO101-101 in the Trash",
      "DEMO102-102 kept at ~/PageLamp/files/DEMO102-102 (kept)",
      "DEMO103-103 couldn't be moved (a file in it may be open), so it's still at ~/PageLamp/files/DEMO103-103",
      "DEMO104-104 a link, left as it is at ~/PageLamp/files/DEMO104-104",
      "DEMO105-105 left at ~/PageLamp/files/DEMO105-105 as long as a course of another source uses it",
      "DEMO106-106 left at ~/PageLamp/files/DEMO106-106, as a course of another source uses it. The files you chose to keep couldn't be copied out of it, so copy them yourself",
      "files couldn't be read (is its disk connected?), so nothing in it was moved. It's still at ~/PageLamp/files",
    ]);
    // It stays although the source's card is gone behind it.
    await waitFor(() =>
      expect(screen.queryByRole("heading", { name: "Demo Canvas", hidden: true })).toBeNull(),
    );
    expect(result).toContainElement(document.activeElement as HTMLElement);
    // Nobody asks about the source that is gone.
    expect(asked).toHaveBeenCalledTimes(before);

    await user.click(within(result).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Sources & sync" })).toHaveFocus(),
    );
  });

  it("shows why a removal failed, with a line for each folder that was moved by then", async () => {
    const { dialog, api, remove } = await askRemoveCanvas(FILES);
    vi.spyOn(api, "removeSource").mockRejectedValueOnce(
      // As the shell sends it.
      toApiError({
        kind: "internal",
        message: "Synthetic failure",
        folders: [{ name: "DEMO101-101", outcome: "in_trash", path: null }],
      }),
    );
    await remove();
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent(/Synthetic failure/);
    expect(within(alert).getByText("Where its download folders are now:")).toBeInTheDocument();
    expect(within(alert).getByRole("listitem")).toHaveTextContent("DEMO101-101 in the Trash");
    // Still the question: the student can try again.
    await remove();
    expect(await screen.findByText("Removed Demo Canvas")).toBeInTheDocument();
  });

  describe("while another program's sync runs", () => {
    /** The question, after its answer was that a sync runs. `end`: that sync ends. */
    async function refused() {
      const asked = await askRemoveCanvas(FILES);
      const { api, dialog, queryClient, remove } = asked;
      const status = api.status;
      let syncing = true;
      vi.spyOn(api, "status").mockImplementation(async () => ({
        ...(await status()),
        sync_in_progress: syncing,
      }));
      vi.spyOn(api, "removeSource").mockRejectedValueOnce(new ApiError("busy", "Synthetic busy"));
      await within(dialog).findByText(/3 files/);
      await remove();
      expect(await within(dialog).findByRole("alert")).toHaveTextContent(/Synthetic busy/);
      const opener = screen.getByRole("button", { name: "Remove Demo Canvas", hidden: true });
      await waitFor(() => expect(opener).toBeDisabled());
      const end = async () => {
        syncing = false;
        await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.status() }));
      };
      return { ...asked, end };
    }

    it("counts the files again once that sync has ended, and says no more that it runs", async () => {
      const { api, dialog, asked, end } = await refused();
      const preview = await api.sourceRemovalPreview(CANVAS);
      asked.mockClear();
      asked.mockResolvedValue({ ...preview, downloaded_files: 43 });
      expect(within(dialog).getByText(/3 files/)).toBeInTheDocument();
      await end();
      expect(await within(dialog).findByText(/43 files/)).toBeInTheDocument();
      expect(asked).toHaveBeenCalledTimes(1);
      expect(within(dialog).queryByRole("alert")).toBeNull();
    });

    it("leaves the focus on the page's heading, as the button can't have it", async () => {
      const { user, dialog } = await refused();
      await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
      await waitFor(() =>
        expect(screen.getByRole("heading", { level: 1, name: "Sources & sync" })).toHaveFocus(),
      );
    });
  });

  it("keeps another error when a sync ends", async () => {
    const { api, dialog, queryClient, remove } = await askRemoveCanvas(FILES);
    const status = api.status;
    let syncing = true;
    vi.spyOn(api, "status").mockImplementation(async () => ({
      ...(await status()),
      sync_in_progress: syncing,
    }));
    vi.spyOn(api, "removeSource").mockRejectedValue(new ApiError("internal", "Synthetic failure"));
    await remove();
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(/Synthetic failure/);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Remove Demo Canvas", hidden: true }),
      ).toBeDisabled(),
    );
    syncing = false;
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.status() }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Remove Demo Canvas", hidden: true }),
      ).toBeEnabled(),
    );
    expect(within(dialog).getByRole("alert")).toHaveTextContent(/Synthetic failure/);
  });

  it("says what of a removed source couldn't be deleted", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const real = api.removeSource;
    vi.spyOn(api, "removeSource").mockImplementation(async (id) => {
      await real(id);
      return { folders: [], secret_left: true, backup_left: true };
    });
    const { user } = renderRoute("/sources", { api });
    for (const [label, secret, account] of [
      ["Course calendar", "feed address", "ical:demo-calendar"],
      ["Demo Canvas", "access token", CANVAS],
    ]) {
      await user.click(await screen.findByRole("button", { name: `Remove ${label}` }));
      const question = await screen.findByRole("alertdialog");
      await user.click(within(question).getByRole("button", { name: "Remove source" }));
      const result = await screen.findByRole("alertdialog", { name: `${label} was removed` });
      expect(result).toHaveAccessibleDescription(
        `Its ${secret} couldn't be deleted from your system keychain. You can delete the entry there yourself: its service name begins with dev.pagelamp, its account is ${account}. The pre-update backup couldn't be deleted. It's still in the data folder, and PageLamp tries again at each start and each sync.`,
      );
      await user.click(within(result).getByRole("button", { name: "Close" }));
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    }
  });

  it("removes a source once, and looks after the focus before the list is read again", async () => {
    const { dialog, api } = await askRemoveCanvas(FILES);
    const removed = vi.spyOn(api, "removeSource");
    const { held, arrive } = holdBack();
    const list = api.listSources;
    vi.spyOn(api, "listSources").mockImplementation(async () => {
      await held;
      return list();
    });
    clickTwice(within(dialog).getByRole("button", { name: "Remove source" }));
    expect(await screen.findByText("Removed Demo Canvas")).toBeInTheDocument();
    expect(removed).toHaveBeenCalledTimes(1);
    // Its card, with the button that opened the question, is still there: the focus isn't on it.
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Sources & sync" })).toHaveFocus(),
    );
    expect(screen.getByRole("button", { name: "Remove Demo Canvas" })).toBeInTheDocument();
    await arrive();
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Remove Demo Canvas" })).toBeNull(),
    );
    expect(screen.getByRole("heading", { level: 1, name: "Sources & sync" })).toHaveFocus();
  });

  it("doesn't look for download folders of a folder source or a feed", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const asked = vi.spyOn(api, "sourceRemovalPreview");
    const { user } = renderRoute("/sources", { api });
    for (const label of ["Course folder", "Course calendar"]) {
      await user.click(await screen.findByRole("button", { name: `Remove ${label}` }));
      const dialog = await screen.findByRole("alertdialog");
      expect(within(dialog).queryByText(/Trash/)).toBeNull();
      await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    }
    expect(asked).not.toHaveBeenCalled();
  });

  it("explains that removing a folder source leaves the files alone", async () => {
    const { user } = renderRoute("/sources");
    await user.click(await screen.findByRole("button", { name: "Remove Course folder" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove Course folder?" });
    expect(within(dialog).getByText(/The files in your folder aren't touched/)).toBeInTheDocument();
    // A folder source has no token or feed address to delete.
    expect(within(dialog).queryByText(/token|feed address/)).toBeNull();
  });

  it("cancelling the remove dialog keeps the source", async () => {
    const { user } = renderRoute("/sources");
    await user.click(await screen.findByRole("button", { name: "Remove Demo Canvas" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(screen.getByRole("heading", { level: 2, name: "Demo Canvas" })).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Remove Demo Canvas" })).toHaveFocus(),
    );
  });

  it("replaces a calendar feed address and keeps it nowhere else", async () => {
    const feedUrl = "https://calendar.demo.test/feeds/private-replacement-5d19.ics";
    const { user } = renderRoute("/sources");
    const opener = await screen.findByRole("button", {
      name: "Replace feed address for Course calendar",
    });
    await user.click(opener);
    const dialog = await screen.findByRole("dialog", { name: "Replace feed address" });
    // The Canvas personal-use notice belongs to Canvas tokens only.
    expect(within(dialog).queryByText(/Personal access tokens/)).toBeNull();

    await user.type(within(dialog).getByLabelText("New calendar feed address"), feedUrl);
    await user.click(within(dialog).getByRole("button", { name: "Replace" }));

    expect(
      await screen.findByText("Feed address replaced for Course calendar"),
    ).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    // Opened from the card footer, which is still there: focus goes back to that button.
    await waitFor(() => expect(opener).toHaveFocus());
    expect(document.body.innerHTML).not.toContain("private-replacement-5d19");
    expect(storageDump()).not.toContain("private-replacement-5d19");
  });

  it("skips the disclosure in the dialog once it was acknowledged", async () => {
    useUiStore.setState({ aiDisclosureAcknowledgedAt: "2026-09-01T12:00:00.000Z" });
    const { user } = renderRoute("/sources");
    await user.click(await screen.findByRole("button", { name: "Add source" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a source" });
    expect(
      within(dialog).queryByRole("checkbox", { name: "I understand" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("radio", { name: "Course folder + calendar feed" }),
    ).toBeChecked();
  });

  it("returns focus to Add source when the dialog is cancelled", async () => {
    const { user } = renderRoute("/sources");
    const add = await screen.findByRole("button", { name: "Add source" });
    await user.click(add);
    const dialog = await screen.findByRole("dialog", { name: "Add a source" });
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() => expect(add).toHaveFocus());
  });

  it("shows the empty state and adds a first source from the dialog", async () => {
    const { user } = renderRoute("/sources", { scenario: "empty" });

    expect(await screen.findByText("No sources yet")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sync all" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await user.click(screen.getByRole("button", { name: "Add your first source" }));

    const dialog = await screen.findByRole("dialog", { name: "Add a source" });
    // Onboarding was skipped, so the AI disclosure comes first and gates the forms.
    expect(within(dialog).getByText(/sends them to your AI provider/)).toBeInTheDocument();
    expect(within(dialog).queryByRole("radio")).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("checkbox", { name: "I understand" }));
    expect(
      within(dialog).getByRole("radio", { name: "Course folder + calendar feed" }),
    ).toBeChecked();
    await user.click(within(dialog).getByRole("button", { name: "Choose folder…" }));
    expect(
      await within(dialog).findByDisplayValue("/Users/demo/Documents/Courses"),
    ).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Add source" }));

    expect(await screen.findByText("Source added. Syncing now…")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { level: 2, name: "Courses" })).toBeInTheDocument();
    expect(
      await screen.findByRole("heading", { level: 2, name: "Sync finished" }),
    ).toBeInTheDocument();
    expect(screen.queryByText("No sources yet")).not.toBeInTheDocument();
  });

  it("shows live progress while syncing everything, then the result", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const realSyncAll = api.syncAll;
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    // Emit the first events, then hold the run until the test has looked at it.
    api.syncAll = async (req, onEvent: (event: SyncEvent) => void) => {
      onEvent({ type: "source_started", source_id: "folder:demo-courses", label: "Course folder" });
      onEvent({
        type: "progress",
        source_id: "folder:demo-courses",
        message: "DEMO101: indexing files",
        current: 3,
        total: 12,
      });
      await gate;
      return realSyncAll(req, onEvent);
    };
    const { user } = renderRoute("/sources", { api });

    const syncAll = await screen.findByRole("button", { name: "Sync all" });
    await screen.findByRole("heading", { level: 2, name: "Demo Canvas" });
    await user.click(syncAll);

    expect(await screen.findByRole("heading", { level: 2, name: "Syncing…" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sync all" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    const bar = screen.getByRole("progressbar", { name: "Course folder progress" });
    expect(bar).toHaveAttribute("aria-valuenow", "25");
    expect(screen.getByText("DEMO101: indexing files")).toBeInTheDocument();
    expect(screen.getByText("Syncing")).toBeInTheDocument(); // the folder card's badge
    // No removing while a sync runs, even for a source that hasn't started yet.
    expect(screen.getByRole("button", { name: "Remove Demo Canvas" })).toBeDisabled();

    release();
    expect(
      await screen.findByRole("heading", { level: 2, name: "Sync finished" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sync all" })).toBeEnabled();
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();

    // The folder source reported a skipped file: the count shows, the text is collapsed until
    // asked for.
    expect(screen.getByText("1 warning")).toBeInTheDocument();
    expect(screen.queryByText(/video files can't be read/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Technical details for Course folder" }));
    expect(await screen.findByText(/video files can't be read/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Hide sync results" }));
    expect(screen.queryByRole("heading", { name: "Sync finished" })).not.toBeInTheDocument();
  });

  it("keeps what a source said in an earlier sync until it is hidden", async () => {
    const { user } = renderRoute("/sources", {
      api: createMockApi({ latencyMs: 0, syncStepMs: 0 }),
    });
    await screen.findByRole("heading", { level: 2, name: "Demo Canvas" });
    const keep = () =>
      act(() =>
        useSyncStore.getState().keepWarnings({
          sourceId: "folder:demo-courses",
          label: "Course folder",
          warnings: ["Archive: AI access is off for this course now"],
        }),
      );
    // Without a result of its own (an automatic sync that failed for another source).
    keep();
    const title = "Warnings from earlier syncs";
    const alone = await screen.findByRole("region", { name: title });
    expect(within(alone).getByText("Course folder")).toBeInTheDocument();
    expect(within(alone).getByText("1 warning")).toBeInTheDocument();
    await user.click(
      within(alone).getByRole("button", { name: "Technical details for Course folder" }),
    );
    expect(within(alone).getByText(/^Archive: AI access is off/)).toBeInTheDocument();
    await user.click(within(alone).getByRole("button", { name: "Hide sync results" }));
    expect(screen.queryByRole("region", { name: title })).toBeNull();

    // Below the result of a sync that didn't include that source.
    keep();
    await user.click(screen.getByRole("button", { name: "Sync Demo Canvas" }));
    const panel = await screen.findByRole("region", { name: "Sync finished" });
    expect(within(panel).getByRole("heading", { level: 3, name: title })).toBeInTheDocument();
    const rows = within(panel).getByRole("list", { name: title });
    expect(within(rows).getByText("Course folder")).toBeInTheDocument();
    await user.click(within(panel).getByRole("button", { name: "Hide sync results" }));
    expect(screen.queryByText("1 warning")).toBeNull();
  });

  it("translates the step from its stage code, with the course as plain text", async () => {
    useUiStore.setState({ locale: "zh-CN" });
    await i18n.changeLanguage("zh-CN");
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    const realSyncAll = api.syncAll;
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    api.syncAll = async (req, onEvent: (event: SyncEvent) => void) => {
      const source_id = "folder:demo-courses";
      onEvent({ type: "source_started", source_id, label: "Course folder" });
      onEvent({
        type: "progress",
        source_id,
        stage: "indexing_files",
        course: "DEMO{{x}}101",
        message: "DEMO{{x}}101: indexing files",
        current: 3,
        total: 12,
      });
      onEvent({
        type: "source_started",
        source_id: "ical:demo-calendar",
        label: "Course calendar",
      });
      // An older facade: English text and no stage, so a Chinese UI leaves it out.
      onEvent({
        type: "progress",
        source_id: "ical:demo-calendar",
        message: "Saving 12 calendar events",
      });
      await gate;
      return realSyncAll(req, onEvent);
    };
    const { user } = renderRoute("/sources", { api });

    await user.click(await screen.findByRole("button", { name: "全部同步" }));
    const row = (await screen.findByText("正在同步… · 3/12")).closest("li") as HTMLElement;
    expect(within(row).getByText("Course folder")).toBeInTheDocument();
    expect(within(row).getByText("正在为 DEMO{{x}}101 的文件建立索引")).toBeInTheDocument();
    expect(screen.queryByText("Saving 12 calendar events")).toBeNull();
    release();
    expect(await screen.findByRole("heading", { level: 2, name: "同步完成" })).toBeInTheDocument();
  });

  it("syncs a single source", async () => {
    const { user } = renderRoute("/sources", { scenario: "expired" });
    await user.click(await screen.findByRole("button", { name: "Sync Course calendar" }));
    expect(
      await screen.findByRole("heading", { level: 2, name: "Sync finished" }),
    ).toBeInTheDocument();
    const panel = screen.getByRole("region", { name: "Sync finished" });
    expect(within(panel).getByText("Course calendar")).toBeInTheDocument();
    expect(within(panel).queryByText("Demo Canvas")).not.toBeInTheDocument();
  });

  it("reports an expired token found during a sync", async () => {
    const { user } = renderRoute("/sources", { scenario: "expired" });
    await user.click(await screen.findByRole("button", { name: "Sync Demo Canvas" }));
    expect(
      await screen.findByRole("heading", { level: 2, name: "Sync finished with problems" }),
    ).toBeInTheDocument();
    const panel = screen.getByRole("region", { name: "Sync finished with problems" });
    expect(within(panel).getByText("Access expired")).toBeInTheDocument();
    expect(within(panel).getByText(/Access expired. Replace the token/)).toBeInTheDocument();
  });

  it("explains when another process is already syncing", async () => {
    const { user } = renderRoute("/sources", { scenario: "busy" });

    expect(await screen.findByText("Another sync is running")).toBeInTheDocument();
    expect(
      screen.getByText(
        "A sync is already running (maybe from the command line). Try again when it finishes.",
      ),
    ).toBeInTheDocument();

    // Syncing can't start while another process holds the lock: the button stays focusable
    // (aria-disabled) and clicking it starts nothing.
    const syncAll = screen.getByRole("button", { name: "Sync all" });
    expect(syncAll).toHaveAttribute("aria-disabled", "true");
    await user.click(syncAll);
    expect(syncAll).toHaveFocus();
    expect(
      screen.queryByRole("heading", { level: 2, name: "Sync failed" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("Another sync is running")).toBeInTheDocument();
    // Removing a source the other process may be syncing isn't offered either.
    expect(screen.getByRole("button", { name: "Remove Demo Canvas" })).toBeDisabled();
  });
});
