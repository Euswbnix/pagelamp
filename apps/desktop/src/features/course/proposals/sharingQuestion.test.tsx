import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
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
      await screen.findByText(
        "Answer saved. PageLamp sends none of the materials' text until you start it.",
      ),
    ).toBeInTheDocument();

    // The button now starts it, with its cost; nothing has been read yet.
    const read = await within(section).findByRole("button", { name: READ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    expect(read).not.toHaveAttribute("aria-haspopup");
    expect(within(section).getByText(/tokens in/)).toBeInTheDocument();
    // Focus goes to the section, not to the button that sends: the same key would press it.
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 3, name: "Read with AI" })).toHaveFocus(),
    );
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(read).not.toHaveFocus();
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
      await within(section).findByText(
        /^You answered “Not sure”, so PageLamp sends none of the text of this course's materials/,
      ),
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

  it("names a material that comes in or goes out by itself, and keeps the rows in place", async () => {
    // Five to read and four places: the last of them waits for one.
    const api = mock("sharing-batch");
    const { candidates } = await api.courseCalendar(COURSE);
    const { user, sheet } = await openQuestion(api);
    const tick = (title: string) => within(sheet).getByRole("checkbox", { name: title });
    const titles = () =>
      within(sheet)
        .getAllByRole("checkbox")
        .map((box) => box.getAttribute("id") && sheet.querySelector(`[for="${box.id}"]`))
        .map((label) => (label as HTMLElement | null)?.textContent);
    const said = () => within(sheet).getAllByRole("status")[0]?.textContent;
    const rows = titles();
    expect(rows).toEqual(candidates.map((c) => c.title));
    expect(tick("Course information")).not.toBeChecked();
    expect(tick("Course information")).toHaveAccessibleDescription(
      "Not read: other materials come first. Tick it to read it",
    );
    expect(said()).toBe("");

    await user.click(tick("Important dates"));
    const line = await within(sheet).findByText("Now read as well: Course information");
    expect(line.closest('[role="status"]')).not.toHaveClass("sr-only");
    expect(tick("Course information")).toBeChecked();
    expect(tick("Important dates")).not.toBeChecked();
    expect(titles()).toEqual(rows);

    await user.click(tick("Important dates"));
    expect(await within(sheet).findByText("No longer read: Course information")).toBeVisible();
    expect(within(sheet).queryByText(/^Now read as well/)).toBeNull();
    expect(tick("Important dates")).toBeChecked();
    expect(titles()).toEqual(rows);

    // Nothing but the student's own choice: nothing to say.
    await user.click(tick("Lecture schedule"));
    await within(sheet).findByText("Now read as well: Course information");
    await user.click(tick("Tutorial schedule"));
    await waitFor(() => expect(tick("Tutorial schedule")).not.toBeChecked());
    await waitFor(() => expect(said()).toBe(""));
    expect(titles()).toEqual(rows);
  });

  it("keeps a material the student had added where it was when it is left out", async () => {
    const api = mock("sharing-batch");
    const { recent_materials } = await api.courseOverview(COURSE);
    const own = recent_materials.find((m) => m.title === "Lecture slides — Measuring placeholders");
    if (!own) throw new Error("no slides to add");
    await api.setCalendarSources(COURSE, [own.id], []);
    const { user, sheet } = await openQuestion(api);
    const tick = (title: string) => within(sheet).getByRole("checkbox", { name: title });
    const boxes = () =>
      within(sheet)
        .getAllByRole("checkbox")
        .map((box) => box.id);
    const before = boxes();
    await user.click(tick(own.title));
    // The facade no longer lists it: it was there only because the student had added it.
    await within(sheet).findByText("Now read as well: Tutorial schedule");
    expect((await api.courseCalendar(COURSE)).candidates.map((c) => c.title)).not.toContain(
      own.title,
    );
    expect(tick(own.title)).not.toBeChecked();
    expect(boxes()).toEqual(before);
    await user.click(tick(own.title));
    await within(sheet).findByText("No longer read: Tutorial schedule");
    expect(within(sheet).queryByText(/^Now read as well/)).toBeNull();
    expect(tick(own.title)).toBeChecked();
    expect(boxes()).toEqual(before);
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
    // Said there, so not in a toast as well.
    expect(screen.queryByText(/^Your answer for DEM240/)).toBeNull();
    expect(within(section).getByRole("button", { name: READ, hidden: true })).toHaveAttribute(
      "aria-haspopup",
      "dialog",
    );
  });

  it("says it is saving, and that a closed sheet's answer wasn't saved", async () => {
    const api = mock("sharing-unanswered");
    let fail = () => {};
    vi.spyOn(api, "setCourseMaterialSharing").mockImplementation(
      () =>
        new Promise((_, reject) => {
          fail = () => reject(new ApiError("busy", "busy"));
        }),
    );
    const { user, sheet, section } = await openQuestion(api);
    const saving = () => within(sheet).queryByText("Saving your answer…");
    expect(saving()).toBeNull();
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await waitFor(() => expect(saving()).toHaveAttribute("role", "status"));
    // An answer was given: the button no longer says there is none.
    expect(within(sheet).queryByRole("button", { name: "Close without answering" })).toBeNull();
    await user.click(within(sheet).getAllByRole("button", { name: "Close" })[0] as HTMLElement);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await act(async () => fail());
    expect(await screen.findByText(/^Your answer for DEM240.* wasn't saved$/)).toBeInTheDocument();
    expect(await answerOf(api, COURSE)).toBe("unanswered");
    expect(within(section).getByRole("button", { name: READ })).toHaveAttribute("aria-haspopup");
  });

  it("no longer says why a start was held once the student has answered", async () => {
    const api = mock("sharing-unanswered");
    // Held only when it starts: the estimate took the model for one on this computer.
    const estimate = api.estimateGeneration;
    let started = false;
    vi.spyOn(api, "estimateGeneration").mockImplementation(async (request) => {
      const real = await estimate(request);
      return started ? real : { ...real, would_block: null, held: [] };
    });
    vi.spyOn(api, "readCourseCalendar").mockImplementation(async () => {
      started = true;
      throw new ApiError("blocked", "Not answered.", { blocked: "material_sharing_unanswered" });
    });
    const { user, section } = await openReading(api);
    const read = await within(section).findByRole("button", { name: READ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    const alert = await within(section).findByRole("alert");
    expect(alert).toHaveTextContent(/You haven't said whether this course's materials/);
    const ask = await waitFor(() => {
      const button = within(section).getByRole("button", { name: READ });
      expect(button).toHaveAttribute("aria-haspopup", "dialog");
      return button;
    });
    await user.click(ask);
    const sheet = await screen.findByRole("dialog");
    await user.click(within(sheet).getByRole("button", { name: "Yes, it's allowed" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await within(section).findByText(/tokens in/)).toBeInTheDocument();
    expect(within(section).queryByRole("alert")).toBeNull();
  });

  it("no longer says that sharing isn't allowed once the student has said it is", async () => {
    const api = mock("sharing-unanswered");
    await api.setCourseMaterialSharing(COURSE, "not_allowed");
    // Refused only when it starts: the estimate took the model for one on this computer.
    const estimate = api.estimateGeneration;
    vi.spyOn(api, "estimateGeneration").mockImplementation(async (request) => ({
      ...(await estimate(request)),
      would_block: null,
      held: [],
    }));
    vi.spyOn(api, "readCourseCalendar").mockImplementation(async () => {
      throw new ApiError("blocked", "Not allowed.", { blocked: "material_sharing_not_allowed" });
    });
    const { user, section } = await openReading(api);
    const read = await within(section).findByRole("button", { name: READ });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
    await user.click(read);
    expect(await within(section).findByRole("alert")).toHaveTextContent(
      /You said this course doesn't allow sharing its materials/,
    );
    // The answer is changed where it is kept; the reading's section stays as it was meanwhile.
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    await user.click(await screen.findByRole("radio", { name: /^Yes, it's allowed/ }));
    await waitFor(async () => expect(await answerOf(api, COURSE)).toBe("allowed"), {
      timeout: 3_000,
    });
    await user.click(screen.getByRole("tab", { name: "Timeline" }));
    const again = await screen.findByRole("region", { name: "Read with AI" });
    await waitFor(() => expect(within(again).queryByRole("alert")).toBeNull());
  });

  it("isn't started by the Enter that said yes, held on", async () => {
    const api = mock("sharing-unanswered");
    const calls = watch(api);
    const { user, sheet, section } = await openQuestion(api);
    within(sheet).getByRole("button", { name: "Yes, it's allowed" }).focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const read = await waitFor(() => {
      const button = within(section).getByRole("button", { name: READ });
      expect(button).toHaveAttribute("data-generate");
      expect(button).not.toHaveAttribute("aria-disabled");
      return button;
    });
    await waitFor(() => expect(document.body).not.toHaveFocus());
    // A second press goes nowhere, and a key still down does nothing on the button either.
    await user.keyboard("{Enter}");
    expect(calls.read).not.toHaveBeenCalled();
    expect(fireEvent.keyDown(read, { key: "Enter", repeat: true })).toBe(false);
    // A press of its own does.
    expect(fireEvent.keyDown(read, { key: "Enter" })).toBe(true);
    read.focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(calls.read).toHaveBeenCalledTimes(1));
  });

  it("follows what was changed elsewhere when the student comes back to the window", async () => {
    const api = mock("sharing-unanswered");
    const { sheet } = await openQuestion(api);
    expect(within(sheet).getByRole("heading", { name: "Your answer" })).toBeInTheDocument();
    // From the command line, say.
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id: "openai" },
      model: "gpt-5.4-mini",
      effort: "lowest",
    });
    await api.setCourseMaterialSharing(COURSE, "not_sure");
    act(() => void window.dispatchEvent(new Event("focus")));
    await waitFor(() =>
      expect(sheet).toHaveAccessibleDescription(/to OpenAI \(model: gpt-5\.4-mini\)/),
    );
    expect(
      await within(sheet).findByRole("heading", { name: "Your answer (so far: Not sure)" }),
    ).toBeInTheDocument();
  });

  it.each([
    ["custom", "demo-model-large", /\(llm\.example\.edu:8443\) \(model: demo-model-large\)/],
    ["lm_studio", "qwen3.5-4b", /to LM Studio \(llm\.example\.edu:8443\) \(model: qwen3\.5-4b\)/],
  ] as const)("says whose server it is when the name doesn't (%s)", async (preset, model, says) => {
    const api = mock("sharing-unanswered");
    const url = "https://llm.example.edu:8443/v1";
    const { provider_id } = await api.addModelProvider(preset, url, "demo-key-0000Zt3k");
    await api.setFeatureModel("course_calendar", {
      backend: { kind: "provider", provider_id },
      model,
      effort: "lowest",
    });
    const { sheet } = await openQuestion(api);
    await waitFor(() => expect(sheet).toHaveAccessibleDescription(says));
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
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 3, name: "Read with AI" })).toHaveFocus(),
    );

    // Another answer on its way from the policy tab: no start until it is stored, from the
    // moment it is picked, before it is sent to be saved.
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    const no = await screen.findByRole("radio", { name: "No, it's not allowed" });
    fireEvent.click(no);
    expect(finish).toHaveLength(1);
    expect(start).toHaveAttribute("aria-disabled", "true");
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

  it("stays free after an answer on the policy tab is saved, also one given while leaving", async () => {
    const api = mock("sharing-allowed");
    const { user, section, router } = await openReading(api);
    const save = vi.spyOn(api, "setCourseMaterialSharing");
    const start = () => within(section).getByRole("button", { name: READ, hidden: true });
    await waitFor(() => expect(start()).not.toHaveAttribute("aria-disabled"));
    await user.click(screen.getByRole("tab", { name: "AI policy" }));
    const radio = (name: string) => screen.getByRole("radio", { name });
    fireEvent.click(radio("Not sure"));
    fireEvent.click(radio("Yes, it's allowed"));
    expect(start()).toHaveAttribute("aria-disabled", "true");
    await waitFor(() => expect(save).toHaveBeenCalledWith(COURSE, "allowed"));
    await waitFor(() => expect(start()).not.toHaveAttribute("aria-disabled"));

    fireEvent.click(radio("Not sure"));
    await act(() => router.navigate("/courses"));
    await waitFor(() => expect(save).toHaveBeenLastCalledWith(COURSE, "not_sure"));
    // Another course can be read: its Generate isn't held by an answer that is stored.
    const read = await screen.findByRole("button", { name: "Read the syllabus for 1 course" });
    await waitFor(() => expect(read).not.toHaveAttribute("aria-disabled"));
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
    expect(
      await screen.findByText(/^Answer saved\. PageLamp sends none of the materials' text/),
    ).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBe(again);
    // The last answer given is the one that stays.
    await user.click(within(again).getByRole("button", { name: "No, it's not allowed" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await answerOf(api, COURSE)).toBe("not_allowed");
  });
});

describe("leaving yes while a reading runs", () => {
  const STOPPED = /^The cloud model was stopped, and nothing from that run was kept\./;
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
      // Some of it may have gone out: the tab beside it gives the rule, not what happened.
      if (answer !== "Not sure") {
        within(section).getByRole("region", { name: NOT_WITH_CLOUD, hidden: true });
      }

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

  /** DEM240 is the only one left to ask about: DEM332 said no. */
  async function lastOne(api: Api) {
    await api.setCourseMaterialSharing(OTHER, "not_allowed");
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    await user.click(await within(region).findByRole("button", { name: /^Answer….*DEM240/ }));
    const sheet = await screen.findByRole("dialog", { name: /^Can DEM240/ });
    const gone = () =>
      waitFor(() =>
        expect(screen.queryByRole("region", { name: "Read syllabi with AI", hidden: true })).toBe(
          null,
        ),
      );
    return { user, sheet, gone };
  }

  it("stays open when nothing is ticked any more and the card behind it goes", async () => {
    const api = mock("sharing-unanswered");
    const { user, sheet, gone } = await lastOne(api);
    const tick = (title: string) => within(sheet).getByRole("checkbox", { name: title });
    await within(sheet).findByRole("checkbox", { name: "Course outline" });
    await user.click(tick("Lecture schedule"));
    await waitFor(() => expect(tick("Lecture schedule")).not.toBeChecked());
    await user.click(tick("Course outline"));
    await gone();
    expect(screen.getByRole("dialog")).toBe(sheet);
    expect(within(sheet).getByText(/^Nothing is ticked/)).toBeInTheDocument();
    // It can be undone there, and the card is back with the course.
    await user.click(tick("Course outline"));
    await waitFor(() => expect(tick("Course outline")).toBeChecked());
    await user.keyboard("{Escape}");
    const ask = await within(await card()).findByRole("button", { name: /^Answer….*DEM240/ });
    await waitFor(() => expect(ask).toHaveFocus());
  });

  it("leaves focus at the courses when the last answer takes the card away", async () => {
    const api = mock("sharing-unanswered");
    const { user, sheet, gone } = await lastOne(api);
    await user.click(within(sheet).getByRole("button", { name: "No, it's not allowed" }));
    await gone();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await answerOf(api, COURSE)).toBe("not_allowed");
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 2, name: "Your courses" })).toHaveFocus(),
    );
  });

  it("tells two courses with one code apart", async () => {
    const api = mock("sharing-unanswered");
    const courses = api.listCourses;
    vi.spyOn(api, "listCourses").mockImplementation(async () =>
      (await courses()).map((c) => ({ ...c, course: { ...c.course, code: "DEM100" } })),
    );
    const { user } = renderRoute("/courses", { api });
    const region = await card();
    const first = await within(region).findByRole("button", {
      name: "Answer… DEM100 — Methods of Demonstration",
    });
    await user.click(first);
    expect(
      await screen.findByRole("dialog", {
        name: "Can DEM100 — Methods of Demonstration's materials be shared with an AI service?",
      }),
    ).toBeInTheDocument();
    expect(
      within(region).getByRole("link", { name: "DEM100 — Placeholder Structures", hidden: true }),
    ).toBeInTheDocument();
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
