import { act, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import i18n from "@/i18n";
import { paths } from "@/lib/routes";
import { useUiStore } from "@/stores/ui";
import { renderRoute } from "@/test/render";
import { DEMO099, DEMO101, DEMO205, DEMO310, openCourse } from "../testing";

const QUESTION = "Can this course's materials (slides, notes) be shared with an AI service?";

describe("question (b): sharing materials with AI services", () => {
  it("starts unanswered, says what happens meanwhile, and saves an answer", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    await api.setCourseMaterialSharing(DEMO101, "unanswered");
    const { user } = await openCourse(DEMO101, { query: "tab=policy", api });
    const save = vi.spyOn(api, "setCourseMaterialSharing");
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    const radios = within(group).getAllByRole("radio");
    expect(radios).toHaveLength(3);
    for (const radio of radios) expect(radio).not.toBeChecked();
    expect(group).toHaveAccessibleDescription(
      /Not answered yet\. Until you answer “Yes, it's allowed”, PageLamp sends none of the text/,
    );

    await user.click(within(group).getByRole("radio", { name: "Not sure" }));
    await vi.waitFor(() => expect(save).toHaveBeenCalledWith(DEMO101, "not_sure"));
    expect(await screen.findByText("Answer saved")).toBeInTheDocument();
    expect(await within(group).findByRole("radio", { name: "Not sure" })).toBeChecked();
    expect(screen.queryByText(/Not answered yet/)).toBeNull();
  });

  it("saves once when arrow keys pass through the options", async () => {
    const { user, api } = await openCourse(DEMO101, { query: "tab=policy" });
    const save = vi.spyOn(api, "setCourseMaterialSharing");
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    await user.click(within(group).getByRole("radio", { name: "Yes, it's allowed" }));
    // Radix moves focus on a timer and selects while the arrow key is held, like a real press.
    for (const next of ["Not sure", "No, it's not allowed"]) {
      await user.keyboard("{ArrowDown>}");
      await vi.waitFor(() =>
        expect(within(group).getByRole("radio", { name: next })).toBeChecked(),
      );
      await user.keyboard("{/ArrowDown}");
    }
    await vi.waitFor(() => expect(save).toHaveBeenCalled());
    expect(save).toHaveBeenCalledTimes(1);
    expect(save).toHaveBeenCalledWith(DEMO101, "not_allowed");
  });

  it("ends with the student's last answer, also when saving the one before is slow", async () => {
    const { user, api } = await openCourse(DEMO205, { query: "tab=policy" });
    const write = api.setCourseMaterialSharing;
    const stored: string[] = [];
    let finishFirst = () => {};
    const slow = new Promise<void>((resolve) => {
      finishFirst = resolve;
    });
    const save = vi
      .spyOn(api, "setCourseMaterialSharing")
      .mockImplementation(async (courseId, answer) => {
        if (answer === "allowed") await slow;
        stored.push(answer);
        return write(courseId, answer);
      });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    await user.click(within(group).getByRole("radio", { name: "Yes, it's allowed" }));
    await vi.waitFor(() => expect(save).toHaveBeenCalledWith(DEMO205, "allowed"));
    // Back to the answer that was saved before, while "allowed" is still on its way.
    await user.click(within(group).getByRole("radio", { name: "No, it's not allowed" }));
    await new Promise((resolve) => setTimeout(resolve, 700));
    finishFirst();
    await vi.waitFor(() => expect(stored).toEqual(["allowed", "not_allowed"]));
    expect(within(group).getByRole("radio", { name: "No, it's not allowed" })).toBeChecked();
  });

  it("goes back to the answer that holds when one isn't saved, so it can be picked again", async () => {
    const { user, api } = await openCourse(DEMO205, { query: "tab=policy" });
    const write = api.setCourseMaterialSharing;
    const save = vi
      .spyOn(api, "setCourseMaterialSharing")
      .mockRejectedValueOnce(new ApiError("busy", "busy"));
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    const radio = (name: string) => within(group).getByRole("radio", { name });
    await user.click(radio("Yes, it's allowed"));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      /^Your answer wasn't saved; “No, it's not allowed” still holds\./,
    );
    expect(radio("No, it's not allowed")).toBeChecked();
    expect(radio("Yes, it's allowed")).not.toBeChecked();

    save.mockImplementation(write);
    await user.click(radio("Yes, it's allowed"));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(await screen.findByText("Answer saved")).toBeInTheDocument();
    expect(radio("Yes, it's allowed")).toBeChecked();
    expect(save).toHaveBeenCalledTimes(2);
  });

  it("says a question that wasn't answered yet still isn't, also once the page is left", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    await api.setCourseMaterialSharing(DEMO101, "unanswered");
    vi.spyOn(api, "setCourseMaterialSharing").mockRejectedValue(new ApiError("busy", "busy"));
    const NOT_SAVED = "Your answer wasn't saved; the question is still not answered.";
    const { user, router } = await openCourse(DEMO101, { query: "tab=policy", api });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    await user.click(within(group).getByRole("radio", { name: "Not sure" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(NOT_SAVED);
    expect(within(group).getByRole("radio", { name: "Not sure" })).not.toBeChecked();

    await user.click(within(group).getByRole("radio", { name: "Not sure" }));
    await act(() => router.navigate("/courses"));
    // The section is gone: a toast says it.
    expect(await screen.findByText(NOT_SAVED)).toBeInTheDocument();
  });

  const LOCAL = /A model on this computer still works/;

  it("promises no model on this computer for a “No AI” course, and says why first", async () => {
    await openCourse(DEMO310, { query: "tab=policy" });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    const WHY =
      "AI doesn't read this course's materials now, because you marked the course “No AI”. Your answer counts once you change that.";
    expect(group).toHaveAccessibleDescription(WHY);
    // Before the question and its answers.
    const question = screen.getByText(QUESTION);
    expect(screen.getByText(WHY).compareDocumentPosition(question)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    for (const name of ["Not sure", "No, it's not allowed"]) {
      const radio = within(group).getByRole("radio", { name });
      expect(radio).toHaveAccessibleDescription(/to a cloud service/);
      expect(radio).not.toHaveAccessibleDescription(LOCAL);
    }
  });

  it("follows the switch for AI access: off, no model reads them, one here neither", async () => {
    const { user } = await openCourse(DEMO101, { query: "tab=policy" });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    const notSure = within(group).getByRole("radio", { name: "Not sure" });
    expect(notSure).toHaveAccessibleDescription(LOCAL);
    expect(screen.queryByText(/^AI doesn't read this course's materials now/)).toBeNull();

    const toggle = screen.getByRole("switch", {
      name: "Let my AI app read this course's materials",
    });
    await user.click(toggle);
    expect(
      await screen.findByText(
        "AI doesn't read this course's materials now, because “Let my AI app read this course's materials” is off. Your answer counts once you turn it on.",
      ),
    ).toBeInTheDocument();
    expect(notSure).not.toHaveAccessibleDescription(LOCAL);

    await user.click(toggle);
    await vi.waitFor(() => expect(notSure).toHaveAccessibleDescription(LOCAL));
    expect(screen.queryByText(/^AI doesn't read this course's materials now/)).toBeNull();
  });

  it("says it for a hidden course too", async () => {
    await openCourse(DEMO099, { query: "tab=policy" });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    expect(group).toHaveAccessibleDescription(
      /^AI doesn't read this course's materials now, because this course is hidden\. Your answer counts once you show it again\./,
    );
    for (const name of ["Not sure", "No, it's not allowed"]) {
      expect(within(group).getByRole("radio", { name })).not.toHaveAccessibleDescription(LOCAL);
    }
  });

  it("names every reason, so the answer isn't promised to count after the first", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    await api.setCourseAiAccess(DEMO101, false);
    await api.setCoursePolicy(DEMO101, "prohibited", null);
    const { user } = await openCourse(DEMO101, { query: "tab=policy", api });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    expect(group).toHaveAccessibleDescription(
      "AI doesn't read this course's materials now. Your answer counts once you change all of this: You marked the course “No AI”. “Let my AI app read this course's materials” is off.",
    );
    expect(within(group).getByRole("radio", { name: "Not sure" })).not.toHaveAccessibleDescription(
      LOCAL,
    );
    // With the policy changed, the switch is what is left.
    await user.click(screen.getByRole("radio", { name: "Learning aid only" }));
    await user.click(screen.getByRole("button", { name: "Save AI policy" }));
    await vi.waitFor(() =>
      expect(group).toHaveAccessibleDescription(
        "AI doesn't read this course's materials now, because “Let my AI app read this course's materials” is off. Your answer counts once you turn it on.",
      ),
    );
  });

  it("says it in Chinese", async () => {
    useUiStore.setState({ locale: "zh-CN" });
    await i18n.changeLanguage("zh-CN");
    renderRoute(`${paths.course(DEMO310)}?tab=policy`);
    expect(
      await screen.findByText(
        "你把这门课标记为“禁止使用 AI”，所以 AI 现在不会读取它的资料。你改动这项规定之后，这里的回答才起作用。",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/这台电脑上的模型仍然可以用/)).toBeNull();
  });

  it("shows a saved answer with what it means, never styled as an error", async () => {
    await openCourse(DEMO205, { query: "tab=policy" });
    const group = await screen.findByRole("radiogroup", { name: QUESTION });
    const notAllowed = within(group).getByRole("radio", { name: "No, it's not allowed" });
    expect(notAllowed).toBeChecked();
    expect(notAllowed).toHaveAccessibleDescription(
      /never sends the text of this course's materials to a cloud service/,
    );
    const section = group.closest("section");
    expect(section?.querySelector(".text-destructive")).toBeNull();
  });
});
