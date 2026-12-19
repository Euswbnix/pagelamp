import { act, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { DEMO101, DEMO205, openCourse } from "../testing";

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
