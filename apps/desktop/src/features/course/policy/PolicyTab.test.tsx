import { act, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "@/api/errors";
import { createMockApi } from "@/api/mock";
import { brand, localized } from "@/brand";
import i18n from "@/i18n";
import { paths } from "@/lib/routes";
import { useUiStore } from "@/stores/ui";
import { renderRoute } from "@/test/render";
import { DEMO099, DEMO101, DEMO205, DEMO310, openCourse } from "../testing";

const NOTE = "Syllabus section 4: AI may be used to review material only.";

function headerStatus() {
  return screen.getByRole("list", { name: "Course status" });
}

describe("AI policy tab", () => {
  it("lists all five policies with descriptions and the brand hint", async () => {
    await openCourse(DEMO205, { query: "tab=policy" });

    const group = screen.getByRole("radiogroup", { name: "How can you use AI in this course?" });
    expect(within(group).getAllByRole("radio")).toHaveLength(5);
    expect(within(group).getByRole("radio", { name: "Not set" })).toBeChecked();
    expect(within(group).getByRole("radio", { name: "No AI" })).toHaveAccessibleDescription(
      "No generative AI for this course's assessed work.",
    );
    expect(screen.getByText(localized(brand.aiPolicyHint, "en"))).toBeInTheDocument();
    expect(screen.getByText(/it won't read this course's materials/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save AI policy" })).toHaveAttribute(
      "aria-disabled",
      "true",
    );
  });

  it("says that the AI app doesn't see the setting of a hidden course", async () => {
    const { user, api } = await openCourse(DEMO099, { query: "tab=policy" });
    const setPolicy = vi.spyOn(api, "setCoursePolicy");
    const form = screen.getByRole("form", { name: "How can you use AI in this course?" });
    expect(form).toHaveTextContent(
      "This course is hidden, so your AI app doesn't see this setting or the note.",
    );
    expect(within(form).queryByText(/Your AI app sees/)).not.toBeInTheDocument();
    const note = within(form).getByLabelText("Paste the rule from your syllabus (optional)");
    expect(note).not.toHaveAttribute("aria-describedby");

    // It can still be set, for when the course shows again.
    await user.type(note, NOTE);
    await user.click(within(form).getByRole("button", { name: "Save AI policy" }));
    expect(setPolicy).toHaveBeenCalledWith(DEMO099, expect.any(String), NOTE);
  });

  it("describes the note's field where the AI app sees it", async () => {
    await openCourse(DEMO205, { query: "tab=policy" });
    expect(
      screen.getByLabelText("Paste the rule from your syllabus (optional)"),
    ).toHaveAccessibleDescription(/Your AI app sees this note too/);
    expect(screen.queryByText(/This course is hidden/)).not.toBeInTheDocument();
  });

  it("saves a new policy with a note and updates the header badge", async () => {
    const { user, api } = await openCourse(DEMO205, { query: "tab=policy" });
    const setPolicy = vi.spyOn(api, "setCoursePolicy");
    expect(within(headerStatus()).getByText("Not set")).toBeInTheDocument();

    await user.click(screen.getByRole("radio", { name: "Learning aid only" }));
    await user.type(screen.getByLabelText("Paste the rule from your syllabus (optional)"), NOTE);
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Save AI policy" }));

    expect(setPolicy).toHaveBeenCalledWith(DEMO205, "learning_aid", NOTE);
    expect(await screen.findByText("AI policy saved")).toBeInTheDocument();
    expect(await within(headerStatus()).findByText("Learning aid only")).toBeInTheDocument();
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Learning aid only" })).toBeChecked();
    expect(screen.getByLabelText("Paste the rule from your syllabus (optional)")).toHaveValue(NOTE);
    const save = screen.getByRole("button", { name: "Save AI policy" });
    expect(save).toHaveAttribute("aria-disabled", "true");
    expect(save).toHaveFocus(); // focus isn't dropped to <body> after saving
  });

  it("can be changed with the keyboard and discarded", async () => {
    const { user } = await openCourse(DEMO101, { query: "tab=policy" });
    const current = screen.getByRole("radio", { name: "Learning aid only" });
    expect(current).toBeChecked();

    current.focus();
    // Radix moves focus on a timer and selects while the arrow key is held, like a real press.
    await user.keyboard("{ArrowDown>}");
    await waitFor(() =>
      expect(screen.getByRole("radio", { name: "Allowed with citation" })).toBeChecked(),
    );
    await user.keyboard("{/ArrowDown}");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(screen.getByRole("radio", { name: "Learning aid only" })).toBeChecked();
    expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();
  });

  it("keeps unsaved changes when switching tabs", async () => {
    const { user } = await openCourse(DEMO205, { query: "tab=policy" });
    await user.click(screen.getByRole("radio", { name: "No AI" }));

    await user.click(screen.getByRole("tab", { name: "Deadlines" }));
    await user.click(screen.getByRole("tab", { name: "AI policy" }));

    expect(screen.getByRole("radio", { name: "No AI" })).toBeChecked();
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });

  it("explains a failed save by error kind", async () => {
    const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
    vi.spyOn(api, "setCoursePolicy").mockRejectedValueOnce(
      new ApiError("busy", "Another PageLamp process is already syncing."),
    );
    const { user } = await openCourse(DEMO205, { api, query: "tab=policy" });

    await user.click(screen.getByRole("radio", { name: "No restrictions" }));
    await user.click(screen.getByRole("button", { name: "Save AI policy" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "A sync is already running. Try again when it finishes.",
    );
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();

    // Editing again clears the old message; a retry then saves.
    await user.click(screen.getByRole("radio", { name: "Allowed with citation" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save AI policy" }));
    expect(await screen.findByText("AI policy saved")).toBeInTheDocument();
  });

  describe("AI access to materials", () => {
    const LABEL = "Let my AI app read this course's materials";

    it("turns reading the materials off and on again", async () => {
      const { user, api } = await openCourse(DEMO101, { query: "tab=policy" });
      const setAccess = vi.spyOn(api, "setCourseAiAccess");
      const toggle = screen.getByRole("switch", { name: LABEL });
      expect(toggle).toBeChecked();
      expect(toggle).toHaveAccessibleDescription(
        "When you ask about this course, your AI app can read its materials.",
      );

      await user.click(toggle);
      expect(setAccess).toHaveBeenCalledWith(DEMO101, false);
      expect(
        await screen.findByText("Your AI app will no longer read this course's materials"),
      ).toBeInTheDocument();
      await waitFor(() =>
        expect(toggle).toHaveAccessibleDescription(
          "Your AI app can still see deadlines and course structure, but not the materials. PageLamp doesn't read this course's syllabus with AI either.",
        ),
      );
      expect(toggle).not.toBeChecked();
      expect(toggle).toHaveFocus();

      await user.click(toggle);
      expect(setAccess).toHaveBeenLastCalledWith(DEMO101, true);
      await waitFor(() => expect(toggle).toBeChecked());
    });

    it("says why a sync turned it off, until the student turns it on", async () => {
      const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
      await api.setCourseAiAccess(DEMO101, false);
      const real = api.courseOverview.bind(api);
      vi.spyOn(api, "courseOverview").mockImplementation(async (id) => {
        const overview = await real(id);
        // Like the facade: names only while it is off for this reason.
        const off = !overview.course.ai_access;
        return { ...overview, ai_access_off_for: off ? ["{{product}} 1", "Old notes"] : [] };
      });
      const { user } = await openCourse(DEMO101, { api, query: "tab=policy" });
      const toggle = screen.getByRole("switch", { name: LABEL });
      const reason =
        "PageLamp turned this off because files of {{product}} 1 and Old notes, which your AI app wasn't allowed to read, were in this course's folder. You can turn it on again.";
      expect(screen.getByText(reason)).toBeInTheDocument();
      expect(toggle).toHaveAccessibleDescription(
        `${reason} Your AI app can still see deadlines and course structure, but not the materials. PageLamp doesn't read this course's syllabus with AI either.`,
      );

      // "No AI" keeps the materials away by itself: turning this on would change nothing.
      await user.click(screen.getByRole("radio", { name: "No AI" }));
      await user.click(screen.getByRole("button", { name: "Save AI policy" }));
      await waitFor(() => expect(toggle).toHaveAttribute("aria-disabled", "true"));
      expect(screen.queryByText(reason)).toBeNull();
      await user.click(screen.getByRole("radio", { name: "Not set" }));
      await user.click(screen.getByRole("button", { name: "Save AI policy" }));
      expect(await screen.findByText(reason)).toBeInTheDocument();

      await user.click(toggle);
      await waitFor(() => expect(toggle).toBeChecked());
      expect(screen.queryByText(reason)).toBeNull();
    });

    it("withholds the materials of a 'No AI' course whatever the switch says", async () => {
      const { user, api } = await openCourse(DEMO310, { query: "tab=policy" });
      const setAccess = vi.spyOn(api, "setCourseAiAccess");
      const toggle = screen.getByRole("switch", { name: LABEL });
      expect(toggle).not.toBeChecked();
      expect(toggle).toHaveAttribute("aria-disabled", "true");
      expect(toggle).toHaveAccessibleDescription(
        "You marked this course “No AI”, so its materials aren't shared with your AI app. Change the AI policy to share them.",
      );
      await user.click(toggle);
      expect(setAccess).not.toHaveBeenCalled();
    });

    it("keeps the stored switch when the policy becomes 'No AI'", async () => {
      const { user, api } = await openCourse(DEMO101, { query: "tab=policy" });
      await user.click(screen.getByRole("radio", { name: "No AI" }));
      await user.click(screen.getByRole("button", { name: "Save AI policy" }));
      await screen.findByText("AI policy saved");

      const toggle = screen.getByRole("switch", { name: LABEL });
      await waitFor(() => expect(toggle).toHaveAttribute("aria-disabled", "true"));
      expect(toggle).not.toBeChecked();
      expect((await api.courseOverview(DEMO101)).course.ai_access).toBe(true);
    });

    const HIDDEN =
      "This course is hidden, so your AI app doesn't see it. This switch counts again once you show it.";

    it("says that the AI app doesn't see a hidden course, whatever the switch says", async () => {
      const { user, api } = await openCourse(DEMO099, { query: "tab=policy" });
      const setAccess = vi.spyOn(api, "setCourseAiAccess");
      const toggle = screen.getByRole("switch", { name: LABEL });
      expect(toggle).toBeChecked();
      expect(toggle).toHaveAccessibleDescription(HIDDEN);

      // It can still be set, for when the course shows again: no message says it counts now.
      await user.click(toggle);
      expect(setAccess).toHaveBeenLastCalledWith(DEMO099, false);
      expect(
        await screen.findByText(
          "Once you show this course again, your AI app won't read its materials",
        ),
      ).toBeInTheDocument();
      await waitFor(() => expect(toggle).not.toBeChecked());
      expect(toggle).toHaveAccessibleDescription(HIDDEN);

      await user.click(toggle);
      expect(setAccess).toHaveBeenLastCalledWith(DEMO099, true);
      expect(
        await screen.findByText(
          "Once you show this course again, your AI app can read its materials",
        ),
      ).toBeInTheDocument();
      await waitFor(() => expect(toggle).toBeChecked());
      expect(screen.queryByText(/will no longer read|can now read/)).toBeNull();
    });

    it("still names the policy of a hidden 'No AI' course, which holds once it shows", async () => {
      const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
      await api.setCourseHidden(DEMO310, true);
      const setAccess = vi.spyOn(api, "setCourseAiAccess");
      const { user } = await openCourse(DEMO310, { query: "tab=policy", api });
      const toggle = screen.getByRole("switch", { name: LABEL });
      expect(toggle).not.toBeChecked();
      expect(toggle).toHaveAttribute("aria-disabled", "true");
      expect(toggle).toHaveAccessibleDescription(
        "This course is hidden, so your AI app doesn't see it. You also marked it “No AI”, so even once you show it, its materials aren't shared with your AI app.",
      );
      await user.click(toggle);
      expect(setAccess).not.toHaveBeenCalled();
    });

    it("says it in Chinese", async () => {
      useUiStore.setState({ locale: "zh-CN" });
      await i18n.changeLanguage("zh-CN");
      const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
      const { router } = renderRoute(`${paths.course(DEMO099)}?tab=policy`, { api });
      const toggle = await screen.findByRole("switch", {
        name: "允许 AI 应用读取这门课的资料",
      });
      expect(toggle).toHaveAccessibleDescription(
        "这门课已隐藏，所以 AI 应用看不到它。你重新显示它之后，这个开关才起作用。",
      );
      await api.setCourseHidden(DEMO310, true);
      await act(() => router.navigate(`${paths.course(DEMO310)}?tab=policy`));
      expect(
        await screen.findByText(
          "这门课已隐藏，所以 AI 应用看不到它。你还把它标记为“禁止使用 AI”，所以重新显示它之后，它的资料也不会共享给 AI 应用。",
        ),
      ).toBeInTheDocument();
    });
  });
});
