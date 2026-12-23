import { act, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { PageLampApi } from "@/api/client";
import { ApiError } from "@/api/errors";
import { createMockApi, type MockOptions } from "@/api/mock";
import type { Deadline, ExamAhead } from "@/api/types";
import { DEMO101 } from "@/features/course/testing";
import i18n from "@/i18n";
import { paths } from "@/lib/routes";
import { renderRoute } from "@/test/render";

const HOUR = 3_600_000;
const mock = (options: MockOptions = {}) =>
  createMockApi({ latencyMs: 0, syncStepMs: 0, ...options });

/** A deadline `hours` from now. */
function due(title: string, hours: number, more: Partial<Deadline> = {}): Deadline {
  return {
    id: title,
    source_id: "ical:demo",
    course_id: DEMO101,
    course_code: "DEMO101",
    course_name: "Demo",
    title,
    kind: "assignment_due",
    due_at: new Date(Date.now() + hours * HOUR).toISOString(),
    updated_at: "2026-09-01T00:00:00Z",
    ...more,
  };
}

/** The real mock, but with these deadlines, which ticks change. */
function withDeadlines(rows: Deadline[]): PageLampApi {
  const api = mock();
  let list = rows;
  vi.spyOn(api, "listDeadlines").mockImplementation(async (_course, ahead, back) => {
    const from = Date.now() - back * 24 * HOUR;
    const to = Date.now() + ahead * 24 * HOUR;
    return list.filter(({ due_at }) => {
      const at = Date.parse(due_at ?? "");
      return at >= from && at <= to;
    });
  });
  vi.spyOn(api, "setDeadlineDone").mockImplementation(async (id, done) => {
    list = list.map((d) => (d.id === id ? { ...d, done: done ? { by: "student" } : null } : d));
    const row = list.find((d) => d.id === id);
    if (!row) throw new ApiError("not_found", id);
    return row;
  });
  vi.spyOn(api, "examsAhead").mockResolvedValue([]);
  return api;
}

/** Another page in between, so that the list is opened anew. */
async function visit({ router }: ReturnType<typeof renderRoute>, path: string) {
  await act(() => router.navigate(paths.settings));
  await screen.findByRole("heading", { level: 1, name: "Settings" });
  await act(() => router.navigate(path));
}
const open = () => screen.findByRole("region", { name: "Open" });
const box = (name: string) => screen.getByRole("checkbox", { name });
const unfold = async (user: ReturnType<typeof renderRoute>["user"], name: string) =>
  user.click(await screen.findByRole("button", { name }));

describe("Deadlines page", () => {
  it("is in the sidebar and lists what is open, by day and across courses", async () => {
    const { user } = renderRoute(paths.courses);
    const nav = await screen.findByRole("navigation", { name: "Main" });
    await user.click(within(nav).getByRole("link", { name: "Deadlines" }));

    expect(await screen.findByRole("heading", { level: 1, name: "Deadlines" })).toBeInTheDocument();
    const region = await open();
    expect(within(region).getByRole("checkbox", { name: "DEMO101 · Problem Set 2" })).toBeVisible();
    expect(within(region).getByText("Exercise set 3")).toBeInTheDocument();
    // Classes are no deadlines.
    expect(screen.queryByText("Lecture 9")).toBeNull();
    // Handed in, says the mock's Canvas: not among the open ones.
    expect(within(region).queryByText("Seminar presentation")).toBeNull();
    expect(screen.getByText(/^\d+ open in the next 30 days$/)).toBeInTheDocument();
  });

  it("keeps a ticked row in its place, counts it out, and unticking is the undo", async () => {
    const api = withDeadlines([due("Essay", 50), due("Lab", 80)]);
    const { user } = renderRoute(paths.deadlines, { api });
    await screen.findByText("2 open in the next 30 days");

    await user.click(box("DEMO101 · Essay"));
    expect(await screen.findByText("1 open in the next 30 days")).toBeInTheDocument();
    const region = await open();
    expect(within(region).getByRole("checkbox", { name: "DEMO101 · Essay" })).toBeChecked();
    expect(within(region).getByText(/^Done · Assignment/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Done \(/ })).toBeNull();

    await user.click(box("DEMO101 · Essay"));
    expect(await screen.findByText("2 open in the next 30 days")).toBeInTheDocument();
    expect(box("DEMO101 · Essay")).not.toBeChecked();
    expect(api.setDeadlineDone).toHaveBeenLastCalledWith("Essay", false);
  });

  it("moves it to Done when the page is opened again", async () => {
    const api = withDeadlines([due("Essay", 50), due("Lab", 80)]);
    const page = renderRoute(paths.deadlines, { api });
    const { user } = page;
    await user.click(await screen.findByRole("checkbox", { name: "DEMO101 · Essay" }));
    await screen.findByText("1 open in the next 30 days");
    await visit(page, paths.deadlines);

    const region = await open();
    expect(within(region).queryByText("Essay")).toBeNull();
    await unfold(user, "Done (1)");
    expect(screen.getByText(/^Done: you ticked it · /)).toBeInTheDocument();
    // Opened again from there: it stays among the done ones until the next visit.
    await user.click(box("DEMO101 · Essay"));
    expect(await screen.findByRole("button", { name: "Done (1)" })).toBeInTheDocument();
    await waitFor(() => expect(box("DEMO101 · Essay")).not.toBeChecked());
  });

  it("keeps what was due earlier today under Today, and what is older apart", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 8, 25, 14, 0) });
    try {
      const api = withDeadlines([due("Late", -2), due("Missed", -40), due("Tonight", 5)]);
      const { user } = renderRoute(paths.deadlines, { api });
      const region = await open();
      expect(within(region).getByRole("heading", { name: /^Today/ })).toBeInTheDocument();
      const late = within(region).getByText("Late").closest("li");
      expect(within(late as HTMLElement).getByText("2 hours ago")).toBeInTheDocument();
      expect(late).not.toHaveClass("opacity-60");
      expect(within(region).queryByText("Missed")).toBeNull();

      await unfold(user, "Past and not ticked (1)");
      expect(box("DEMO101 · Missed")).not.toBeChecked();
      expect(screen.getByText(/never says that something was handed in/)).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    ["student", "you ticked it", "你标记的"],
    ["submitted", "handed in, says Canvas", "Canvas 显示已提交"],
    ["excused", "excused, says Canvas", "Canvas 显示免交"],
    ["marked_complete", "marked complete in Canvas", "在 Canvas 里标为完成"],
  ] as const)("says who says that it is done: %s", async (by, english, chinese) => {
    const api = withDeadlines([due("Essay", 50, { done: { by } })]);
    const { user } = renderRoute(paths.deadlines, { api });
    await unfold(user, "Done (1)");
    expect(screen.getByText(new RegExp(`^Done: ${english} · `))).toBeInTheDocument();
    expect(i18n.t(`doneBy.${by}`, { lng: "zh-CN" })).toBe(`已完成：${chinese}`);
  });

  it("puts the box back and says so when a tick can't be saved", async () => {
    const api = withDeadlines([due("Essay", 50)]);
    vi.mocked(api.setDeadlineDone).mockRejectedValueOnce(new ApiError("internal", "Boom."));
    const { user } = renderRoute(paths.deadlines, { api });
    await user.click(await screen.findByRole("checkbox", { name: "DEMO101 · Essay" }));

    expect(await screen.findByText("Couldn't save that. Try again.")).toBeInTheDocument();
    expect(box("DEMO101 · Essay")).not.toBeChecked();
    expect(box("DEMO101 · Essay")).toHaveAccessibleDescription("Couldn't save that. Try again.");
    await user.click(box("DEMO101 · Essay"));
    await waitFor(() => expect(screen.queryByText("Couldn't save that. Try again.")).toBeNull());
    expect(box("DEMO101 · Essay")).toBeChecked();
  });

  it.each([
    ["saved", "both"],
    ["not saved", "only the second"],
  ])("quick clicks go one by one, and the box shows the last (first one %s)", async (_, which) => {
    const api = withDeadlines([due("Essay", 50)]);
    const save = vi.mocked(api.setDeadlineDone).getMockImplementation() as (
      id: string,
      done: boolean,
    ) => Promise<Deadline>;
    const answer: (() => void)[] = [];
    vi.mocked(api.setDeadlineDone).mockImplementation(async (id, done) => {
      await new Promise<void>((resolve) => answer.push(resolve));
      if (which !== "both" && done) throw new ApiError("internal", "Boom.");
      return save(id, done);
    });
    const { user } = renderRoute(paths.deadlines, { api });
    await user.click(await screen.findByRole("checkbox", { name: "DEMO101 · Essay" }));
    await waitFor(() => expect(box("DEMO101 · Essay")).toBeChecked());
    await user.click(box("DEMO101 · Essay"));
    await waitFor(() => expect(box("DEMO101 · Essay")).not.toBeChecked());
    // The second waits for the first.
    expect(api.setDeadlineDone).toHaveBeenCalledTimes(1);

    await act(async () => answer[0]?.());
    await waitFor(() => expect(api.setDeadlineDone).toHaveBeenCalledTimes(2));
    // The first one's answer doesn't bring the tick back while the second is on its way.
    expect(box("DEMO101 · Essay")).not.toBeChecked();
    await act(async () => answer[1]?.());
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(box("DEMO101 · Essay")).not.toBeChecked();
    expect(screen.queryByText("Couldn't save that. Try again.")).toBeNull();
    expect(vi.mocked(api.setDeadlineDone).mock.calls.map(([, done]) => done)).toEqual([
      true,
      false,
    ]);
  });

  it("shows more days with the button, and moves the focus to the list", async () => {
    const api = withDeadlines([due("Soon", 50), due("In two months", 60 * 24)]);
    const { user } = renderRoute(paths.deadlines, { api });
    await screen.findByText("1 open in the next 30 days");
    expect(screen.queryByText("In two months")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Show the next 120 days" }));
    expect(await screen.findByText("2 open in the next 120 days")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Open" })).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Show the next 120 days" })).toBeNull();
  });

  it("says when nothing is due, and where deadlines come from when there are none", async () => {
    const done = withDeadlines([due("Essay", 50, { done: { by: "submitted" } })]);
    const first = renderRoute(paths.deadlines, { api: done });
    expect(await screen.findByText("Nothing due in the next 30 days")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Done (1)" })).toBeInTheDocument();
    first.unmount();

    renderRoute(paths.deadlines, { api: withDeadlines([]) });
    expect(await screen.findByText("No deadlines yet")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open Sources & sync" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Show the next 120 days" })).toBeInTheDocument();
  });

  it("without a source, offers to add one", async () => {
    const api = withDeadlines([]);
    const status = await api.status();
    vi.spyOn(api, "status").mockResolvedValue({ ...status, sources: [] });
    renderRoute(paths.deadlines, { api });
    expect(await screen.findByText("No sources yet")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Show the next 120 days" })).toBeNull();
  });

  it("tries again after an error", async () => {
    const api = withDeadlines([due("Essay", 50)]);
    vi.mocked(api.listDeadlines).mockRejectedValueOnce(new ApiError("internal", "Boom."));
    const { user } = renderRoute(paths.deadlines, { api });
    expect(await screen.findByText("Couldn't load your deadlines")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Essay")).toBeInTheDocument();
  });

  it("says nothing about reminders", async () => {
    renderRoute(paths.deadlines, { api: withDeadlines([due("Essay", 50)]) });
    await open();
    expect(screen.getByRole("main")).not.toHaveTextContent(/remind|notif/i);
  });
});

/** Leader's rule for these lists: they never disagree about what is done. */
describe("one deadline in This Week, on its course's tab and on the Deadlines page", () => {
  const NAME = /Problem Set 2$/;
  const places = {
    "This Week": paths.courses,
    "the course's tab": `${paths.course(DEMO101)}?tab=deadlines`,
    "the Deadlines page": paths.deadlines,
  };

  it.each(Object.entries(places))("ticked in %s, it is done in all three", async (_, path) => {
    const page = renderRoute(path);
    const { user, api } = page;
    const rowBox = await screen.findByRole("checkbox", { name: NAME });
    expect(rowBox).not.toBeChecked();
    await user.click(rowBox);
    await waitFor(() => expect(screen.getByRole("checkbox", { name: NAME })).toBeChecked());

    await visit(page, places["This Week"]);
    await screen.findByRole("region", { name: "This week" });
    await waitFor(() => expect(screen.queryByRole("checkbox", { name: NAME })).toBeNull());

    await visit(page, places["the course's tab"]);
    expect(await screen.findByRole("checkbox", { name: NAME })).toBeChecked();

    await visit(page, places["the Deadlines page"]);
    await unfold(user, "Done (2)");
    expect(screen.getByRole("checkbox", { name: NAME })).toBeChecked();

    // And open again, from there.
    await user.click(screen.getByRole("checkbox", { name: NAME }));
    await waitFor(() => expect(screen.getByRole("checkbox", { name: NAME })).not.toBeChecked());
    await visit(page, places["This Week"]);
    expect(await screen.findByRole("checkbox", { name: NAME })).not.toBeChecked();
    const rows = await api.listDeadlines(DEMO101, 21, 7);
    expect(rows.find((d) => d.title === "Problem Set 2")?.done ?? null).toBeNull();
  });
});

describe("Exams ahead", () => {
  const exam = (more: Partial<ExamAhead>): ExamAhead => ({
    course_id: DEMO101,
    course_code: "DEMO101",
    course_name: "Demo",
    kind: "final_exam",
    starts_on: "2026-12-10",
    ends_on: "2026-12-10",
    days_left: 12,
    state: "upcoming",
    in_doubt: false,
    ...more,
  });

  it("lists each course's exam with the days left, and a way to check doubtful dates", async () => {
    const api = withDeadlines([]);
    vi.mocked(api.examsAhead).mockResolvedValue([
      exam({}),
      exam({ course_id: "b", course_code: "DEMO205", state: "today", days_left: 0 }),
      exam({
        course_id: "folder:x/course/C",
        course_code: null,
        course_name: "Ceramics",
        kind: "exam_period",
        ends_on: "2026-12-20",
        state: "running",
        days_left: 0,
        in_doubt: true,
      }),
    ]);
    renderRoute(paths.deadlines, { api });
    const region = await screen.findByRole("region", { name: "Exams ahead" });
    const rows = within(region).getAllByRole("listitem");
    expect(rows.map((r) => r.textContent)).toEqual([
      "DEMO101Final examThu, Dec 10in 12 days",
      "DEMO205Final examThu, Dec 10today",
      "CeramicsExam periodThu, Dec 10 – Sun, Dec 20Check the datesruns now",
    ]);
    expect(
      within(region).getByRole("link", { name: "Check the dates of Ceramics" }),
    ).toHaveAttribute("href", "/courses/folder%3Ax%2Fcourse%2FC?tab=timeline");
    expect(api.examsAhead).toHaveBeenCalledWith(30);
  });

  it("isn't there without one, and an error leaves the deadlines alone", async () => {
    const none = renderRoute(paths.deadlines, { api: withDeadlines([due("Essay", 50)]) });
    await screen.findByText("Essay");
    expect(screen.queryByRole("region", { name: "Exams ahead" })).toBeNull();
    none.unmount();

    const api = withDeadlines([due("Essay", 50)]);
    vi.mocked(api.examsAhead).mockRejectedValue(new ApiError("internal", "Boom."));
    renderRoute(paths.deadlines, { api });
    expect(await screen.findByText("Couldn't load the exams")).toBeInTheDocument();
    expect(screen.getByText("Essay")).toBeInTheDocument();
  });
});

describe("The calendar file", () => {
  const file = { ics: "", deadlines: 12, exams: 1, plan_tasks: 5, feed_deadlines_left_out: 7 };

  it("says what is in it and what was left out, and saves again with the feed's", async () => {
    const api = withDeadlines([]);
    const save = vi.spyOn(api, "exportCalendarIcs").mockResolvedValueOnce(file);
    const { user } = renderRoute(paths.deadlines, { api });
    await user.click(await screen.findByRole("button", { name: "Save as calendar file…" }));

    expect(
      await screen.findByText("Saved: 12 deadlines, 1 exam, and 5 plan tasks."),
    ).toBeInTheDocument();
    expect(screen.getByText(/^7 deadlines were left out/)).toBeInTheDocument();
    expect(screen.getByText(/doesn't change when your deadlines do/)).toBeInTheDocument();
    expect(save).toHaveBeenLastCalledWith({ locale: "en", include_feed_entries: false });

    save.mockResolvedValueOnce({ ...file, deadlines: 19, feed_deadlines_left_out: 0 });
    await user.click(screen.getByRole("button", { name: "Save with them…" }));
    expect(await screen.findByText(/^Saved: 19 deadlines/)).toBeInTheDocument();
    expect(save).toHaveBeenLastCalledWith({ locale: "en", include_feed_entries: true });
    expect(screen.queryByText(/left out/)).toBeNull();
  });

  it("says nothing after a cancel, and tries again after an error", async () => {
    const api = withDeadlines([]);
    const save = vi.spyOn(api, "exportCalendarIcs").mockResolvedValueOnce(null);
    const { user } = renderRoute(paths.deadlines, { api });
    await user.click(await screen.findByRole("button", { name: "Save as calendar file…" }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(screen.queryByText(/^Saved/)).toBeNull();

    save.mockRejectedValueOnce(new ApiError("internal", "No space left."));
    await user.click(await screen.findByRole("button", { name: "Save as calendar file…" }));
    expect(await screen.findByText("Couldn't save the calendar file")).toBeInTheDocument();
    const nothing = { ...file, deadlines: 0, exams: 0, plan_tasks: 0, feed_deadlines_left_out: 0 };
    save.mockResolvedValueOnce(nothing);
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Saved, but the file is empty.")).toBeInTheDocument();
  });
});
