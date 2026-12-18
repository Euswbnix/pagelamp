import { act, screen, waitFor, within } from "@testing-library/react";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { GenEvent, MaterialSharing } from "@/api/ai";
import { materialSharing } from "@/api/ai";
import { ApiError } from "@/api/errors";
import { createMockApi, type MockScenario } from "@/api/mock";
import { renderRoute } from "@/test/render";
import { openCourse } from "../testing";

// Question (b) before a cloud reading (D37): asked where the reading is started, about one course,
// and nothing is sent on the answer alone. The "sharing-*" mock scenarios have a cloud model
// (OpenAI, gpt-6-luna) and outlines to read.
const COURSE = "canvas:canvas.demo.test/course/240"; // DEM240
const OTHER = "canvas:canvas.demo.test/course/332"; // DEM332
const READ = "Read the syllabus with AI";
const NOT_WITH_CLOUD = "PageLamp doesn't read this course's materials with a cloud model";

type Api = ReturnType<typeof createMockApi>;

beforeEach(() => {
  toast.dismiss();
});

const mock = (scenario: MockScenario) => createMockApi({ latencyMs: 0, syncStepMs: 0, scenario });

const answerOf = async (api: Api, id: string): Promise<MaterialSharing | undefined> => {
  const found = (await api.listCourses()).find((c) => c.course.id === id);
  return found && materialSharing(found.course);
};

/** What sends or saves something of a course. */
function watch(api: Api) {
  return {
    read: vi.spyOn(api, "readCourseCalendar"),
    readAll: vi.spyOn(api, "readCourseCalendars"),
    answer: vi.spyOn(api, "setCourseMaterialSharing"),
    sources: vi.spyOn(api, "setCalendarSources"),
  };
}

async function openReading(api: Api) {
  const result = await openCourse(COURSE, { query: "tab=timeline", api });
  const section = await screen.findByRole("region", { name: "Read with AI" });
  return { ...result, section };
}

async function openQuestion(api: Api) {
  const result = await openReading(api);
  await result.user.click(await within(result.section).findByRole("button", { name: READ }));
  const sheet = await screen.findByRole("dialog", { name: /^Can DEM240.*'s materials be shared/ });
  return { ...result, sheet };
}

describe("the sharing question where one syllabus is read", () => {
  it.each(["sharing-unanswered", "sharing-not-sure"] as const)(
    "is asked instead of a button that can't be pressed (%s)",
    async (scenario) => {
      const api = mock(scenario);
      const calls = watch(api);
      const { sheet, section } = await openQuestion(api);
      // Which course, who would get it, and what.
      expect(sheet).toHaveAccessibleDescription(
        "PageLamp sends the text of the materials below to OpenAI (model: gpt-6-luna) only if you say yes here and then start it yourself.",
      );
      const list = within(sheet).getByRole("list", { name: "Materials whose text would be sent" });
      expect(within(list).getAllByRole("checkbox", { checked: true })).toHaveLength(2);
      expect(within(list).getByRole("checkbox", { name: "Course outline" })).toBeChecked();
      // Neutral: who decides, and no advice.
      expect(
        within(sheet).getByText(/depends on your instructor and your university/),
      ).toHaveTextContent(/can't give legal advice/);
      // The three answers, alike, none chosen.
      const answers = within(
        within(sheet).getByRole("group", { name: /^Your answer/ }),
      ).getAllByRole("button");
      expect(answers.map((b) => b.getAttribute("aria-labelledby") !== null)).toEqual([
        true,
        true,
        true,
      ]);
      expect(answers[0]).toHaveAccessibleName("Yes, it's allowed");
      expect(answers[1]).toHaveAccessibleName("Not sure");
      expect(answers[2]).toHaveAccessibleName("No, it's not allowed");
      expect(new Set(answers.map((b) => b.className)).size).toBe(1);
      for (const b of answers) {
        expect(b).not.toHaveFocus();
        expect(b).not.toHaveAttribute("aria-pressed");
      }
      expect(within(sheet).queryByRole("heading", { name: /so far: Not sure/ }) !== null).toBe(
        scenario === "sharing-not-sure",
      );
      // Showing it does nothing.
      for (const call of Object.values(calls)) expect(call).not.toHaveBeenCalled();
      expect(within(section).queryByText(/tokens in/)).toBeNull();
    },
  );

  it.each([
    ["Escape", (user: { keyboard: (k: string) => Promise<void> }) => user.keyboard("{Escape}")],
    ["Close without answering", null],
    ["Close", null],
  ] as const)("saves nothing and sends nothing when it is closed (%s)", async (name, press) => {
    const api = mock("sharing-unanswered");
    const calls = watch(api);
    const { user, sheet, section } = await openQuestion(api);
    if (press) await press(user);
    else await user.click(within(sheet).getByRole("button", { name }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // Longer than an answer on the policy tab waits to be saved.
    await act(() => new Promise((resolve) => setTimeout(resolve, 700)));
    for (const call of Object.values(calls)) expect(call).not.toHaveBeenCalled();
    expect(await answerOf(api, COURSE)).toBe("unanswered");
    expect(screen.queryByText(/Answer saved/)).toBeNull();
    // Still there to ask, and focus is back on it.
    const button = within(section).getByRole("button", { name: READ });
    expect(button).toHaveAttribute("aria-haspopup", "dialog");
    await waitFor(() => expect(button).toHaveFocus());
  });

  it("saves yes for this course, and leaves the start to the student", async () => {
    const api = mock("sharing-unanswered");
    const calls = watch(api);
    const { user, sheet, section } = await openQuestion(api);
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.answer.mock.calls).toEqual([[COURSE, "allowed"]]);
    expect(await answerOf(api, OTHER)).toBe("unanswered");
    expect(
      await screen.findByText("Answer saved. PageLamp sends nothing until you start it."),
    ).toBeInTheDocument();

    // The button now starts it, with its cost; nothing has been read yet.
    const read = await within(section).findByRole("button", { name: READ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    expect(read).not.toHaveAttribute("aria-haspopup");
    expect(within(section).getByText(/tokens in/)).toBeInTheDocument();
    await waitFor(() => expect(read).toHaveFocus());
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(calls.read).not.toHaveBeenCalled();

    await user.click(read);
    expect(await within(section).findByText(/^Dates read\./)).toBeInTheDocument();
    expect(calls.read).toHaveBeenCalledTimes(1);
  });

  it("saves not sure, sends nothing, and stays to be answered", async () => {
    const api = mock("sharing-unanswered");
    const calls = watch(api);
    const { user, sheet, section } = await openQuestion(api);
    await user.click(within(sheet).getByRole("button", { name: "Not sure" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await answerOf(api, COURSE)).toBe("not_sure");
    expect(
      await within(section).findByText(/^You answered “Not sure”, so PageLamp sends nothing\./),
    ).toBeInTheDocument();
    const button = within(section).getByRole("button", { name: READ });
    await waitFor(() => expect(button).toHaveFocus());
    await user.keyboard("{Enter}");
    const again = await screen.findByRole("dialog");
    expect(
      within(again).getByRole("heading", { name: "Your answer (so far: Not sure)" }),
    ).toBeInTheDocument();
    expect(calls.read).not.toHaveBeenCalled();
  });

  it("saves no, and says what still finds the dates", async () => {
    const api = mock("sharing-unanswered");
    const calls = watch(api);
    const { user, sheet, section } = await openQuestion(api);
    await user.click(within(sheet).getByRole("button", { name: "No, it's not allowed" }));
    const notice = await within(section).findByRole("region", { name: NOT_WITH_CLOUD });
    expect(await answerOf(api, COURSE)).toBe("not_allowed");
    const ways = within(notice).getAllByRole("listitem");
    expect(ways.map((li) => li.textContent)).toEqual([
      expect.stringMatching(/^find dates without AI/),
      expect.stringMatching(/^let a model on this computer read them/),
      expect.stringMatching(/^enter the dates yourself, under “Course dates”/),
    ]);
    expect(
      within(notice).getByRole("link", { name: /choose one in Settings → AI models/ }),
    ).toHaveAttribute("href", "/settings");
    expect(screen.getByRole("heading", { name: "Course dates" })).toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: READ })).toBeNull();
    // The scan still reads them.
    expect(screen.getByRole("button", { name: "Find dates without AI" })).not.toHaveAttribute(
      "aria-disabled",
    );
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 3, name: "Read with AI" })).toHaveFocus(),
    );
    expect(calls.read).not.toHaveBeenCalled();
  });

  it("leaves a material out at once, here and on the tab, and says when none is left", async () => {
    const api = mock("sharing-unanswered");
    const { user, sheet } = await openQuestion(api);
    const { candidates } = await api.courseCalendar(COURSE);
    const id = (title: string) => candidates.find((c) => c.title === title)?.material_id;
    const tick = (title: string) => within(sheet).getByRole("checkbox", { name: title });

    const calls = watch(api);
    await user.click(tick("Lecture schedule"));
    expect(calls.sources.mock.calls).toEqual([[COURSE, [], [id("Lecture schedule")]]]);
    await waitFor(() => expect(tick("Lecture schedule")).not.toBeChecked());
    expect(tick("Course outline")).toBeChecked();
    // The same choice as on the tab behind it.
    const tab = screen.getByRole("list", { name: "Candidate materials", hidden: true });
    expect(
      within(tab).getByRole("checkbox", { name: "Lecture schedule", hidden: true }),
    ).not.toBeChecked();

    expect(within(sheet).queryByText(/^Nothing is ticked/)).toBeNull();
    await user.click(tick("Course outline"));
    expect(await within(sheet).findByText(/^Nothing is ticked/)).toBeInTheDocument();
    // The sheet stays, whatever the page behind it says now.
    await user.click(tick("Lecture schedule"));
    await waitFor(() => expect(tick("Lecture schedule")).toBeChecked());
    expect(calls.answer).not.toHaveBeenCalled();
    expect(calls.read).not.toHaveBeenCalled();
  });

  it("opens each material: one online in the browser, a file here by the shell", async () => {
    const api = mock("sharing-unanswered");
    const real = api.courseCalendar;
    vi.spyOn(api, "courseCalendar").mockImplementation(async (course) => {
      const view = await real(course);
      const [first, second, ...rest] = view.candidates;
      if (!first || !second) throw new Error("two candidates expected");
      return {
        ...view,
        candidates: [
          { ...first, title: "Outline $t(common:errors.internal) <b>x</b>" },
          { ...second, url: null, reason: "dated_parts" },
          ...rest,
          // Nothing of it would be sent.
          { ...second, material_id: "scan", title: "A scan", has_text: false, included: false },
        ],
      };
    });
    const external = vi.spyOn(api, "openExternal");
    const open = vi.spyOn(api, "openMaterial");
    const { user, sheet } = await openQuestion(api);
    const rows = within(
      within(sheet).getByRole("list", { name: "Materials whose text would be sent" }),
    ).getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    expect(within(sheet).queryByText("A scan")).toBeNull();
    // Only passages of this one go.
    expect(
      within(rows[1] as HTMLElement).getByRole("checkbox", { name: "Lecture schedule" }),
    ).toHaveAccessibleDescription("AI gets only its passages with dates");

    await user.click(
      within(sheet).getByRole("button", {
        name: "Open Outline $t(common:errors.internal) <b>x</b>",
      }),
    );
    expect(external).toHaveBeenCalledTimes(1);
    expect(open).not.toHaveBeenCalled();
    await user.click(within(sheet).getByRole("button", { name: "Open Lecture schedule" }));
    expect(open).toHaveBeenCalledTimes(1);
    expect(external).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("dialog")).toBe(sheet);
  });

  it("keeps the sheet open and says so when the answer couldn't be saved", async () => {
    const api = mock("sharing-unanswered");
    const { user, sheet, section } = await openQuestion(api);
    vi.spyOn(api, "setCourseMaterialSharing").mockRejectedValue(new ApiError("busy", "busy"));
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    expect(await within(sheet).findByRole("alert")).toBeInTheDocument();
    expect(await answerOf(api, COURSE)).toBe("unanswered");
    expect(screen.queryByText(/Answer saved/)).toBeNull();
    expect(within(section).getByRole("button", { name: READ, hidden: true })).toHaveAttribute(
      "aria-haspopup",
      "dialog",
    );
  });

  it("isn't asked for a model on this computer, whatever the answer", async () => {
    const api = mock("sharing-unanswered");
    await api.addModelProvider("ollama", "http://127.0.0.1:11434", null);
    const ollama = { kind: "provider", provider_id: "ollama" } as const;
    const own = (await api.aiStatus()).backends.find((b) => b.label === "Ollama");
    if (!own) throw new Error("no Ollama");
    await api.acknowledgeAiDisclosure(ollama, own.disclosure.version);
    await api.setFeatureModel("course_calendar", {
      backend: ollama,
      model: "qwen3.5:9b",
      effort: "lowest",
    });
    for (const answer of ["unanswered", "not_sure", "not_allowed"] as const) {
      await api.setCourseMaterialSharing(COURSE, answer);
      const { section, unmount } = await openReading(api);
      const read = await within(section).findByRole("button", { name: READ });
      await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
      expect(read).not.toHaveAttribute("aria-haspopup");
      unmount();
    }
  });

  it("says a model that Ollama runs in the cloud counts as a cloud service", async () => {
    const api = mock("sharing-unanswered");
    await api.addModelProvider("ollama", "http://127.0.0.1:11434", null);
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "ollama" },
      model: "gpt-oss:120b-cloud",
      effort: "lowest",
    });
    const { sheet } = await openQuestion(api);
    expect(sheet).toHaveAccessibleDescription(
      /to Ollama \(model: gpt-oss:120b-cloud\) .* can't confirm that this model does too, so it counts as a cloud service\.$/,
    );
  });

  it("names who gets it through the ChatGPT plan", async () => {
    const api = mock("codex-plus");
    const [course] = (await api.syllabusReadingOffers()).map((o) => o.course_id);
    if (!course) throw new Error("no course to read");
    await api.setCourseMaterialSharing(course, "unanswered");
    const { user } = await openCourse(course, { query: "tab=timeline", api });
    const section = await screen.findByRole("region", { name: "Read with AI" });
    await user.click(await within(section).findByRole("button", { name: READ }));
    expect(await screen.findByRole("dialog")).toHaveAccessibleDescription(
      /to OpenAI, through your ChatGPT plan \(model: gpt-6-luna\), only if/,
    );
  });

  it("doesn't offer the start before yes is stored, nor while another answer is", async () => {
    const api = mock("sharing-unanswered");
    const store = api.setCourseMaterialSharing;
    const finish: (() => void)[] = [];
    vi.spyOn(api, "setCourseMaterialSharing").mockImplementation(async (...args) => {
      await new Promise<void>((resolve) => finish.push(resolve));
      return store(...args);
    });
    const read = vi.spyOn(api, "readCourseCalendar");
    const { user, sheet, section } = await openQuestion(api);
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    // Closed before it is stored: still a question, not a start.
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(within(section).getByRole("button", { name: READ })).toHaveAttribute("aria-haspopup");
    await act(async () => finish[0]?.());
    const start = await waitFor(() => {
      // Another button than the one that asked.
      const button = within(section).getByRole("button", { name: READ });
      expect(button).toHaveAttribute("data-generate");
      expect(button).not.toHaveAttribute("aria-disabled");
      return button;
    });
    // The question went after its sheet did: focus isn't lost with it.
    await waitFor(() => expect(start).toHaveFocus());

    // Another answer on its way from the policy tab: no start until it is stored.
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    await user.click(await screen.findByRole("radio", { name: "No, it's not allowed" }));
    await waitFor(() => expect(finish).toHaveLength(2));
    await user.click(screen.getByRole("tab", { name: "Timeline" }));
    expect(start).toHaveAttribute("aria-disabled", "true");
    await user.click(start);
    expect(read).not.toHaveBeenCalled();
    await act(async () => finish[1]?.());
    expect(
      await within(section).findByRole("region", { name: NOT_WITH_CLOUD }),
    ).toBeInTheDocument();
    expect(read).not.toHaveBeenCalled();
  });

  it("isn't closed by the late save of the one before it", async () => {
    const api = mock("sharing-unanswered");
    const store = api.setCourseMaterialSharing;
    let finish = () => {};
    vi.spyOn(api, "setCourseMaterialSharing").mockImplementationOnce(async (...args) => {
      await new Promise<void>((resolve) => {
        finish = resolve;
      });
      return store(...args);
    });
    const { user, sheet, section } = await openQuestion(api);
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await user.keyboard("{Escape}");
    await user.click(await within(section).findByRole("button", { name: READ }));
    const again = await screen.findByRole("dialog");
    await act(async () => finish());
    expect(await screen.findByText(/^Answer saved\. PageLamp sends nothing/)).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBe(again);
    // The last answer given is the one that stays.
    await user.click(within(again).getByRole("button", { name: "No, it's not allowed" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await answerOf(api, COURSE)).toBe("not_allowed");
  });
});

describe("leaving yes while a reading runs", () => {
  const STOPPED = /^The AI reading was stopped, and nothing was changed\./;
  const RUNNING = /^A cloud model is reading this course's materials for PageLamp now\./;

  /** Started on the Timeline tab, then over to the question on the AI policy tab. */
  async function readThenPolicy(api: Api) {
    const { user, section } = await openReading(api);
    const read = await within(section).findByRole("button", { name: READ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    await within(section).findByText(/^Reading with OpenAI/);
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    const group = await screen.findByRole("radiogroup", { name: /be shared with an AI service/ });
    return { user, section, group };
  }

  it.each(["Not sure", "No, it's not allowed"])(
    "stops it and says so (%s)",
    async (answer) => {
      // Steps long enough for the answer to land while it reads.
      const api = createMockApi({ latencyMs: 0, syncStepMs: 1500, scenario: "sharing-allowed" });
      const { user, section, group } = await readThenPolicy(api);
      expect(screen.getByText(RUNNING)).toHaveAttribute("role", "status");
      await user.click(within(group).getByRole("radio", { name: answer }));
      expect(await screen.findByText(STOPPED, {}, { timeout: 4000 })).toHaveAttribute(
        "role",
        "status",
      );
      expect(screen.queryByText(RUNNING)).toBeNull();
      const { proposals } = await api.courseCalendar(COURSE);
      expect(proposals.filter((p) => p.origin === "ai")).toEqual([]);
      expect(within(section).getByText("Stopped. Nothing was changed.")).toBeInTheDocument();

      // Back to yes: nothing is said about a reading that isn't there.
      await user.click(within(group).getByRole("radio", { name: "Yes, it's allowed" }));
      expect(screen.queryByText(STOPPED)).toBeNull();
    },
    15_000,
  );

  it("doesn't say it of a reading that was over by then", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 100, scenario: "sharing-allowed" });
    const { user, section, group } = await readThenPolicy(api);
    await within(section).findByText(/^Dates read\./);
    expect(screen.queryByText(RUNNING)).toBeNull();
    await user.click(within(group).getByRole("radio", { name: "Not sure" }));
    expect(await screen.findByText("Answer saved")).toBeInTheDocument();
    expect(screen.queryByText(STOPPED)).toBeNull();
  });

  it("doesn't say it of a reading the student stopped", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 300, scenario: "sharing-allowed" });
    const { user, section, group } = await readThenPolicy(api);
    await user.click(within(section).getByRole("button", { name: "Stop", hidden: true }));
    expect(await within(section).findByText("Stopped. Nothing was changed.")).toBeInTheDocument();
    expect(screen.queryByText(RUNNING)).toBeNull();
    await user.click(within(group).getByRole("radio", { name: "Not sure" }));
    expect(await screen.findByText("Answer saved")).toBeInTheDocument();
    expect(screen.queryByText(STOPPED)).toBeNull();
  });

  it("stops the course's turn in a batch too, and the batch goes on", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 1500, scenario: "sharing-allowed" });
    const { user } = renderRoute("/courses", { api });
    const region = await screen.findByRole("region", { name: "Read syllabi with AI" });
    const read = await within(region).findByRole("button", { name: /^Read syllabi for 2/ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    const all = vi.spyOn(api, "readCourseCalendars");
    await user.click(read);
    await within(region).findByText(/^Reading 1 of 2 · DEM332/);
    await user.click(screen.getAllByRole("link", { name: /^DEM332/ }).at(-1) as HTMLElement);
    await user.click(await screen.findByRole("tab", { name: "AI policy" }));
    expect(await screen.findByText(RUNNING, {}, { timeout: 4000 })).toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: "No, it's not allowed" }));
    expect(await screen.findByText(STOPPED, {}, { timeout: 4000 })).toBeInTheDocument();
    const outcomes = await all.mock.results[0]?.value;
    expect(outcomes).toMatchObject([
      { course_id: OTHER, error: "cancelled" },
      { course_id: COURSE, proposal_id: expect.any(Number) },
    ]);
  }, 20_000);

  it("says nothing of a model on this computer, which goes on", async () => {
    const api = mock("sharing-allowed");
    let finish = () => {};
    api.readCourseCalendar = vi.fn(async (_c, id, _o, onEvent: (e: GenEvent) => void) => {
      onEvent({
        type: "started",
        generation_id: id,
        backend_label: "OpenAI",
        model: "qwen3.5:9b",
        on_device: true,
      });
      await new Promise<void>((resolve) => {
        finish = resolve;
      });
      throw new ApiError("cancelled", "Stopped");
    });
    const { user, section } = await openReading(api);
    const read = await within(section).findByRole("button", { name: READ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    await within(section).findByText(/^Reading on this computer/);
    expect(screen.queryByText(RUNNING)).toBeNull();
    await act(async () => finish());
    expect(screen.queryByText(STOPPED)).toBeNull();
  });
});

describe("the sharing question in Read syllabi for N courses", () => {
  const card = () => screen.findByRole("region", { name: "Read syllabi with AI" });
  const list = (region: HTMLElement, name: string) =>
    within(region)
      .queryAllByRole("list", { name })
      .flatMap((ul) =>
        within(ul)
          .getAllByRole("link")
          .map((a) => a.textContent?.slice(0, 6)),
      );

  it("counts the courses it reads, and lists each that waits or stays out", async () => {
    const api = mock("sharing-batch");
    const calls = watch(api);
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    expect(
      await within(region).findByRole("button", { name: "Read syllabi for 2 courses" }),
    ).toBeInTheDocument();
    expect(list(region, "2 courses wait for your answer")).toEqual(["DEM240", "PHS110"]);
    expect(list(region, "1 course isn't read")).toEqual(["PHS160"]);
    const ask = within(region).getAllByRole("button", { name: /^Answer…/ });
    expect(ask).toHaveLength(2);
    expect(ask[0]).toHaveAccessibleName(/DEM240/);
    expect(ask[0]).toHaveAccessibleDescription("Not answered yet");
    expect(ask[1]).toHaveAccessibleName(/PHS110/);
    expect(ask[1]).toHaveAccessibleDescription("You answered “Not sure”");
    expect(within(region).getByRole("link", { name: /^DEM240/ })).toHaveAttribute(
      "href",
      `/courses/${encodeURIComponent(COURSE)}?tab=timeline`,
    );

    // One question, about one course.
    await user.click(ask[0] as HTMLElement);
    const sheet = await screen.findByRole("dialog", { name: /^Can DEM240/ });
    expect(await within(sheet).findByRole("checkbox", { name: "Course outline" })).toBeChecked();
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    expect(
      await within(region).findByRole("button", { name: "Read syllabi for 3 courses" }),
    ).toBeInTheDocument();
    expect(calls.answer.mock.calls).toEqual([[COURSE, "allowed"]]);
    expect(list(region, "1 course waits for your answer")).toEqual(["PHS110"]);
    expect(calls.readAll).not.toHaveBeenCalled();
    // On to the next course that waits.
    await waitFor(() =>
      expect(within(region).getByRole("button", { name: /^Answer….*PHS110/ })).toHaveFocus(),
    );
  });

  it("reads only those it counted", async () => {
    const api = mock("sharing-batch");
    const calls = watch(api);
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    const read = await within(region).findByRole("button", { name: "Read syllabi for 2 courses" });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(
      await within(region).findByText("Done: 2 courses have dates to check."),
    ).toBeInTheDocument();
    const answers = await Promise.all(
      (calls.readAll.mock.calls[0]?.[0] ?? []).map((id) => answerOf(api, id)),
    );
    expect(answers).toEqual(["allowed", "allowed"]);
  });

  it("goes back to the course asked about when it still waits", async () => {
    const api = mock("sharing-batch");
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    const last = await within(region).findByRole("button", { name: /^Answer….*PHS110/ });
    for (const close of ["Close without answering", "Not sure"]) {
      await user.click(last);
      const sheet = await screen.findByRole("dialog", { name: /^Can PHS110/ });
      await user.click(within(sheet).getByRole("button", { name: close }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await waitFor(() => expect(last).toHaveFocus());
    }
  });

  it("only asks when none can be read yet", async () => {
    renderRoute("/courses", { api: mock("sharing-unanswered") });
    const region = await card();
    await waitFor(() =>
      expect(list(region, "2 courses wait for your answer")).toEqual(["DEM332", "DEM240"]),
    );
    expect(within(region).queryByRole("button", { name: /^Read syllabi for/ })).toBeNull();
  });

  it("isn't there when every course said no", async () => {
    const api = mock("sharing-not-allowed");
    const estimate = vi.spyOn(api, "estimateGeneration");
    renderRoute("/courses", { api });
    await screen.findByRole("heading", { level: 2, name: "This week" });
    await waitFor(() => expect(estimate).toHaveBeenCalled());
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "Read syllabi with AI" })).toBeNull(),
    );
  });
});
