import { onlineManager } from "@tanstack/react-query";
import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi, type MockScenario } from "@/api/mock";
import { ev } from "@/api/mock/calendar";
import { queryKeys } from "@/api/queries";
import type { PurgeReport, RemovalPreview, RemovedCourse, RestoreOutcome } from "@/api/types";
import { createQueryClient } from "@/app/Providers";
import i18n from "@/i18n";
import zhRemoval from "@/i18n/locales/zh-CN/removal.json";
import { paths } from "@/lib/routes";
import { useSyncStore } from "@/stores/sync";
import { useUiStore } from "@/stores/ui";
import { clickTwice } from "@/test/clickTwice";
import { holdBack } from "@/test/holdBack";
import { renderRoute } from "@/test/render";
import { openCourse } from "../testing";

const ENDED = "canvas:canvas.demo.test/course/PHS150";
const INACTIVE = "canvas:canvas.demo.test/course/PHS190";
const FINISHING = "canvas:canvas.demo.test/course/PHS140";

/** A purge that did nothing yet; a test adds what happened. */
const PURGE: PurgeReport = {
  purged: [],
  files_pending: [],
  not_set_aside: [],
  failed: [],
  deleted_permanently: [],
  moved_to_trash: [],
  backup_deleted: false,
  backup_failed: false,
};
const NOT_MOVED: RestoreOutcome = {
  restored: false,
  course_id: null,
  warnings: [],
  failure: "files_not_moved",
  files_kept: false,
};

beforeEach(() => {
  // Sonner replays toasts to every new <Toaster/>; start each test without old ones.
  toast.dismiss();
});

/** The dialog's Remove button works once the preview of the ticked courses is there. */
async function previewed(dialog: HTMLElement) {
  const details = (await within(dialog).findByText("What will be deleted")).closest(".pl-callout");
  await waitFor(() => expect(details).not.toHaveAttribute("aria-busy"));
}

/** Time for a focus move that waits for the next frame, where a test expects none. */
const settled = () => act(() => new Promise((resolve) => setTimeout(resolve, 40)));

/** The list under a heading of the dialog. */
const part = (dialog: HTMLElement, title: string) =>
  within(within(dialog).getByRole("heading", { name: title }).parentElement as HTMLElement);

/** The preview of `mock`, changed by `change`. */
function previewWith(mock: PageLampApi, change: (real: RemovalPreview) => RemovalPreview) {
  const preview = mock.removalPreview;
  return vi
    .spyOn(mock, "removalPreview")
    .mockImplementation(async (ids) => change(await preview(ids)));
}

function api(scenario: MockScenario) {
  return createMockApi({ latencyMs: 0, syncStepMs: 0, scenario });
}

async function openBanner(scenario: "phases" | "busy" = "phases") {
  const mock = api(scenario);
  const result = renderRoute(paths.courses, { api: mock });
  const banner = await screen.findByRole("region", { name: /courses? looks? finished$/ });
  return { ...result, banner };
}

describe("the 'courses look finished' banner", () => {
  it("reviews the suggested courses and removes them, with Undo", async () => {
    const { user, banner, api: mock } = await openBanner();
    expect(within(banner).getByText("2 courses look finished")).toBeInTheDocument();
    // (Not that their deadlines are still listed: a hidden course's aren't.)
    expect(
      within(banner).getByText("Remove them from PageLamp to stop syncing them and free up space."),
    ).toBeVisible();
    const removeCourses = vi.spyOn(mock, "removeCourses");

    await user.click(within(banner).getByRole("button", { name: "Review" }));
    const dialog = await screen.findByRole("dialog", { name: "Remove past courses" });
    const list = within(dialog).getByRole("group", { name: "Courses to remove" });
    expect(within(list).getByRole("checkbox", { name: /^PHS150/ })).toBeChecked();
    expect(within(list).getByRole("checkbox", { name: /^PHS190/ })).toBeChecked();
    // Each row explains itself with the lifecycle's evidence.
    expect(within(list).getByText(/^Ended · By the course dates, it ended /)).toBeInTheDocument();
    // What goes, what stays, and what a later sync can't bring back.
    expect(await within(dialog).findByText("What will be deleted")).toBeInTheDocument();
    expect(
      within(dialog).getByText(
        "The course name and code stay in Removed courses, so sync doesn't add it back.",
      ),
    ).toBeInTheDocument();
    expect(within(dialog).getByText("announcements older than a year")).toBeInTheDocument();
    // A recent pre-update backup is kept by default, with the reason.
    const backup = within(dialog).getByRole("checkbox", {
      name: "Also delete the pre-update backup",
    });
    expect(backup).not.toBeChecked();
    expect(
      within(dialog).getByText(/ It's your way back if an update goes wrong\.$/),
    ).toBeInTheDocument();
    // It goes with the purge, not with the removal.
    expect(backup).toHaveAccessibleDescription(/Undo keeps it\.$/);

    await user.click(within(dialog).getByRole("button", { name: "Remove 2 courses" }));
    expect(removeCourses).toHaveBeenCalledWith([ENDED, INACTIVE], {
      reason: null,
      keep_downloaded_files: false,
      purge_now: false,
      delete_pre_update_backup: false,
    });
    expect(await screen.findByText("2 courses removed")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect((await mock.listCourses()).some((c) => c.course.id === ENDED)).toBe(false);

    await user.click(screen.getByRole("button", { name: "Undo" }));
    expect(await screen.findByText("Removal undone")).toBeInTheDocument();
    expect((await mock.listCourses()).some((c) => c.course.id === ENDED)).toBe(true);
  });

  it("names a missing folder first, and then what says that the course is over", async () => {
    const mock = api("phases");
    const real = mock.lifecycleSummary.bind(mock);
    vi.spyOn(mock, "lifecycleSummary").mockImplementation(async () => {
      const summary = await real();
      return {
        ...summary,
        courses: summary.courses.map((c) =>
          c.course_id === ENDED
            ? {
                ...c,
                lifecycle: {
                  ...c.lifecycle,
                  evidence_items: [ev("folder_not_found"), ...c.lifecycle.evidence_items],
                },
              }
            : c,
        ),
      };
    });
    const { user } = renderRoute(paths.courses, { api: mock });
    const banner = await screen.findByRole("region", { name: /courses? looks? finished$/ });
    await user.click(within(banner).getByRole("button", { name: "Review" }));
    const list = within(await screen.findByRole("dialog")).getByRole("group", {
      name: "Courses to remove",
    });
    expect(
      within(list).getByText(/^Folder not found · By the course dates, it ended /),
    ).toBeVisible();
    expect(within(list).queryByText(/^Ended/)).toBeNull();
  });

  it("keeps a course out of the suggestions, and only removes what stays ticked", async () => {
    const { user, banner, api: mock } = await openBanner();
    const snooze = vi.spyOn(mock, "snoozeRemovalSuggestions");
    await user.click(within(banner).getByRole("button", { name: "Review" }));
    const dialog = await screen.findByRole("dialog");

    await user.click(
      within(dialog).getByRole("button", { name: "Keep PHS190 and stop suggesting it" }),
    );
    expect(snooze).toHaveBeenCalledWith([INACTIVE], "keep");
    expect(await screen.findByText("PHS190 won't be suggested again")).toBeInTheDocument();
    expect(within(dialog).queryByRole("checkbox", { name: /^PHS190/ })).toBeNull();

    await user.click(within(dialog).getByRole("checkbox", { name: /^PHS150/ }));
    expect(within(dialog).getByText("Tick at least one course to remove.")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Remove 0 courses" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
  });

  it("deletes now without an Undo when asked", async () => {
    const { user, banner, api: mock } = await openBanner();
    const removeCourses = vi.spyOn(mock, "removeCourses");
    const purge = vi.spyOn(mock, "purgeRemovedCourses");
    await user.click(within(banner).getByRole("button", { name: "Review" }));
    const dialog = await screen.findByRole("dialog");
    await previewed(dialog);
    await user.click(
      within(dialog).getByRole("checkbox", { name: "Delete now instead of in 7 days" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "Remove 2 courses" }));
    expect(
      await screen.findByText(
        "2 courses deleted. Restoring means syncing them again, if their source still lists them.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
    // Deleting now is stage 2 through remove_courses: the Trash, never a permanent delete.
    expect(removeCourses.mock.calls[0]?.[1]).toMatchObject({ purge_now: true });
    expect(purge).not.toHaveBeenCalled();
  });

  it("speaks of one course when there is one", async () => {
    const { banner } = await openBanner("busy");
    expect(within(banner).getByText("1 course looks finished")).toBeInTheDocument();
    expect(
      within(banner).getByText("Remove it from PageLamp to stop syncing it and free up space."),
    ).toBeInTheDocument();
  });

  it("says so when a sync is running", async () => {
    const { user, banner, queryClient, api: mock } = await openBanner("busy");
    await user.click(within(banner).getByRole("button", { name: "Review" }));
    const dialog = await screen.findByRole("dialog");
    await previewed(dialog);
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(
      await within(dialog).findByText("A sync is running. Try again when it finishes."),
    ).toBeInTheDocument();

    // The line goes with that sync.
    const status = await mock.status();
    vi.spyOn(mock, "status").mockResolvedValue({ ...status, sync_in_progress: false });
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.status() }));
    await waitFor(() =>
      expect(
        within(dialog).queryByText("A sync is running. Try again when it finishes."),
      ).toBeNull(),
    );
    expect(within(dialog).getByRole("button", { name: "Remove 1 course" })).toBeInTheDocument();
  });

  it("goes away for two weeks with Not now, and focus moves to the heading", async () => {
    const { user, banner } = await openBanner();
    await user.click(within(banner).getByRole("button", { name: "Not now" }));
    expect(await screen.findByText("We'll ask again in two weeks.")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: /look finished$/ })).toBeNull(),
    );
    expect(screen.getByRole("heading", { level: 1 })).toHaveFocus();
  });
});

describe("a review that a refresh takes the banner from", () => {
  const review = async () => {
    const opened = await openBanner();
    const summary = opened.api.lifecycleSummary;
    // As after "Not now" for PHS150: the banner is there for PHS190 only.
    vi.spyOn(opened.api, "lifecycleSummary").mockImplementation(async () => {
      const real = await summary();
      return { ...real, show_banner: real.suggested.includes(INACTIVE) };
    });
    await opened.user.click(within(opened.banner).getByRole("button", { name: "Review" }));
    const dialog = await screen.findByRole("dialog");
    const keep = (code: string) =>
      opened.user.click(
        within(dialog).getByRole("button", { name: `Keep ${code} and stop suggesting it` }),
      );
    const noBanner = () =>
      waitFor(() => expect(screen.queryByText(/courses? looks? finished$/)).toBeNull());
    return { ...opened, dialog, keep, noBanner };
  };

  it("stays open with the student's choices", async () => {
    const { user, dialog, keep, noBanner } = await review();
    await user.click(within(dialog).getByRole("checkbox", { name: /^Delete now/ }));
    await keep("PHS190");
    await noBanner();
    expect(within(dialog).getByRole("checkbox", { name: /^PHS150/ })).toBeChecked();
    expect(within(dialog).getByRole("checkbox", { name: /^Delete now/ })).toBeChecked();
    expect(within(dialog).getByRole("button", { name: "Remove 1 course" })).toBeInTheDocument();
  });

  it("leaves the focus on the heading after a removal, before the banner is gone", async () => {
    const { user, api: mock, dialog, noBanner } = await review();
    await previewed(dialog);
    const { held, arrive } = holdBack();
    const summary = vi.mocked(mock.lifecycleSummary);
    const real = summary.getMockImplementation();
    summary.mockImplementation(async () => {
      await held;
      return (await real?.()) as Awaited<ReturnType<typeof mock.lifecycleSummary>>;
    });
    await user.click(within(dialog).getByRole("button", { name: "Remove 2 courses" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // "Review", which opened it, goes with the answer that is on its way.
    expect(screen.getByRole("button", { name: "Review" })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 })).toHaveFocus());
    await arrive();
    await noBanner();
    expect(screen.getByRole("heading", { level: 1 })).toHaveFocus();
  });

  it("closes with the last course, and doesn't open by itself later", async () => {
    const { api: mock, queryClient, keep, noBanner } = await review();
    await keep("PHS190");
    await keep("PHS150");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await noBanner();
    await waitFor(() => expect(screen.getByRole("heading", { level: 1 })).toHaveFocus());

    await mock.clearRemovalSnooze([INACTIVE]);
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    expect(await screen.findByText("1 course looks finished")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("back in PageLamp's window", () => {
  /** A mock and how the student comes back to the window. */
  function away(scenario: MockScenario) {
    const mock = api(scenario);
    const listeners = new Set<() => void>();
    vi.spyOn(mock, "onWindowFocus").mockImplementation((listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    });
    const back = () => {
      for (const listener of [...listeners]) listener();
    };
    return { mock, back };
  }

  it("shows what the CLI removed or restored meanwhile", async () => {
    const { mock, back } = away("phases");
    const remove = (id: string) =>
      mock.removeCourses([id], {
        reason: null,
        keep_downloaded_files: false,
        purge_now: false,
        delete_pre_update_backup: false,
      });
    const { unmount } = renderRoute(paths.courses, { api: mock });
    expect(await screen.findByText("2 courses look finished")).toBeInTheDocument();
    await remove(ENDED);
    act(() => back());
    expect(await screen.findByText("1 course looks finished")).toBeInTheDocument();
    unmount();

    renderRoute(paths.settings, { api: mock });
    const list = await screen.findByRole("list", { name: "Removed courses" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(1);
    await remove(INACTIVE);
    act(() => back());
    await waitFor(() => expect(within(list).getAllByRole("listitem")).toHaveLength(2));
  });

  it("drops the deadlines of a course the CLI removed, and closes its page", async () => {
    const { mock, back } = away("demo");
    const removed = {
      reason: null,
      keep_downloaded_files: false,
      purge_now: false,
      delete_pre_update_backup: false,
    };
    const { unmount } = renderRoute(paths.courses, { api: mock });
    const week = await screen.findByRole("region", { name: "This week" });
    expect((await within(week).findAllByText(/DEMO205/)).length).toBeGreaterThan(0);
    const other = within(week).getAllByText(/DEMO101/).length;
    await mock.removeCourses(["canvas:canvas.demo.test/course/205"], removed);
    act(() => back());
    await waitFor(() => expect(within(week).queryByText(/DEMO205/)).toBeNull());
    expect(within(week).getAllByText(/DEMO101/)).toHaveLength(other);
    unmount();

    const id = "folder:demo-courses/course/DEMO101";
    await openCourse(id, { api: mock });
    expect(screen.queryByText("Course not found")).toBeNull();
    await mock.removeCourses([id], removed);
    act(() => back());
    expect(await screen.findByText("Course not found")).toBeInTheDocument();
    expect(
      screen.getByText(/^You may have removed it \(see Settings → Removed courses\)/),
    ).toBeVisible();
  });

  it("leaves the dialog alone while its removal runs", async () => {
    const { mock, back } = away("demo");
    const id = "canvas:canvas.demo.test/course/205";
    const remove = mock.removeCourses;
    let answer = () => {};
    vi.spyOn(mock, "removeCourses").mockImplementation(async (ids, options) => {
      const report = await remove(ids, options);
      // The course is gone from here on; its files are still on their way to the Trash.
      await new Promise<void>((resolve) => {
        answer = resolve;
      });
      return report;
    });
    const { user } = await openCourse(id, { query: "tab=settings", api: mock });
    await user.click(await screen.findByRole("button", { name: "Remove from PageLamp…" }));
    const dialog = await screen.findByRole("dialog");
    await previewed(dialog);
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    await waitFor(async () => expect(await mock.removedCourses()).toHaveLength(1));
    act(() => back());
    await settled();
    expect(screen.getByRole("button", { name: "Removing…" })).toBeInTheDocument();
    expect(screen.queryByText("Course not found")).toBeNull();
    act(() => answer());
    expect(await screen.findByText(/ removed$/)).toBeInTheDocument();
    expect(await screen.findByRole("heading", { level: 1, name: "Courses" })).toBeInTheDocument();
  });

  it("counts the files again for an open question", async () => {
    const { mock, back } = away("demo");
    let files = 2;
    previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({ ...i, downloaded_files: files, downloaded_bytes: 1000 })),
    }));
    const { user } = await openCourse("canvas:canvas.demo.test/course/205", {
      query: "tab=settings",
      api: mock,
    });
    await user.click(await screen.findByRole("button", { name: "Remove from PageLamp…" }));
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByText(/^2 files in the download folder/)).toBeVisible();
    files = 3;
    act(() => back());
    expect(await within(dialog).findByText(/^3 files in the download folder/)).toBeVisible();
  });
});

describe("Review past courses", () => {
  it("lists every past course with the suggested ones ticked", async () => {
    useUiStore.setState({ showPastCourses: true });
    const mock = api("phases");
    await mock.snoozeRemovalSuggestions([INACTIVE], "not_now");
    const { user } = renderRoute(paths.courses, { api: mock });
    await user.click(await screen.findByRole("button", { name: "Review past courses…" }));
    const dialog = await screen.findByRole("dialog", { name: "Remove past courses" });
    expect(within(dialog).getByRole("checkbox", { name: /^PHS150/ })).toBeChecked();
    expect(within(dialog).getByRole("checkbox", { name: /^PHS190/ })).not.toBeChecked();
  });
});

describe("removing one course from its settings", () => {
  it("explains hide vs remove, removes it and goes back to the course list", async () => {
    const {
      user,
      router,
      api: mock,
    } = await openCourse(ENDED, {
      query: "tab=settings",
      scenario: "phases",
    });
    const section = screen.getByRole("region", { name: "Remove from PageLamp" });
    expect(
      within(section).getByText(
        "Hide keeps the data and keeps syncing; your AI app doesn't see the course.",
      ),
    ).toBeInTheDocument();
    await user.click(within(section).getByRole("button", { name: "Remove from PageLamp…" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Remove PHS150 from PageLamp?",
    });
    await previewed(dialog);
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(await screen.findByText("PHS150 removed")).toBeInTheDocument();
    await waitFor(() => expect(router.state.location.pathname).toBe(paths.courses));
    expect((await mock.removedCourses()).map((r) => r.course_id)).toEqual([ENDED]);
  });

  it("leaves the page with the answer, and never asks about the course that is gone", async () => {
    const mock = api("phases");
    const { user, router, queryClient } = await openCourse(ENDED, {
      query: "tab=settings",
      api: mock,
    });
    await user.click(await screen.findByRole("button", { name: "Remove from PageLamp…" }));
    const dialog = await screen.findByRole("dialog");
    await previewed(dialog);
    const overview = vi.spyOn(mock, "courseOverview");
    // A slow computer: the lists take a while to be read again.
    const { held, arrive } = holdBack();
    const courses = mock.listCourses;
    vi.spyOn(mock, "listCourses").mockImplementation(async () => {
      await held;
      return courses();
    });
    const status = mock.status;
    vi.spyOn(mock, "status").mockImplementation(async () => {
      await held;
      return status();
    });
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(await screen.findByText("PHS150 removed")).toBeInTheDocument();
    await waitFor(() => expect(router.state.location.pathname).toBe(paths.courses));
    await arrive();
    // "Course not found" would have come from here, also after an Undo.
    expect(overview).not.toHaveBeenCalled();
    expect(queryClient.getQueryData(queryKeys.course(ENDED))).toBeUndefined();
  });
});

describe("what the dialog offers", () => {
  const FOLDER = "folder:demo-courses/course/DEMO101";
  const CANVAS = "canvas:canvas.demo.test/course/205";
  async function openDialog(mock = api("demo"), course = FOLDER) {
    const { user, queryClient } = await openCourse(course, { query: "tab=settings", api: mock });
    await user.click(await screen.findByRole("button", { name: "Remove from PageLamp…" }));
    const dialog = await screen.findByRole("dialog");
    await previewed(dialog);
    return { user, dialog, mock, queryClient };
  }

  it("has no downloaded files to keep, and nothing lost, for a folder course", async () => {
    const { user, dialog, mock } = await openDialog();
    expect(within(dialog).queryByRole("checkbox", { name: "Keep downloaded files" })).toBeNull();
    expect(
      within(dialog).getByText(
        "Files in your own folders are not changed. PageLamp ignores a removed course's folder; if you rename that folder, sync adds it as a new course.",
      ),
    ).toBeVisible();
    expect(
      within(dialog).getByText(
        /restoring means syncing the course again, if its source still lists it\.$/,
      ),
    ).toBeInTheDocument();
    expect(within(dialog).queryByText("Some things can't be brought back:")).toBeNull();
    expect(within(dialog).queryByText(/counts as viewing them/)).toBeNull();
    const remove = vi.spyOn(mock, "removeCourses");
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(remove.mock.calls[0]?.[1]).toMatchObject({ keep_downloaded_files: false });
  });

  it("ends the undo text with a sentence, not an empty list, in Chinese too", async () => {
    useUiStore.setState({ locale: "zh-CN" });
    await i18n.changeLanguage("zh-CN");
    const { user } = renderRoute(`${paths.course(FOLDER)}?tab=settings`, { api: api("demo") });
    await user.click(await screen.findByRole("button", { name: "从 PageLamp 中移除…" }));
    const dialog = await screen.findByRole("dialog");
    const undo = (await within(dialog).findByRole("heading", { name: zhRemoval.dialog.undoTitle }))
      .parentElement as HTMLElement;
    expect(undo.textContent?.endsWith(zhRemoval.dialog.undoBody)).toBe(true);
    expect(within(undo).queryByRole("list")).toBeNull();
  });

  it("offers to keep a Canvas course's downloaded files, and says what downloading again does", async () => {
    const mock = api("demo");
    previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({
        ...i,
        downloaded_files: 2,
        downloaded_bytes: 3_080_000,
        lost_after_purge: [...i.lost_after_purge, "redownload_counts_as_viewing" as const],
      })),
    }));
    const { user, dialog } = await openDialog(mock, CANVAS);
    expect(
      within(dialog).getByText(
        /^2 files in the download folder \(.*\), including any you put there yourself$/,
      ),
    ).toBeInTheDocument();
    expect(within(dialog).queryByText(/Windows/)).toBeNull();
    expect(within(dialog).getByText("Some things can't be brought back:")).toBeInTheDocument();
    expect(
      within(dialog).getByText("Downloading files again counts as viewing them in Canvas."),
    ).toBeInTheDocument();
    const remove = vi.spyOn(mock, "removeCourses");
    expect(
      part(dialog, "What will be deleted").getByText(/^2 files in the download folder/),
    ).toBeInTheDocument();
    await user.click(within(dialog).getByRole("checkbox", { name: "Keep downloaded files" }));
    // The summary follows the choice.
    expect(
      part(dialog, "What stays").getByText(/^2 files in the download folder/),
    ).toBeInTheDocument();
    expect(part(dialog, "What will be deleted").queryByText(/download folder/)).toBeNull();
    expect(
      part(dialog, "Undo and restoring").getByText(
        /^You can undo for 7 days in Settings → Removed courses\./,
      ),
    ).toBeVisible();
    const now = within(dialog).getByRole("checkbox", { name: "Delete now instead of in 7 days" });
    await user.click(now);
    expect(part(dialog, "Undo and restoring").getByText(/^There is no undo/)).toBeInTheDocument();
    expect(within(dialog).queryByText(/You can undo for 7 days/)).toBeNull();
    await user.click(now);
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(remove.mock.calls[0]?.[1]).toMatchObject({ keep_downloaded_files: true });
  });

  it.each([
    [0, "It's less than a day old"],
    [1, "It's only 1 day old"],
    [5, "It's only 5 days old"],
  ])(
    "says how old a recent pre-update backup is, and what is in it (%i days)",
    async (age_days, age) => {
      const mock = api("demo");
      previewWith(mock, (real) => ({
        ...real,
        backup: { age_days, delete_by_default: false, reason_code: "backup_recent" },
      }));
      const { dialog } = await openDialog(mock);
      expect(
        within(dialog).getByText(
          `${age}: a copy of PageLamp's whole database from before that update, with these courses if they were in PageLamp then. It's your way back if an update goes wrong.`,
        ),
      ).toBeInTheDocument();
    },
  );

  it("lists the student's own settings under what stays, as a restore brings them back", async () => {
    const { dialog } = await openDialog();
    const line =
      "Your own settings for 1 course (AI policy, dates), so restoring brings them back.";
    expect(part(dialog, "What stays").getByText(line)).toBeInTheDocument();
    expect(part(dialog, "What will be deleted").queryByText(/settings/)).toBeNull();
  });

  it("says which download folder stays as long as another source uses it", async () => {
    const mock = api("demo");
    let folders = ["STA256-205"];
    previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({ ...i, shared_folders: folders })),
    }));
    const { dialog, queryClient } = await openDialog(mock, CANVAS);
    const stays = part(dialog, "What stays");
    expect(
      stays.getByText(
        "The download folder STA256-205, as long as a course of another source uses it. A removed course still counts until its data is deleted.",
      ),
    ).toBeInTheDocument();
    folders = ["STA256-205", "STA256-206"];
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    expect(
      await stays.findByText(
        "The download folders STA256-205 and STA256-206, as long as courses of another source use them. A removed course still counts until its data is deleted.",
      ),
    ).toBeInTheDocument();
    folders = [];
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    await waitFor(() => expect(stays.queryByText(/of another source use/)).toBeNull());
  });

  it("counts the files in the folder, also when no material names one", async () => {
    const mock = api("demo");
    // Left: a copy of a file that isn't in Canvas any more, and the student's own notes.
    previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({
        ...i,
        materials: 0,
        downloaded_files: 2,
        downloaded_bytes: 3_080_000,
      })),
    }));
    const { user, dialog } = await openDialog(mock, CANVAS);
    expect(
      part(dialog, "What will be deleted").getByText(/^2 files in the download folder/),
    ).toBeInTheDocument();
    const remove = vi.spyOn(mock, "removeCourses");
    await user.click(within(dialog).getByRole("checkbox", { name: "Keep downloaded files" }));
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(remove.mock.calls[0]?.[1]).toMatchObject({ keep_downloaded_files: true });
  });

  it("says when not every file could be counted, and still keeps or removes them", async () => {
    const mock = api("demo");
    let downloaded_files = 2;
    previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({
        ...i,
        downloaded_files,
        downloaded_bytes: downloaded_files * 1_540_000,
        uncounted_folders: ["STA256-205"],
      })),
    }));
    const { user, dialog, queryClient } = await openDialog(mock, CANVAS);
    const deleted = part(dialog, "What will be deleted");
    expect(
      deleted.getByText(
        "At least 2 files in the download folder (3.1 MB), including any you put there yourself. Not everything in STA256-205 could be read.",
      ),
    ).toBeInTheDocument();
    downloaded_files = 0;
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    const none =
      "The files in the download folder, including any you put there yourself. They couldn't be counted: not everything in STA256-205 could be read.";
    expect(await deleted.findByText(none)).toBeInTheDocument();
    const remove = vi.spyOn(mock, "removeCourses");
    await user.click(within(dialog).getByRole("checkbox", { name: "Keep downloaded files" }));
    expect(part(dialog, "What stays").getByText(none)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(remove.mock.calls[0]?.[1]).toMatchObject({ keep_downloaded_files: true });
  });

  it("says when a course can't be synced again, for both reasons", async () => {
    const mock = api("demo");
    previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({ ...i, cannot_sync_again: true })),
    }));
    const { dialog } = await openDialog(mock, CANVAS);
    expect(
      part(dialog, "Undo and restoring").getByText(
        / can't be synced again: Canvas no longer lists it or restricts access to it\.$/,
      ),
    ).toBeInTheDocument();
  });

  describe("on Windows", () => {
    beforeEach(() => {
      document.documentElement.dataset.platform = "windows";
      return () => {
        delete document.documentElement.dataset.platform;
      };
    });
    const NOTE =
      "If Windows asks whether to delete a folder permanently, answer No: the files then stay in the data folder.";

    it("says what to answer when Windows asks about a folder, if one goes to the Trash", async () => {
      const mock = api("demo");
      let downloaded_files = 2;
      previewWith(mock, (real) => ({
        ...real,
        items: real.items.map((i) => ({ ...i, downloaded_files })),
      }));
      const { user, dialog, queryClient } = await openDialog(mock, CANVAS);
      expect(part(dialog, "What will be deleted").getByText(NOTE)).toBeInTheDocument();
      const keep = within(dialog).getByRole("checkbox", { name: "Keep downloaded files" });
      await user.click(keep);
      expect(within(dialog).queryByText(NOTE)).toBeNull();
      await user.click(keep);
      expect(within(dialog).getByText(NOTE)).toBeInTheDocument();
      downloaded_files = 0;
      await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
      await waitFor(() => expect(within(dialog).queryByText(NOTE)).toBeNull());
    });

    it("says it before Delete now too", async () => {
      const mock = api("removed");
      const list = await mock.removedCourses();
      for (const keep_files of [false, true]) {
        vi.spyOn(mock, "removedCourses").mockResolvedValue(
          list.map((r) => ({ ...r, source_kind: "canvas" as const, keep_files })),
        );
        const { user, unmount } = renderRoute(paths.settings, { api: mock });
        await user.click(await screen.findByRole("button", { name: /^Delete now: DEM101H5/ }));
        const confirm = await screen.findByRole("alertdialog", { name: /^Delete DEM101H5/ });
        const description = expect(confirm);
        if (keep_files) description.not.toHaveAccessibleDescription(new RegExp(NOTE));
        else description.toHaveAccessibleDescription(new RegExp(NOTE));
        unmount();
      }
    });
  });

  it("reads the files again at each opening, and Remove waits for that", async () => {
    const mock = api("demo");
    let files = 0;
    const preview = previewWith(mock, (real) => ({
      ...real,
      items: real.items.map((i) => ({ ...i, downloaded_files: files, downloaded_bytes: 1000 })),
    }));
    const { user, dialog, queryClient } = await openDialog(mock, CANVAS);
    // In the app an answer counts as fresh for a while; this one never does.
    const { queries, ...rest } = queryClient.getDefaultOptions();
    queryClient.setDefaultOptions({ ...rest, queries: { ...queries, staleTime: 30_000 } });
    expect(within(dialog).queryByRole("checkbox", { name: "Keep downloaded files" })).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    files = 3;
    const answer = preview.getMockImplementation() as PageLampApi["removalPreview"];
    const { held, arrive } = holdBack();
    preview.mockImplementation(async (ids) => {
      await held;
      return answer(ids);
    });
    await user.click(screen.getByRole("button", { name: "Remove from PageLamp…" }));
    const again = await screen.findByRole("dialog");
    expect(within(again).getByRole("button", { name: "Remove 1 course" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
    await arrive();
    await previewed(again);
    expect(within(again).getByText(/^3 files in the download folder/)).toBeInTheDocument();
    expect(within(again).getByRole("checkbox", { name: "Keep downloaded files" })).toBeVisible();
  });

  it("says so when the pre-update backup couldn't be deleted with the data", async () => {
    const mock = api("demo");
    const { user, dialog } = await openDialog(mock);
    const remove = mock.removeCourses;
    vi.spyOn(mock, "removeCourses").mockImplementation(async (ids, options) => ({
      ...(await remove(ids, options)),
      backup_failed: true,
    }));
    await user.click(
      within(dialog).getByRole("checkbox", { name: "Delete now instead of in 7 days" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(
      await screen.findByText(/^The pre-update backup couldn't be deleted\./),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        / deleted\. Restoring means syncing it again, if its source still lists it\.$/,
      ),
    ).toBeInTheDocument();
  });

  it("has no settings line for a course without any", async () => {
    const { dialog } = await openDialog(api("demo"), CANVAS);
    expect(within(dialog).queryByText(/^Your own settings/)).toBeNull();
  });

  it("says what an old pre-update backup is, without promising these courses are in it", async () => {
    const { dialog } = await openDialog();
    expect(
      within(dialog).getByText(
        "It's 21 days old: a copy of PageLamp's whole database from before that update, with these courses if they were in PageLamp then.",
      ),
    ).toBeInTheDocument();
  });

  it("says when the data stays because the files to keep couldn't be set aside", async () => {
    const mock = api("demo");
    const { user, dialog } = await openDialog(mock);
    const remove = mock.removeCourses;
    vi.spyOn(mock, "removeCourses").mockImplementation(async (ids, options) => ({
      // The facade leaves such a course pending.
      ...(await remove(ids, { ...options, purge_now: false })),
      purged_now: true,
      not_set_aside: ids,
    }));
    await user.click(
      within(dialog).getByRole("checkbox", { name: "Delete now instead of in 7 days" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(
      await screen.findByText(/^Some data isn't deleted yet: the files to keep/),
    ).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByText(/deleted\. Restoring means/)).toBeNull();
    expect(screen.queryByText(/because of an unexpected error/)).toBeNull();
  });

  it("doesn't offer the pre-update backup again once a removal deleted it", async () => {
    const mock = api("demo");
    const others = (await mock.listCourses()).map((c) => c.course.id).filter((id) => id !== FOLDER);
    await mock.removeCourses(others.slice(0, 1), {
      reason: null,
      keep_downloaded_files: false,
      purge_now: true,
      delete_pre_update_backup: true,
    });
    const { dialog } = await openDialog(mock);
    expect(
      within(dialog).queryByRole("checkbox", { name: "Also delete the pre-update backup" }),
    ).toBeNull();
  });
});

describe("the choices in the review dialog", () => {
  afterEach(() => onlineManager.setOnline(true));

  /**
   * The dialog with three suggestions (PHS140, PHS150 and PHS190, all ticked), two downloaded
   * files in each and an old pre-update backup. `suggest` changes the suggestions, as a sync does.
   */
  async function openReview(mock = api("phases")) {
    const summary = mock.lifecycleSummary;
    let extra = [FINISHING];
    vi.spyOn(mock, "lifecycleSummary").mockImplementation(async () => {
      const real = await summary();
      return { ...real, suggested: [...extra, ...real.suggested] };
    });
    const preview = previewWith(mock, (real) => ({
      items: real.items.map((i) => ({
        ...i,
        materials: 1,
        downloaded_files: 2,
        downloaded_bytes: 2000,
      })),
      backup: { age_days: 21, delete_by_default: true, reason_code: "backup_old" },
    }));
    const { user, queryClient } = renderRoute(paths.courses, { api: mock });
    const banner = await screen.findByRole("region", { name: "3 courses look finished" });
    await user.click(within(banner).getByRole("button", { name: "Review" }));
    const dialog = await screen.findByRole("dialog");
    await previewed(dialog);
    const box = (name: string | RegExp) => within(dialog).getByRole("checkbox", { name });
    const suggest = async (courses: string[]) => {
      extra = courses;
      await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    };
    const remove = vi.spyOn(mock, "removeCourses");
    return { user, dialog, box, suggest, preview, remove, api: mock, queryClient };
  }

  const KEEP = "Keep downloaded files";
  const BACKUP = "Also delete the pre-update backup";
  const removeButton = (dialog: HTMLElement) =>
    within(dialog).getByRole("button", { name: /^Remove \d+ courses?$/ });

  it("stay as the student made them when they press Keep on a course", async () => {
    const { user, dialog, box, remove } = await openReview();
    await user.click(box(/^PHS150/));
    await user.click(box(KEEP));
    expect(box(BACKUP)).toBeChecked();
    await user.click(box(BACKUP));
    await user.click(
      within(dialog).getByRole("button", { name: "Keep PHS190 and stop suggesting it" }),
    );
    expect(await screen.findByText("PHS190 won't be suggested again")).toBeInTheDocument();

    expect(box(/^PHS150/)).not.toBeChecked();
    expect(box(KEEP)).toBeChecked();
    expect(box(BACKUP)).not.toBeChecked();
    await previewed(dialog);
    await user.click(within(dialog).getByRole("button", { name: "Remove 1 course" }));
    expect(remove.mock.calls).toEqual([
      [
        [FINISHING],
        {
          reason: null,
          keep_downloaded_files: true,
          purge_now: false,
          delete_pre_update_backup: false,
        },
      ],
    ]);
  });

  it("stay when a sync changes the suggestions; a course that isn't one any more drops out", async () => {
    const { user, dialog, box, suggest } = await openReview();
    await user.click(box(/^PHS150/));
    await user.click(box(KEEP));
    await suggest([]);
    await waitFor(() =>
      expect(within(dialog).queryByRole("checkbox", { name: /^PHS140/ })).toBeNull(),
    );
    expect(box(/^PHS150/)).not.toBeChecked();
    expect(box(/^PHS190/)).toBeChecked();
    expect(box(KEEP)).toBeChecked();
    expect(within(dialog).getByRole("button", { name: "Remove 1 course" })).toBeInTheDocument();
  });

  it("start from the suggestions again at the next opening", async () => {
    const { user, dialog, box } = await openReview();
    await user.click(box(/^PHS150/));
    await user.click(box(KEEP));
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(screen.getByRole("button", { name: "Review" }));
    const again = within(await screen.findByRole("dialog"));
    expect(again.getByRole("checkbox", { name: /^PHS150/ })).toBeChecked();
    expect(again.getByRole("checkbox", { name: KEEP })).not.toBeChecked();
  });

  it("wait for the preview of the ticked courses before Remove works", async () => {
    const { user, dialog, box, preview, remove } = await openReview();
    await user.click(box(KEEP));
    const answer = preview.getMockImplementation() as PageLampApi["removalPreview"];
    const { held, arrive } = holdBack();
    preview.mockImplementation(async (ids) => {
      await held;
      return answer(ids);
    });
    expect(part(dialog, "What will be deleted").getByText("3 materials")).toBeInTheDocument();

    await user.click(box(/^PHS150/));
    const details = within(dialog).getByText("What will be deleted").closest(".pl-callout");
    expect(details).toHaveAttribute("aria-busy", "true");
    // The box and its tick are still there.
    expect(box(KEEP)).toBeChecked();
    expect(removeButton(dialog)).toHaveAttribute("aria-disabled", "true");
    // aria-disabled lets a click through: the handler refuses it too.
    await user.click(removeButton(dialog));
    expect(remove).not.toHaveBeenCalled();
    expect(screen.queryByText("Something unexpected went wrong.")).toBeNull();

    await arrive();
    await previewed(dialog);
    expect(part(dialog, "What will be deleted").getByText("2 materials")).toBeInTheDocument();
    expect(removeButton(dialog)).not.toHaveAttribute("aria-disabled");
    await user.click(removeButton(dialog));
    expect(remove.mock.calls[0]).toEqual([
      [FINISHING, INACTIVE],
      expect.objectContaining({ keep_downloaded_files: true, delete_pre_update_backup: true }),
    ]);
  });

  it("show a failed preview with a way to try again, and Remove waits for it", async () => {
    const { user, dialog, box, preview, remove } = await openReview();
    await user.click(box(KEEP));
    preview.mockRejectedValueOnce(new ApiError("internal", "Synthetic failure"));
    await user.click(box(/^PHS150/));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("Something unexpected went wrong.");
    expect(within(dialog).queryByText("What will be deleted")).toBeNull();
    expect(box(KEEP)).toBeChecked();
    expect(removeButton(dialog)).toHaveAttribute("aria-disabled", "true");
    await user.click(removeButton(dialog));
    expect(remove).not.toHaveBeenCalled();

    await user.click(within(alert).getByRole("button", { name: "Try again" }));
    await previewed(dialog);
    expect(within(dialog).queryByRole("alert")).toBeNull();
    await user.click(removeButton(dialog));
    expect(remove.mock.calls[0]?.[1]).toMatchObject({ keep_downloaded_files: true });
  });

  it("leave a course alone from the click on Keep, and tick it again if that fails", async () => {
    const { user, dialog, box, remove, api: mock } = await openReview();
    const { held, arrive } = holdBack();
    vi.spyOn(mock, "snoozeRemovalSuggestions").mockImplementation(async () => {
      await held;
      throw new ApiError("internal", "Synthetic failure");
    });
    await user.click(
      within(dialog).getByRole("button", { name: "Keep PHS190 and stop suggesting it" }),
    );
    expect(box(/^PHS190/)).not.toBeChecked();
    expect(within(dialog).getByRole("button", { name: "Remove 2 courses" })).toBeInTheDocument();
    await arrive();
    expect(await screen.findByText("Something unexpected went wrong.")).toBeInTheDocument();
    expect(box(/^PHS190/)).toBeChecked();

    vi.mocked(mock.snoozeRemovalSuggestions).mockImplementation(() => new Promise(() => {}));
    await user.click(
      within(dialog).getByRole("button", { name: "Keep PHS190 and stop suggesting it" }),
    );
    await previewed(dialog);
    await user.click(removeButton(dialog));
    expect(await screen.findByText("2 courses removed")).toBeInTheDocument();
    expect(remove.mock.calls[0]?.[0]).not.toContain(INACTIVE);
  });

  it("save one course's Keep without holding up the others", async () => {
    const { user, dialog, api: mock } = await openReview();
    const { held, arrive } = holdBack();
    const snooze = mock.snoozeRemovalSuggestions;
    vi.spyOn(mock, "snoozeRemovalSuggestions").mockImplementationOnce(async (ids, kind) => {
      await held;
      return snooze(ids, kind);
    });
    const keep = (code: string) =>
      within(dialog).getByRole("button", { name: `Keep ${code} and stop suggesting it` });
    await user.click(keep("PHS190"));
    await waitFor(() => expect(keep("PHS190")).toHaveAttribute("aria-disabled", "true"));
    expect(keep("PHS150")).not.toHaveAttribute("aria-disabled");
    await user.click(keep("PHS150"));
    expect(await screen.findByText("PHS150 won't be suggested again")).toBeInTheDocument();
    expect(keep("PHS190")).toHaveAttribute("aria-disabled", "true");
    await arrive();
    expect(await screen.findByText("PHS190 won't be suggested again")).toBeInTheDocument();
  });

  it("stand still while removing, also when a refresh already leaves those courses out", async () => {
    const { user, dialog, box, remove, api: mock, queryClient } = await openReview();
    const { held, arrive } = holdBack();
    const summary = vi.mocked(mock.lifecycleSummary);
    const answer = summary.getMockImplementation() as PageLampApi["lifecycleSummary"];
    remove.mockImplementation(async () => {
      await held;
      throw new ApiError("internal", "Synthetic failure");
    });
    await user.click(box(/^PHS150/));
    await previewed(dialog);
    await user.click(removeButton(dialog));
    await waitFor(() => expect(box(/^PHS140/)).toBeDisabled());
    for (const name of [/^PHS150/, /^PHS190/, KEEP, BACKUP]) expect(box(name)).toBeDisabled();
    expect(
      within(dialog).getByRole("button", { name: "Keep PHS190 and stop suggesting it" }),
    ).toBeDisabled();

    summary.mockImplementation(async () => ({
      ...(await answer()),
      suggested: [ENDED],
    }));
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    await settled();
    expect(box(/^PHS140/)).toBeChecked();
    expect(box(/^PHS190/)).toBeChecked();
    expect(within(dialog).getByText("What will be deleted")).toBeInTheDocument();
    expect(within(dialog).queryByText("Tick at least one course to remove.")).toBeNull();

    // With the answer the lists count again.
    await arrive();
    expect(await screen.findByText("Something unexpected went wrong.")).toBeInTheDocument();
    await waitFor(() =>
      expect(within(dialog).queryByRole("checkbox", { name: /^PHS140/ })).toBeNull(),
    );
    expect(box(/^PHS150/)).toBeEnabled();
  });

  it("read the lists again when a ticked course is gone", async () => {
    const { user, dialog, box, preview, remove, api: mock } = await openReview();
    // Removed elsewhere, e.g. with the CLI: the preview knows no such course.
    const answer = preview.getMockImplementation() as PageLampApi["removalPreview"];
    preview.mockImplementation(async (ids) => {
      if (ids.includes(ENDED)) throw new ApiError("not_found", "Synthetic: removed elsewhere");
      return answer(ids);
    });
    await user.click(box(/^PHS190/));
    const alert = await within(dialog).findByRole("alert");
    const summary = vi.mocked(mock.lifecycleSummary);
    const read = summary.getMockImplementation() as PageLampApi["lifecycleSummary"];
    summary.mockImplementation(async () => {
      const list = await read();
      return { ...list, suggested: list.suggested.filter((id) => id !== ENDED) };
    });
    await user.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(within(dialog).queryByRole("alert")).toBeNull());
    await previewed(dialog);
    expect(within(dialog).queryByRole("checkbox", { name: /^PHS150/ })).toBeNull();
    await user.click(removeButton(dialog));
    expect(remove.mock.calls[0]?.[0]).toEqual([FINISHING]);
  });

  it("ask to keep files only for courses that have any", async () => {
    const { user, dialog, box, preview, remove } = await openReview();
    const answer = preview.getMockImplementation() as PageLampApi["removalPreview"];
    preview.mockImplementation(async (ids) => {
      const real = await answer(ids);
      return {
        ...real,
        items: real.items.map((i) =>
          i.course_id === FINISHING ? i : { ...i, downloaded_files: 0, downloaded_bytes: 0 },
        ),
      };
    });
    await user.click(box(KEEP));
    await user.click(box(/^PHS140/));
    await previewed(dialog);
    expect(within(dialog).queryByRole("checkbox", { name: KEEP })).toBeNull();
    await user.click(removeButton(dialog));
    expect(remove.mock.calls[0]?.[1]).toMatchObject({ keep_downloaded_files: false });
  });

  it("stay on screen until the removal's answer is there", async () => {
    const { user, dialog, remove, api: mock } = await openReview();
    const real = createMockApi({ latencyMs: 0, syncStepMs: 0, scenario: "phases" });
    const { held, arrive } = holdBack();
    remove.mockImplementation(async (ids, options) => {
      await held;
      return real.removeCourses(ids, options);
    });
    await user.click(removeButton(dialog));
    const cancel = within(dialog).getByRole("button", { name: "Cancel" });
    await waitFor(() => expect(cancel).toHaveAttribute("aria-disabled", "true"));
    await user.click(cancel);
    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog")).toBe(dialog);
    await arrive();
    expect(await screen.findByText("3 courses removed")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(mock.removeCourses).toHaveBeenCalledTimes(1);
  });

  it("undo once for a double click on Undo", async () => {
    const { user, dialog, api: mock } = await openReview();
    const restore = vi.spyOn(mock, "restoreCourse");
    await user.click(removeButton(dialog));
    clickTwice(await screen.findByRole("button", { name: "Undo" }));
    // Three courses, one after the other.
    expect(await screen.findByText("Removal undone", {}, { timeout: 5000 })).toBeInTheDocument();
    await settled();
    expect(restore).toHaveBeenCalledTimes(3);
    expect(screen.queryByText("We couldn't find that.")).toBeNull();
    // They are back on the screen, too.
    expect(await screen.findByText("3 courses look finished")).toBeInTheDocument();
  });

  it("send one removal for a double click", async () => {
    const { dialog, remove } = await openReview();
    clickTwice(removeButton(dialog));
    expect(await screen.findByText("3 courses removed")).toBeInTheDocument();
    expect(remove).toHaveBeenCalledTimes(1);
  });

  it("work offline: nothing here needs the network", async () => {
    const { user, dialog, box } = await openReview();
    onlineManager.setOnline(false);
    await user.click(box(/^PHS150/));
    await previewed(dialog);
    await user.click(removeButton(dialog));
    expect(await screen.findByText("2 courses removed")).toBeInTheDocument();
    // The page behind it is read again as well, and so it is after the Undo.
    const links = () => screen.queryAllByRole("link", { name: /^PHS140/ });
    await waitFor(() => expect(links()).toHaveLength(0));
    await user.click(screen.getByRole("button", { name: "Undo" }));
    expect(await screen.findByText("Removal undone")).toBeInTheDocument();
    await waitFor(() => expect(links()).not.toHaveLength(0));
  });

  it("read the suggestions again after an error", async () => {
    const { user, dialog, remove, api: mock } = await openReview();
    remove.mockRejectedValue(new ApiError("not_found", "Synthetic: removed elsewhere"));
    const read = vi.mocked(mock.lifecycleSummary);
    read.mockClear();
    await user.click(removeButton(dialog));
    expect(await screen.findByText("We couldn't find that.")).toBeInTheDocument();
    expect(read).toHaveBeenCalled();
    expect(removeButton(dialog)).toBeInTheDocument();
  });

  describe("Delete now", () => {
    /** Removes the three with "Delete now", whose report the test changes. */
    async function deleteNow(changed: { not_set_aside?: string[]; failed?: string[] }) {
      const mock = api("phases");
      const remove = mock.removeCourses;
      vi.spyOn(mock, "removeCourses").mockImplementation(async (ids, options) => ({
        ...(await remove(ids, options)),
        ...changed,
      }));
      const { user, dialog, box } = await openReview(mock);
      await user.click(box("Delete now instead of in 7 days"));
      await user.click(removeButton(dialog));
    }
    const SET_ASIDE = /^Some data isn't deleted yet: the files to keep couldn't be set aside/;
    const ERROR =
      "Some data isn't deleted yet because of an unexpected error. Try “Delete now” again in Settings → Removed courses.";

    it("counts only the courses whose data is gone", async () => {
      await deleteNow({ not_set_aside: [FINISHING] });
      expect(await screen.findByText(SET_ASIDE)).toBeInTheDocument();
      expect(screen.getByText(/^2 courses deleted\./)).toBeInTheDocument();
      expect(screen.queryByText(ERROR)).toBeNull();
    });

    it("doesn't blame open files for another error", async () => {
      await deleteNow({ failed: [FINISHING, ENDED] });
      expect(await screen.findByText(ERROR)).toBeInTheDocument();
      expect(screen.getByText(/^PHS190 deleted\./)).toBeInTheDocument();
      expect(screen.queryByText(SET_ASIDE)).toBeNull();
    });
  });

  it("say which course an Undo couldn't bring back, and undo the others", async () => {
    const { user, dialog, api: mock } = await openReview();
    const restore = mock.restoreCourse;
    vi.spyOn(mock, "restoreCourse").mockImplementation(async (id) =>
      id === ENDED ? NOT_MOVED : restore(id),
    );
    await user.click(removeButton(dialog));
    await user.click(await screen.findByRole("button", { name: "Undo" }));
    expect(
      await screen.findByText(
        "Couldn't restore PHS150: its downloaded files couldn't be moved. Close any that are open, then try again.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("Removal undone")).toBeNull();
    expect((await mock.removedCourses()).map((r) => r.removed_id)).toEqual([ENDED]);
  });

  it("say where an Undo works later when a sync started as the dialog closed", async () => {
    const { user, dialog, api: mock } = await openReview();
    vi.spyOn(mock, "restoreCourse").mockRejectedValue(
      new ApiError("busy", "A sync is running. Try again when it finishes."),
    );
    await user.click(removeButton(dialog));
    await user.click(await screen.findByRole("button", { name: "Undo" }));
    expect(
      await screen.findAllByText(
        "A sync is running. You can undo this in Settings → Removed courses when it finishes.",
      ),
    ).toHaveLength(1);
    expect(screen.queryByText("Removal undone")).toBeNull();
  });

  it("undo the others too when one ends in an error", async () => {
    const { user, dialog, api: mock } = await openReview();
    const restore = mock.restoreCourse;
    vi.spyOn(mock, "restoreCourse").mockImplementation(async (id) => {
      if (id === FINISHING) throw new ApiError("not_found", "Synthetic: undone elsewhere");
      return restore(id);
    });
    await user.click(removeButton(dialog));
    await user.click(await screen.findByRole("button", { name: "Undo" }));
    expect(await screen.findByText("We couldn't find that.")).toBeInTheDocument();
    expect(screen.queryByText("Removal undone")).toBeNull();
    expect((await mock.removedCourses()).map((r) => r.removed_id)).toEqual([FINISHING]);
  });
});

describe("Removed courses in Settings", () => {
  async function openRemoved(mock = api("removed")) {
    const result = renderRoute(paths.settings, { api: mock });
    const list = await screen.findByRole("list", { name: "Removed courses" });
    const row = (code: string) => {
      const item = within(list)
        .getAllByRole("listitem")
        .find((li) => li.textContent?.startsWith(code));
      if (!item) throw new Error(`No row for ${code}`);
      return item;
    };
    /** A row's button, by its visible text: its name goes on with the course. */
    const button = (code: string, action: string) => {
      const found = within(row(code)).getByRole("button", {
        name: new RegExp(`^${action}: ${code}`),
      });
      expect(found).toHaveTextContent(new RegExp(`^${action}$`));
      return found;
    };
    const id = async (code: string) =>
      (await mock.removedCourses()).find((r) => r.code?.startsWith(code))?.removed_id as string;
    /** Presses a row's button that asks first, and confirms. */
    const confirmed = async (code: string, action: string) => {
      await result.user.click(button(code, action));
      const confirm = await screen.findByRole("alertdialog");
      await result.user.click(within(confirm).getByRole("button", { name: action }));
    };
    return { ...result, list, row, button, id, confirmed, api: mock };
  }

  it("reads the list again for whoever comes back to it", async () => {
    const mock = api("removed");
    // With the app's own idea of how long an answer holds.
    const { router } = renderRoute(paths.settings, { api: mock, queryClient: createQueryClient() });
    const list = () => screen.findByRole("list", { name: "Removed courses" });
    const restoring = await within(await list()).findByRole("button", { name: /^Restore again/ });
    expect(restoring).toBeInTheDocument();
    await act(() => router.navigate(paths.courses));
    expect(screen.queryByRole("list", { name: "Removed courses" })).toBeNull();

    // The restore ended meanwhile.
    const rows = await mock.removedCourses();
    vi.spyOn(mock, "removedCourses").mockResolvedValue(
      rows.filter((row) => row.state !== "restoring"),
    );
    await act(() => router.navigate(paths.settings));
    await list();
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: /^Restore again/ })).toBeNull(),
    );
  });

  it("lists pending and purged courses with the right actions", async () => {
    const { row, list, button } = await openRemoved();
    const pending = within(row("DEM101H5"));
    expect(pending.getByText(/its data is deleted in 3 days$/)).toBeInTheDocument();
    expect(button("DEM101H5", "Undo")).toBeInTheDocument();
    expect(button("DEM101H5", "Delete now")).toBeInTheDocument();

    const purged = within(row("DEM236H5"));
    expect(purged.getByText(/^Data deleted /)).toBeInTheDocument();
    expect(
      purged.getByText(
        "Its downloaded files couldn't be moved to the Trash. PageLamp tries again at each start and each sync.",
      ),
    ).toBeInTheDocument();
    expect(purged.getByRole("button", { name: /^Try again: move DEM236H5/ })).toBeInTheDocument();
    expect(button("DEM236H5", "Delete files permanently")).toBeInTheDocument();
    expect(button("DEM236H5", "Restore")).toBeInTheDocument();
    // Forgetting waits until its files are in the Trash or deleted.
    expect(purged.queryByRole("button", { name: /^Forget/ })).toBeNull();
    expect(button("DEM150H5", "Forget")).toBeInTheDocument();
    // Each button says which course it is for: no two in the list have the same name.
    const names = within(list)
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"));
    expect(names).not.toContain(null);
    expect(new Set(names).size).toBe(names.length);
    // The data summary counts them.
    expect(screen.getAllByText("Removed courses").length).toBeGreaterThan(1);
  });

  it("offers Delete files permanently only after the Trash failed, and asks first", async () => {
    const { user, row, button, api: mock } = await openRemoved();
    const purge = vi.spyOn(mock, "purgeRemovedCourses");
    // Never by default: not while the data waits its 7 days, nor once the files are gone.
    expect(within(row("DEM101H5")).queryByRole("button", { name: /permanently/ })).toBeNull();
    expect(within(row("DEM150H5")).queryByRole("button", { name: /permanently/ })).toBeNull();

    await user.click(button("DEM236H5", "Delete files permanently"));
    let confirm = await screen.findByRole("alertdialog", { name: /files permanently\?$/ });
    expect(
      within(confirm).getByText(
        /^They couldn't be moved to the Trash, so they would be deleted for good, with any files you put/,
      ),
    ).toBeInTheDocument();
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(purge).not.toHaveBeenCalled();

    await user.click(button("DEM236H5", "Delete files permanently"));
    confirm = await screen.findByRole("alertdialog", { name: /files permanently\?$/ });
    await user.click(within(confirm).getByRole("button", { name: "Delete files permanently" }));
    expect(await screen.findByText(/files were deleted permanently$/)).toBeInTheDocument();
    const removedId = (await mock.removedCourses()).find((r) =>
      r.code?.startsWith("DEM236"),
    )?.removed_id;
    expect(purge.mock.calls).toEqual([[[removedId], true]]);
    await waitFor(() =>
      expect(within(row("DEM236H5")).queryByText(/couldn't be moved to the Trash/)).toBeNull(),
    );
  });

  it("never deletes files for good from Delete now or Try again", async () => {
    const { user, row, button, api: mock } = await openRemoved();
    const purge = vi.spyOn(mock, "purgeRemovedCourses");

    // The mock's Trash still refuses these files: they stay waiting, and it says so.
    await user.click(
      within(row("DEM236H5")).getByRole("button", { name: /^Try again: move DEM236H5/ }),
    );
    expect(await screen.findByText(/^Still couldn't move DEM236H5/)).toBeInTheDocument();
    expect(within(row("DEM236H5")).getByText(/couldn't be moved to the Trash/)).toBeInTheDocument();
    await settled();
    expect(within(row("DEM236H5")).getByRole("button", { name: /^Try again: / })).toHaveFocus();

    await user.click(button("DEM101H5", "Delete now"));
    const confirm = await screen.findByRole("alertdialog", { name: /^Delete DEM101H5/ });
    await user.click(within(confirm).getByRole("button", { name: "Delete now" }));
    expect(await screen.findByText(/data was deleted$/)).toBeInTheDocument();

    expect(purge.mock.calls.map(([, permanent]) => permanent)).toEqual([false, false]);
  });

  it("says before Delete now where the downloaded files go", async () => {
    const mock = api("removed");
    const list = await mock.removedCourses();
    let change: Partial<RemovedCourse> = {};
    vi.spyOn(mock, "removedCourses").mockImplementation(async () =>
      list.map((r) => ({ ...r, ...change })),
    );
    const short =
      "You can't undo this. Restoring means syncing the course again, if its source still lists it.";
    for (const [changed, text] of [
      [
        { source_kind: "canvas", keep_files: false },
        "You can't undo this. If there are files in its download folder, they go to the Trash, including any you put there yourself, unless a course of another source uses that folder. Restoring means syncing the course again, if its source still lists it.",
      ],
      [{ source_kind: "canvas", keep_files: true }, short],
      [{ source_kind: "folder", keep_files: false }, short],
    ] as const) {
      change = changed;
      const { user, button, unmount } = await openRemoved(mock);
      await user.click(button("DEM101H5", "Delete now"));
      const confirm = await screen.findByRole("alertdialog", { name: /^Delete DEM101H5/ });
      expect(confirm).toHaveAccessibleDescription(text);
      unmount();
    }
  });

  it("offers Restore again for a restore that didn't finish", async () => {
    const { user, row, button, api: mock } = await openRemoved();
    const restore = vi.spyOn(mock, "restoreCourse");
    const stuck = within(row("PHS150"));
    // Also true while it runs: the CLI, or this app before the student left Settings, started it.
    expect(
      stuck.getByText(
        "This restore is still running, or it was interrupted. PageLamp sorts it out at the next sync, or you can restore it again.",
      ),
    ).toBeInTheDocument();
    expect(stuck.queryByRole("button", { name: /^Forget/ })).toBeNull();
    await user.click(button("PHS150", "Restore again"));
    expect(await screen.findByText("PHS150 is back in your courses")).toBeInTheDocument();
    expect(restore).toHaveBeenCalledWith("canvas:canvas.demo.test/course/PHS150");
  });

  it("says when the pre-update backup couldn't be deleted with the data", async () => {
    const { id, confirmed, api: mock } = await openRemoved();
    vi.spyOn(mock, "purgeRemovedCourses").mockResolvedValue({
      ...PURGE,
      purged: [await id("DEM101H5")],
      backup_failed: true,
    });
    await confirmed("DEM101H5", "Delete now");
    expect(
      await screen.findByText(
        "The pre-update backup couldn't be deleted. It's still in the data folder, and PageLamp tries again at each start and each sync.",
      ),
    ).toBeInTheDocument();
  });

  it("undoes a pending removal", async () => {
    const { user, button, api: mock } = await openRemoved();
    await user.click(button("DEM101H5", "Undo"));
    expect(
      await screen.findByText(/^DEM101H5 F LEC0101 \d{5} is back in your courses$/),
    ).toBeInTheDocument();
    expect((await mock.listCourses()).some((c) => c.course.code?.startsWith("DEM101"))).toBe(true);
  });

  it("says why a purged course can't be restored", async () => {
    const { user, button } = await openRemoved();
    await user.click(button("DEM150H5", "Restore"));
    expect(
      await screen.findByText(
        /^Couldn't restore DEM150H5 S LEC0101 \d{5}: Canvas restricts access to it\.$/,
      ),
    ).toBeInTheDocument();
  });

  it("names the student's folder, not Canvas, when a folder course isn't there any more", async () => {
    const { user, button, api: mock } = await openRemoved();
    const list = await mock.removedCourses();
    vi.spyOn(mock, "removedCourses").mockResolvedValue(
      list.map((r) => ({ ...r, source_kind: "folder" as const })),
    );
    vi.spyOn(mock, "restoreCourse").mockResolvedValue({
      restored: false,
      course_id: null,
      warnings: [],
      failure: "not_listed",
      files_kept: false,
    });
    await user.click(button("DEM150H5", "Restore"));
    // The first answer is read again as the restore settles: now a folder course.
    expect(await screen.findByText(/: Canvas no longer lists it\.$/)).toBeInTheDocument();
    await user.click(button("DEM150H5", "Restore"));
    expect(
      await screen.findByText(/: its folder isn't in your course folder any more\.$/),
    ).toBeInTheDocument();
    // Its sync had nothing more to say.
    expect(screen.queryByText(/^The sync for this had/)).toBeNull();
  });

  it("says a removal past its 7 days can go at any time, not in 0 days", async () => {
    const mock = api("removed");
    const list = await mock.removedCourses();
    vi.spyOn(mock, "removedCourses").mockResolvedValue(
      list.map((r) => (r.state === "pending" ? { ...r, purge_in_days: 0 } : r)),
    );
    renderRoute(paths.settings, { api: mock });
    expect(
      await screen.findByText(
        / · its data can be deleted at any time now \(if that fails, PageLamp tries again at each start and each sync\)$/,
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/in 0 days/)).toBeNull();
  });

  it("says when Delete now leaves the data, as the files to keep couldn't be set aside", async () => {
    const mock = api("demo");
    const id = (await mock.listCourses())[0]?.course.id as string;
    await mock.removeCourses([id], {
      reason: null,
      keep_downloaded_files: true,
      purge_now: false,
      delete_pre_update_backup: false,
    });
    vi.spyOn(mock, "purgeRemovedCourses").mockResolvedValue({ ...PURGE, not_set_aside: [id] });
    const { user } = renderRoute(paths.settings, { api: mock });
    await user.click(await screen.findByRole("button", { name: /^Delete now: / }));
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Delete now" }));
    expect(
      await screen.findByText(/data isn't deleted yet: the files to keep couldn't be set aside/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/data was deleted$/)).toBeNull();
    // Nothing changed, so the focus is back on the button.
    await settled();
    expect(screen.getByRole("button", { name: /^Delete now: / })).toHaveFocus();
  });

  it("says where a Canvas course's kept files are, once they are there", async () => {
    const mock = api("demo");
    const ids = (await mock.listCourses()).map((c) => c.course);
    const id = ids[0]?.id as string;
    await mock.removeCourses([id], {
      reason: null,
      keep_downloaded_files: true,
      purge_now: false,
      delete_pre_update_backup: false,
    });
    const list = await mock.removedCourses();
    const listed = vi.spyOn(mock, "removedCourses");
    const where = /kept in the data folder, in a folder whose name ends in “\(kept\)”/;
    for (const [source_kind, state, soon, there] of [
      ["canvas", "pending", true, false],
      ["canvas", "purged", false, true],
      // A folder course has no downloaded files.
      ["folder", "purged", false, false],
    ] as const) {
      listed.mockResolvedValue(list.map((r) => ({ ...r, source_kind, state })));
      const { unmount } = renderRoute(paths.settings, { api: mock });
      await screen.findByRole("list", { name: "Removed courses" });
      expect(screen.queryAllByText("Downloaded files will be kept.")).toHaveLength(soon ? 1 : 0);
      expect(screen.queryAllByText(where)).toHaveLength(there ? 1 : 0);
      unmount();
    }
  });

  it("says so when the files can't be deleted for good either", async () => {
    const { id, confirmed, api: mock } = await openRemoved();
    vi.spyOn(mock, "purgeRemovedCourses").mockResolvedValue({
      ...PURGE,
      files_pending: [await id("DEM236H5")],
    });
    await confirmed("DEM236H5", "Delete files permanently");
    expect(
      // Some of them may be gone all the same.
      await screen.findByText(
        /^Not all of DEM236H5.*'s files could be deleted\. What's left is still in the data folder\.$/,
      ),
    ).toBeInTheDocument();
  });

  it("passes on what the sync of a restore said, also when the course isn't back", async () => {
    const { user, button, api: mock } = await openRemoved();
    const [removed] = await mock.removedCourses();
    if (!removed) throw new Error("nothing removed");
    vi.spyOn(mock, "restoreCourse").mockResolvedValue({
      restored: false,
      course_id: null,
      warnings: ["One thing", "Another", "One thing"],
      failure: "not_listed",
      files_kept: false,
    });
    await user.click(button("DEM150H5", "Restore"));
    expect(await screen.findByText(/^Couldn't restore DEM150H5 .*Canvas/)).toBeInTheDocument();
    expect(
      await screen.findByText("The sync for this had 2 warnings. Sources & sync has the details."),
    ).toBeInTheDocument();
    expect(Object.values(useSyncStore.getState().earlier)).toEqual([
      {
        sourceId: removed.source_id,
        label: expect.not.stringContaining(":"),
        warnings: ["One thing", "Another"],
      },
    ]);
  });

  it("forgets a purged course after asking", async () => {
    const { user, button, list } = await openRemoved();
    await user.click(button("DEM150H5", "Forget"));
    const confirm = await screen.findByRole("alertdialog", { name: /^Forget DEM150H5/ });
    expect(confirm).toHaveAccessibleDescription(
      "PageLamp forgets the course and your settings for it (AI policy, AI access, dates, whether it was hidden). If its source still lists it, the next sync adds it back with default settings, and your AI app can read it. If there are files in its download folder, they stay in the data folder, under a name that ends in “(kept)”, or where they are if a course of another source uses that folder.",
    );
    await user.click(within(confirm).getByRole("button", { name: "Forget" }));
    expect(
      await screen.findByText(
        /was forgotten\. If its source still lists it, the next sync adds it back\.$/,
      ),
    ).toBeInTheDocument();
    await waitFor(() => expect(within(list).queryByText(/^DEM150H5/)).toBeNull());
    // Its row is gone: the list takes the focus.
    await waitFor(() => expect(list.parentElement).toHaveFocus());
  });

  it("says nothing of a download folder before forgetting a folder's course", async () => {
    const mock = api("removed");
    const list = await mock.removedCourses();
    vi.spyOn(mock, "removedCourses").mockResolvedValue(
      list.map((r) => ({ ...r, source_kind: "folder" as const })),
    );
    const { user, button } = await openRemoved(mock);
    await user.click(button("DEM150H5", "Forget"));
    expect(
      await screen.findByRole("alertdialog", { name: /^Forget DEM150H5/ }),
    ).toHaveAccessibleDescription(
      "PageLamp forgets the course and your settings for it (AI policy, AI access, dates, whether it was hidden). If its source still lists it, the next sync adds it back with default settings, and your AI app can read it.",
    );
  });

  it("shows that files to keep can hold up a removal past its 7 days", async () => {
    const mock = api("removed");
    const list = await mock.removedCourses();
    const listed = vi.spyOn(mock, "removedCourses");
    const held =
      / · its data is deleted once the files to keep can be set aside \(close any that are open\)$/;
    for (const [source_kind, keep_files, shown] of [
      ["canvas", true, true],
      ["canvas", false, false],
      // A folder course has no files to set aside.
      ["folder", true, false],
    ] as const) {
      listed.mockResolvedValue(
        list.map((r) =>
          r.state === "pending" ? { ...r, purge_in_days: 0, source_kind, keep_files } : r,
        ),
      );
      const { unmount } = renderRoute(paths.settings, { api: mock });
      await screen.findByRole("list", { name: "Removed courses" });
      expect(screen.queryAllByText(held)).toHaveLength(shown ? 1 : 0);
      expect(screen.queryAllByText(/ · its data can be deleted at any time now \(/)).toHaveLength(
        shown ? 0 : 1,
      );
      unmount();
    }
  });

  it("doesn't blame open files when Delete now met another error", async () => {
    const { button, id, confirmed, api: mock } = await openRemoved();
    const read = vi.spyOn(mock, "removedCourses");
    vi.spyOn(mock, "purgeRemovedCourses").mockResolvedValue({
      ...PURGE,
      failed: [await id("DEM101H5")],
    });
    await confirmed("DEM101H5", "Delete now");
    expect(
      await screen.findByText(
        /^DEM101H5.*'s data isn't deleted yet because of an unexpected error\. Try again\.$/,
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/couldn't be set aside/)).toBeNull();
    expect(screen.queryByText(/data was deleted$/)).toBeNull();
    expect(read).toHaveBeenCalled();
    // Nothing changed: the focus is back on the button, not on the list.
    await settled();
    expect(button("DEM101H5", "Delete now")).toHaveFocus();
  });

  it("says the files are still waiting when trying again met another error", async () => {
    const { user, row, id, api: mock } = await openRemoved();
    vi.spyOn(mock, "purgeRemovedCourses").mockResolvedValue({
      ...PURGE,
      failed: [await id("DEM236H5")],
    });
    const again = within(row("DEM236H5")).getByRole("button", { name: /^Try again: move/ });
    await user.click(again);
    // Its data is deleted already, so the text is about the files.
    expect(await screen.findByText(/^Still couldn't move DEM236H5/)).toBeInTheDocument();
    expect(screen.queryByText(/data isn't deleted yet/)).toBeNull();
    await settled();
    expect(again).toHaveFocus();
  });

  it("doesn't say data is still there when another window deleted it first", async () => {
    const { confirmed, api: mock } = await openRemoved();
    // The facade has nothing left to do for a course that is purged already.
    vi.spyOn(mock, "purgeRemovedCourses").mockResolvedValue(PURGE);
    await confirmed("DEM101H5", "Delete now");
    expect(await screen.findByText(/^DEM101H5.*'s data was deleted$/)).toBeInTheDocument();
    expect(screen.queryByText(/isn't deleted yet/)).toBeNull();
  });

  it("purges once for a double click on the confirmation", async () => {
    const { user, button, api: mock } = await openRemoved();
    const purge = vi.spyOn(mock, "purgeRemovedCourses");
    await user.click(button("DEM101H5", "Delete now"));
    const confirm = await screen.findByRole("alertdialog");
    clickTwice(within(confirm).getByRole("button", { name: "Delete now" }));
    expect(await screen.findByText(/data was deleted$/)).toBeInTheDocument();
    expect(purge).toHaveBeenCalledTimes(1);
  });

  it("keeps the focus in the list when an action changes a row's buttons", async () => {
    const { user, list, row, button, confirmed, api: mock } = await openRemoved();
    const inList = () => waitFor(() => expect(list.parentElement).toHaveFocus());
    const focus = vi.spyOn(list.parentElement as HTMLElement, "focus");
    await confirmed("DEM101H5", "Delete now");
    await waitFor(() => expect(button("DEM101H5", "Restore")).toBeInTheDocument());
    await inList();
    // Without scrolling to the list: the student may have scrolled on.
    for (const call of focus.mock.calls) expect(call).toEqual([{ preventScroll: true }]);
    expect(focus).toHaveBeenCalled();

    // "Restore again" that fails leaves Restore and Forget.
    act(() => button("PHS150", "Restore again").focus());
    const restore = vi.spyOn(mock, "restoreCourse");
    const rows = await mock.removedCourses();
    const listed = vi.spyOn(mock, "removedCourses");
    listed.mockResolvedValue(
      rows.map((r) => (r.state === "restoring" ? { ...r, state: "purged" as const } : r)),
    );
    restore.mockResolvedValueOnce({ ...NOT_MOVED, failure: "offline" });
    await user.click(button("PHS150", "Restore again"));
    expect(
      await screen.findByText(
        "Couldn't restore PHS150: PageLamp couldn't reach Canvas. Check your internet connection, or try again later.",
      ),
    ).toBeInTheDocument();
    await inList();
    listed.mockRestore();
    restore.mockRestore();

    // "Try again", which has no dialog: this time the Trash takes the files.
    const purge = mock.purgeRemovedCourses;
    vi.spyOn(mock, "purgeRemovedCourses").mockImplementationOnce(async (ids) => ({
      ...(await purge(ids, true)),
      deleted_permanently: [],
    }));
    await user.click(
      within(row("DEM236H5")).getByRole("button", { name: /^Try again: move DEM236H5/ }),
    );
    // True as well when the student deleted the folder by hand.
    expect(
      await screen.findByText(
        /^DEM236H5.*'s files aren't in the data folder any more\. What was left is in the Trash\.$/,
      ),
    ).toBeInTheDocument();
    await waitFor(() => expect(button("DEM236H5", "Forget")).toBeInTheDocument());
    await inList();
  });

  it("keeps the focus in the list when a button goes away under its open question", async () => {
    const { user, list, button, queryClient, api: mock } = await openRemoved();
    const rows = await mock.removedCourses();
    await user.click(button("DEM101H5", "Delete now"));
    await screen.findByRole("alertdialog");
    // A sync deletes the data meanwhile: the row has other buttons now, and no question.
    vi.spyOn(mock, "removedCourses").mockResolvedValue(
      rows.map((r) => (r.state === "pending" ? { ...r, state: "purged" as const } : r)),
    );
    await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.all }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    await waitFor(() => expect(list.parentElement).toHaveFocus());
  });

  it("keeps the focus where it was lost: a Restore again that couldn't start", async () => {
    const { user, list, button, api: mock } = await openRemoved();
    const restore = vi.spyOn(mock, "restoreCourse");
    // The CLI's restore is still running: the button stays, and so does the focus.
    const first = holdBack();
    restore.mockImplementationOnce(async () => {
      await first.held;
      throw new ApiError("busy", "Synthetic: a sync is running");
    });
    const again = button("PHS150", "Restore again");
    await user.click(again);
    await settled();
    expect(again).toHaveFocus();
    await first.arrive();
    await settled();
    expect(again).toHaveFocus();

    // The files couldn't be moved: the row has Restore and Forget now.
    const rows = await mock.removedCourses();
    restore.mockImplementationOnce(async () => {
      vi.spyOn(mock, "removedCourses").mockResolvedValue(
        rows.map((r) => (r.state === "restoring" ? { ...r, state: "purged" as const } : r)),
      );
      return NOT_MOVED;
    });
    await user.click(again);
    expect(await screen.findByText(/^Couldn't restore PHS150: its downloaded files/)).toBeVisible();
    await waitFor(() => expect(list.parentElement).toHaveFocus());
  });

  it("leaves the focus of a student who went on to something else", async () => {
    const { button, confirmed, api: mock } = await openRemoved();
    const purge = mock.purgeRemovedCourses;
    const { held, arrive } = holdBack();
    vi.spyOn(mock, "purgeRemovedCourses").mockImplementation(async (ids, permanent) => {
      await held;
      return purge(ids, permanent);
    });
    await confirmed("DEM101H5", "Delete now");
    await waitFor(() => expect(button("DEM101H5", "Delete now")).toHaveFocus());
    const elsewhere = button("DEM150H5", "Restore");
    act(() => elsewhere.focus());
    await arrive();
    await waitFor(() => expect(button("DEM101H5", "Restore")).toBeInTheDocument());
    await settled();
    expect(elsewhere).toHaveFocus();
  });

  it("says what to do when Forget can't move files that are still in the folder", async () => {
    const { button, confirmed, api: mock } = await openRemoved();
    vi.spyOn(mock, "forgetRemovedCourse").mockRejectedValue(
      new ApiError("invalid", "Synthetic: files in its folder couldn't be set aside"),
    );
    await confirmed("DEM150H5", "Forget");
    expect(
      await screen.findByText(
        /^Couldn't forget DEM150H5.*: files in its folder couldn't be moved\. Close any that are open, then try again\.$/,
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("Please check what you entered.")).toBeNull();
    expect(button("DEM150H5", "Forget")).toBeInTheDocument();
  });

  it("works offline: nothing here needs the network", async () => {
    const { user, button, confirmed } = await openRemoved();
    onlineManager.setOnline(false);
    try {
      await confirmed("DEM150H5", "Forget");
      expect(await screen.findByText(/^DEM150H5.* was forgotten/)).toBeInTheDocument();
      await user.click(button("DEM101H5", "Undo"));
      expect(await screen.findByText(/^DEM101H5.* is back in your courses$/)).toBeInTheDocument();
      await confirmed("DEM236H5", "Delete files permanently");
      expect(await screen.findByText(/files were deleted permanently$/)).toBeInTheDocument();
    } finally {
      onlineManager.setOnline(true);
    }
  });

  it("tells two courses with the same code apart in the buttons' names", async () => {
    const mock = api("removed");
    const rows = await mock.removedCourses();
    vi.spyOn(mock, "removedCourses").mockResolvedValue(
      rows.map((r, i) => ({ ...r, code: i < 2 ? "DEMO1" : r.code, name: `Synthetic ${i}` })),
    );
    renderRoute(paths.settings, { api: mock });
    const list = await screen.findByRole("list", { name: "Removed courses" });
    const names = within(list)
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"));
    expect(new Set(names).size).toBe(names.length);
    expect(names.filter((name) => name?.endsWith("DEMO1 Synthetic 0"))).not.toHaveLength(0);
    // The code says enough elsewhere.
    expect(names.filter((name) => name?.endsWith("Synthetic 2"))).toHaveLength(0);
  });

  it("says when the Trash took the files after all, instead of a permanent delete", async () => {
    const { list, button, confirmed, api: mock } = await openRemoved();
    const purge = mock.purgeRemovedCourses;
    vi.spyOn(mock, "purgeRemovedCourses").mockImplementation(async (ids, permanent) => ({
      ...(await purge(ids, permanent)),
      deleted_permanently: [],
    }));
    await confirmed("DEM236H5", "Delete files permanently");
    // True as well when the student deleted the folder by hand.
    expect(
      await screen.findByText(
        /^DEM236H5.*'s files aren't in the data folder any more\. What was left is in the Trash\.$/,
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/deleted permanently$/)).toBeNull();
    await waitFor(() => expect(button("DEM236H5", "Forget")).toBeInTheDocument());
    await waitFor(() => expect(list.parentElement).toHaveFocus());
  });

  it("says where files that were still in the folder went at a restore", async () => {
    const kept =
      "Files that were still in the course's folder are kept in the data folder, in a folder whose name ends in “(kept)”.";
    const { user, button, api: mock } = await openRemoved();
    // Also when the restore itself doesn't work out.
    vi.spyOn(mock, "restoreCourse").mockResolvedValueOnce({
      ...NOT_MOVED,
      failure: "offline",
      files_kept: true,
    });
    await user.click(button("DEM150H5", "Restore"));
    expect(
      await screen.findByText(/^Couldn't restore DEM150H5.*couldn't reach Canvas/),
    ).toBeInTheDocument();
    expect(screen.getAllByText(kept)).toHaveLength(1);

    await user.click(button("DEM236H5", "Restore"));
    expect(
      await screen.findByText(/^DEM236H5 F LEC0101 \d{5} is back in your courses$/),
    ).toBeInTheDocument();
    expect(screen.getAllByText(kept)).toHaveLength(2);
  });

  it("says when an Undo couldn't move the files back, and leaves the row", async () => {
    const { user, button, api: mock } = await openRemoved();
    vi.spyOn(mock, "restoreCourse").mockResolvedValue(NOT_MOVED);
    await user.click(button("DEM101H5", "Undo"));
    expect(
      await screen.findByText(
        /^Couldn't restore DEM101H5.*: its downloaded files couldn't be moved\. Close any that are open, then try again\.$/,
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/^Files that were still in/)).toBeNull();
    expect(button("DEM101H5", "Undo")).toHaveFocus();
  });

  it.each([
    ["restoreCourse", "DEM101H5", "Undo", false],
    ["purgeRemovedCourses", "DEM101H5", "Delete now", true],
    ["forgetRemovedCourse", "DEM150H5", "Forget", true],
  ] as const)("reads the list again when %s ends in an error", async (call, code, action, asks) => {
    const { user, button, confirmed, api: mock } = await openRemoved();
    const read = vi.spyOn(mock, "removedCourses");
    vi.spyOn(mock, call).mockRejectedValue(new ApiError("not_found", "Synthetic: gone elsewhere"));
    if (asks) await confirmed(code, action);
    else await user.click(button(code, action));
    expect(await screen.findByText("We couldn't find that.")).toBeInTheDocument();
    expect(read).toHaveBeenCalled();
  });

  it.each(["removed", "demo"] as const)(
    "says the pre-update backup is still there until it can be deleted (%s)",
    async (scenario) => {
      const mock = api(scenario);
      const { unmount } = renderRoute(paths.settings, { api: mock });
      const title = "The pre-update backup couldn't be deleted.";
      const ready = () =>
        scenario === "removed"
          ? screen.findByRole("list", { name: "Removed courses" })
          : screen.findByText("No removed courses.");
      await ready();
      expect(screen.queryByText(title)).toBeNull();
      unmount();

      const status = await mock.status();
      vi.spyOn(mock, "status").mockResolvedValue({ ...status, backup_deletion_failed: true });
      renderRoute(paths.settings, { api: mock });
      await ready();
      const section = screen.getByRole("region", { name: "Removed courses" });
      expect(await within(section).findByText(title)).toBeInTheDocument();
      expect(
        within(section).getByText(
          "It's still in the data folder, and PageLamp tries again at each start and each sync.",
        ),
      ).toBeInTheDocument();
    },
  );
});
