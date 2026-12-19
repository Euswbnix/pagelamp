import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { type MaterialSharing, materialSharing } from "@/api/ai";
import { createMockApi, type MockScenario } from "@/api/mock";
import { paths } from "@/lib/routes";
import { renderRoute } from "@/test/render";

// Question (b) before an explanation by a cloud model (D37): asked by whichever button would start
// it, with the materials that run would send, and nothing is started by the answer.
const COURSE = "canvas:canvas.demo.test/course/205"; // "proposals": week 4 has one material
const DEMO101 = "folder:demo-courses/course/DEMO101"; // "ai-key": week 4 has a graded-looking one
const EXPLAIN = "Explain week 4";
const INCLUDE = "Not graded work? Include it and write again";
const TITLE = { level: 3, name: "Explain a week" } as const;
const NOT_WITH_CLOUD = "PageLamp doesn't read this course's materials with a cloud model";
const FAILED = "The explanation couldn't be written.";

type Api = ReturnType<typeof createMockApi>;

beforeEach(() => {
  toast.dismiss();
});

const mock = (scenario: MockScenario = "proposals", syncStepMs = 0) =>
  createMockApi({ latencyMs: 0, syncStepMs, scenario });

const answerOf = async (api: Api, id: string): Promise<MaterialSharing | undefined> => {
  const found = (await api.listCourses()).find((c) => c.course.id === id);
  return found && materialSharing(found.course);
};

/** What sends or saves something of a course. */
const watch = (api: Api) => ({
  explain: vi.spyOn(api, "explainWeek"),
  answer: vi.spyOn(api, "setCourseMaterialSharing"),
});

function open(api: Api, course = COURSE) {
  const { user } = renderRoute(`${paths.course(course)}?tab=explain`, { api });
  const ask = async (name: string | RegExp = EXPLAIN) => {
    await user.click(
      await waitFor(() => {
        const button = screen.getByRole("button", { name });
        expect(button).toHaveAttribute("aria-haspopup", "dialog");
        return button;
      }),
    );
    return screen.findByRole("dialog", { name: /'s materials be shared with an AI service\?$/ });
  };
  return { user, ask };
}

/** The question's list: what that run would send, by title. */
async function listed(sheet: HTMLElement) {
  const list = await within(sheet).findByRole("list", {
    name: "Materials whose text would be sent",
  });
  return within(list)
    .getAllByRole("listitem")
    .map((row) => row.querySelector("p")?.textContent);
}

/** Week 4 of DEMO101 explained once while it was allowed; then the answer is taken back. */
async function explainedBefore(stale = false) {
  const api = mock("ai-key");
  await api.setCourseMaterialSharing(DEMO101, "allowed");
  await api.explainWeek(DEMO101, 4, "e0", {}, () => {});
  await api.setCourseMaterialSharing(DEMO101, "unanswered");
  if (stale) {
    const saved = api.savedExplanations;
    vi.spyOn(api, "savedExplanations").mockImplementation(async (...args) =>
      (await saved(...args)).map((e) => ({ ...e, stale: true })),
    );
  }
  return api;
}

describe("the sharing question before an explanation", () => {
  it.each([null, "not_sure"] as const)(
    "is asked instead of a button that can't be pressed (%s)",
    async (answer) => {
      const api = mock();
      if (answer) await api.setCourseMaterialSharing(COURSE, answer);
      const calls = watch(api);
      const { ask } = open(api);
      const sheet = await ask();
      expect(sheet).toHaveAccessibleDescription(
        /^PageLamp sends the text of the materials below to OpenAI \(model: .+\) only if you say yes here and then start it yourself\.$/,
      );
      expect(await listed(sheet)).toEqual(["Week 4 notes"]);
      expect(
        within(sheet).getByText("Materials that look like graded work stay out."),
      ).toBeInTheDocument();
      expect(within(sheet).getByRole("button", { name: "Yes, it's allowed" })).not.toHaveFocus();
      expect(calls.answer).not.toHaveBeenCalled();
      expect(calls.explain).not.toHaveBeenCalled();
    },
  );

  it("saves yes for this course, and leaves the start to the student", async () => {
    const api = mock();
    const calls = watch(api);
    const { user, ask } = open(api);
    const sheet = await ask();
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.answer.mock.calls).toEqual([[COURSE, "allowed"]]);
    expect(
      await screen.findByText(
        "Answer saved. PageLamp sends none of the materials' text until you start it.",
      ),
    ).toBeInTheDocument();
    const start = await waitFor(() => {
      const button = screen.getByRole("button", { name: EXPLAIN });
      expect(button).toHaveAttribute("data-generate");
      expect(button).not.toHaveAttribute("aria-disabled");
      return button;
    });
    // Not on the button that sends: the same key would press it.
    await waitFor(() => expect(screen.getByRole("heading", TITLE)).toHaveFocus());
    expect(calls.explain).not.toHaveBeenCalled();

    await user.click(start);
    expect(await screen.findByText("The explanation is ready.")).toBeInTheDocument();
    expect(calls.explain).toHaveBeenCalledTimes(1);
  });

  it("saves not sure, sends nothing, and stays to be answered", async () => {
    const api = mock();
    const calls = watch(api);
    const { user, ask } = open(api);
    const sheet = await ask();
    await user.click(within(sheet).getByRole("button", { name: "Not sure" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await answerOf(api, COURSE)).toBe("not_sure");
    const tab = screen.getByRole("tabpanel", { name: "Explain" });
    expect(
      await within(tab).findByText(
        /^You answered “Not sure”, so PageLamp sends none of the text of this course's materials/,
      ),
    ).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: EXPLAIN })).toHaveFocus());
    await ask();
    expect(calls.explain).not.toHaveBeenCalled();
  });

  it("saves no, and says what still works", async () => {
    const api = mock();
    const calls = watch(api);
    const { user, ask } = open(api);
    const sheet = await ask();
    await user.click(within(sheet).getByRole("button", { name: "No, it's not allowed" }));
    const notice = await screen.findByRole("region", { name: NOT_WITH_CLOUD });
    expect(await answerOf(api, COURSE)).toBe("not_allowed");
    expect(
      within(notice)
        .getAllByRole("listitem")
        .map((li) => li.textContent),
    ).toEqual([
      expect.stringMatching(/^let a model on this computer explain the week/),
      // Plans and notes do send something: not "nothing".
      expect.stringMatching(/^have a study plan or a weekly note written: they send .+ titles/),
    ]);
    expect(
      within(notice).getByRole("link", { name: /choose one in Settings → AI models/ }),
    ).toHaveAttribute("href", "/settings");
    expect(screen.queryByRole("button", { name: EXPLAIN })).toBeNull();
    await waitFor(() => expect(screen.getByRole("heading", TITLE)).toHaveFocus());
    expect(calls.explain).not.toHaveBeenCalled();
  });

  it("is asked by Include for what Include would send", async () => {
    const api = await explainedBefore();
    const calls = watch(api);
    const { user, ask } = open(api, DEMO101);
    const before = await listed(await ask());
    expect(before).not.toContain("Assignment 4 — Survey Simulation");
    await user.keyboard("{Escape}");
    const sheet = await ask(INCLUDE);
    expect(await listed(sheet)).toContain("Assignment 4 — Survey Simulation");
    expect(
      within(sheet).getByText("This includes the ones you said aren't graded work."),
    ).toBeInTheDocument();
    // What PageLamp does with it is still said with the button that asks.
    await user.keyboard("{Escape}");
    const include = screen.getByRole("button", { name: INCLUDE });
    await waitFor(() => expect(include).toHaveFocus());
    expect(include).toHaveAccessibleDescription(/it doesn't answer assignments/);
    expect(calls.explain).not.toHaveBeenCalled();
  });

  it("is asked by Write again, which starts nothing by the answer", async () => {
    const api = await explainedBefore(true);
    const calls = watch(api);
    const { user, ask } = open(api, DEMO101);
    const again = await screen.findByRole("button", { name: "Write again" });
    expect(again).toHaveAttribute("data-variant", "outline");
    const sheet = await ask("Write again");
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const start = await waitFor(() => {
      const button = screen.getByRole("button", { name: "Write again" });
      expect(button).toHaveAttribute("data-generate");
      expect(button).not.toHaveAttribute("aria-disabled");
      return button;
    });
    expect(start).not.toHaveFocus();
    expect(calls.explain).not.toHaveBeenCalled();
    await user.click(start);
    await waitFor(() => expect(calls.explain).toHaveBeenCalledTimes(1));
  });

  it("isn't asked for a model on this computer, whatever the answer", async () => {
    const api = mock("ai-local");
    for (const answer of ["unanswered", "not_sure", "not_allowed"] as const) {
      await api.setCourseMaterialSharing(DEMO101, answer);
      const calls = watch(api);
      const { user, unmount } = renderRoute(`${paths.course(DEMO101)}?tab=explain`, { api });
      const start = await screen.findByRole("button", { name: EXPLAIN });
      await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
      expect(start).toHaveAttribute("data-generate");
      await user.click(start);
      expect(await screen.findByText("The explanation is ready.")).toBeInTheDocument();
      expect(calls.explain).toHaveBeenCalled();
      unmount();
    }
  });
});

describe("an answer that changes around a run", () => {
  it("asks when the answer was changed elsewhere, and the refusal goes once it is given", async () => {
    const api = mock();
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const { user, ask } = open(api);
    const start = await screen.findByRole("button", { name: EXPLAIN });
    await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
    // The page still has "allowed"; the store doesn't.
    await api.setCourseMaterialSharing(COURSE, "not_sure");
    await user.click(start);
    const alert = await screen.findByText(FAILED);
    expect(alert.closest('[role="alert"]')).toHaveFocus();
    const sheet = await ask();
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await waitFor(() => expect(screen.queryByText(FAILED)).toBeNull());
  });

  it("no longer says that sharing isn't allowed once the student has said it is", async () => {
    const api = mock();
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const { user } = open(api);
    const start = await screen.findByRole("button", { name: EXPLAIN });
    await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
    // The page still has "allowed"; the store doesn't.
    await api.setCourseMaterialSharing(COURSE, "not_allowed");
    await user.click(start);
    const failed = await screen.findByText(FAILED);
    expect(failed.closest('[role="alert"]')).toHaveTextContent(
      /You said this course's materials may not be shared with AI services/,
    );
    // No button asks any more: the answer is changed where it is kept.
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    await user.click(await screen.findByRole("radio", { name: /^Yes, it's allowed/ }));
    await waitFor(async () => expect(await answerOf(api, COURSE)).toBe("allowed"), {
      timeout: 3_000,
    });
    await user.click(screen.getByRole("tab", { name: "Explain" }));
    expect(await screen.findByRole("button", { name: EXPLAIN })).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText(FAILED)).toBeNull());
  });

  it("doesn't stop a run the stored answer let start, when this page has an older one", async () => {
    const api = mock("proposals", 30);
    await api.setCourseMaterialSharing(COURSE, "allowed");
    const overview = api.courseOverview;
    vi.spyOn(api, "courseOverview").mockImplementation(async (id) => {
      const shown = await overview(id);
      return { ...shown, course: { ...shown.course, material_sharing: "not_sure" } };
    });
    const cancel = vi.spyOn(api, "cancelGeneration");
    const { user } = open(api);
    const start = await screen.findByRole("button", { name: EXPLAIN });
    await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
    await user.click(start);
    expect(await screen.findByText("The explanation is ready.")).toBeInTheDocument();
    expect(cancel).not.toHaveBeenCalled();
  });

  it.each(["Not sure", "No, it's not allowed"])(
    "stops a cloud run and says so on the policy tab (%s)",
    async (answer) => {
      // Slow enough to outlast the answer's save (it waits 600 ms for a change of mind).
      const api = mock("proposals", 1500);
      await api.setCourseMaterialSharing(COURSE, "allowed");
      const calls = watch(api);
      const cancel = vi.spyOn(api, "cancelGeneration");
      const { user } = open(api);
      const start = await screen.findByRole("button", { name: EXPLAIN });
      await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
      await user.click(start);
      await screen.findByText(/^Writing with /, undefined, { timeout: 5000 });
      await user.click(screen.getByRole("tab", { name: "AI policy" }));
      expect(
        await screen.findByText(
          "A cloud model is reading this course's materials for PageLamp now. Any other answer stops it.",
        ),
      ).toBeInTheDocument();
      await user.click(await screen.findByRole("radio", { name: answer }));
      await waitFor(() => expect(cancel).toHaveBeenCalledWith(calls.explain.mock.calls[0]?.[2]), {
        timeout: 5000,
      });
      expect(
        await screen.findByText(
          /^The cloud model was stopped, and nothing from that run was kept\./,
          undefined,
          { timeout: 5000 },
        ),
      ).toBeInTheDocument();
      expect(await api.savedExplanations(COURSE, 4)).toEqual([]);
    },
    15_000,
  );

  it("says nothing of it on the policy tab for a model on this computer", async () => {
    const api = mock("ai-local", 1500);
    const { user } = open(api, DEMO101);
    const start = await screen.findByRole("button", { name: EXPLAIN });
    await waitFor(() => expect(start).not.toHaveAttribute("aria-disabled"));
    await user.click(start);
    await screen.findByText(/^Writing with /, undefined, { timeout: 5000 });
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    const group = await screen.findByRole("radiogroup", { name: /be shared with an AI service/ });
    expect(screen.queryByText(/^A cloud model is reading/)).toBeNull();
    const cancel = vi.spyOn(api, "cancelGeneration");
    await user.click(within(group).getByRole("radio", { name: "Not sure" }));
    await waitFor(async () => expect(await answerOf(api, DEMO101)).toBe("not_sure"));
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(cancel).not.toHaveBeenCalled();
    expect(screen.queryByText(/^The cloud model was stopped/)).toBeNull();
  }, 15_000);
});
