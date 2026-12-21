import { screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createMockApi } from "@/api/mock";
import i18n from "@/i18n";
import { useUiStore } from "@/stores/ui";
import { renderWithProviders } from "@/test/render";
import { BudgetField } from "./BudgetField";

// Not "each run": one on this computer is free and never held back.
const ASKS = "PageLamp asks before each paid run whose cost it can estimate.";

function show(spent: number, monthly: number | null) {
  const api = createMockApi({ latencyMs: 0 });
  const save = vi.spyOn(api, "setMonthlyBudget");
  const budget = { monthly_micro_usd: monthly, spent_micro_usd: spent, warn_at_percent: 80 };
  return { save, ...renderWithProviders(<BudgetField budget={budget} />, { api }) };
}

async function inChinese() {
  useUiStore.setState({ locale: "zh-CN" });
  await i18n.changeLanguage("zh-CN");
}

describe("the monthly budget", () => {
  it("saves a decimal comma as what it says, not a hundred times as much", async () => {
    const { user, save } = show(0, 5_000_000);
    const field = screen.getByLabelText("Budget in US dollars");
    for (const typed of ["2,50", "２，５０"]) {
      await user.clear(field);
      await user.type(field, typed);
      await user.click(screen.getByRole("button", { name: "Save budget" }));
      await waitFor(() => expect(save).toHaveBeenLastCalledWith(2_500_000));
    }
    expect(save).toHaveBeenCalledTimes(2);
    expect(field).not.toHaveAttribute("aria-invalid");
  });

  it.each([
    {
      language: "en",
      label: "Budget in US dollars",
      button: "Save budget",
      none: "No budget",
      message: "Write the amount without a thousands separator, like 5, 2.50 or 1250.",
    },
    {
      language: "zh-CN",
      label: "预算（美元）",
      button: "保存预算",
      none: "不设预算",
      message: "请填写金额，不要加千位分隔符，例如 5、2.50 或 1250。",
    },
  ])("doesn't save what could be two amounts, and says how to write it ($language)", async (l) => {
    if (l.language === "zh-CN") await inChinese();
    const { user, save } = show(0, 5_000_000);
    const field = await screen.findByLabelText(l.label);
    await user.clear(field);
    await user.type(field, "1,250");
    await user.click(screen.getByRole("button", { name: l.button }));
    expect(screen.getByRole("alert")).toHaveTextContent(l.message);
    expect(field).toHaveAttribute("aria-invalid", "true");
    expect(field).toHaveAccessibleDescription(l.message);
    expect(save).not.toHaveBeenCalled();
    // What the field says doesn't count without a budget.
    await user.click(screen.getByLabelText(l.none));
    expect(screen.queryByRole("alert")).toBeNull();
    await user.click(screen.getByRole("button", { name: l.button }));
    await waitFor(() => expect(save).toHaveBeenCalledWith(null));
  });

  it("marks the amount only until it is written anew, or doesn't count", async () => {
    const { user } = show(0, 5_000_000);
    const field = screen.getByLabelText("Budget in US dollars");
    const noBudget = screen.getByLabelText("No budget");
    async function refused() {
      await user.clear(field);
      await user.type(field, "1,250{Enter}");
      expect(screen.getByRole("alert")).toBeInTheDocument();
      expect(field).toHaveAttribute("aria-invalid", "true");
    }
    function unmarked() {
      expect(screen.queryByRole("alert")).toBeNull();
      expect(field).not.toHaveAttribute("aria-invalid");
      expect(field).toHaveAccessibleDescription(/safety net/);
    }
    await refused();
    await user.clear(field);
    await user.type(field, "1250");
    unmarked();
    // Nor is it said again, about an amount nobody tried to save.
    await refused();
    await user.click(noBudget);
    unmarked();
    await user.click(noBudget);
    unmarked();
  });

  it("says by how much it is over, with a full bar", () => {
    show(4_960_000, 3_000_000);
    expect(screen.getByText("$4.96 of $3.00 used this month")).toBeInTheDocument();
    expect(
      screen.getByText(`You're over this month's budget by $1.96. ${ASKS}`),
    ).toBeInTheDocument();
    expect(screen.queryByText(/You've used/)).toBeNull();
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "100");
  });

  it("says it in Chinese", async () => {
    await inChinese();
    show(4_960_000, 3_000_000);
    expect(
      await screen.findByText(
        "已超出本月预算 US$1.96。凡是要花钱且能预估费用的运行，PageLamp 都会先问你。",
      ),
    ).toBeInTheDocument();
  });

  it("is at 100%, not over, when just used up", () => {
    show(3_000_000, 3_000_000);
    expect(screen.getByText("You've used 100% of this month's budget.")).toBeInTheDocument();
    expect(screen.queryByText(/over this month's budget/)).toBeNull();
  });

  it("says what a budget of 0 means, before and after something was spent", () => {
    const { unmount } = show(0, 0);
    expect(screen.getByText(`With a budget of $0.00, ${ASKS}`)).toBeInTheDocument();
    expect(screen.queryByRole("progressbar")).toBeNull();
    unmount();
    show(4_960_000, 0);
    expect(
      screen.getByText(`You're over this month's budget by $4.96. ${ASKS}`),
    ).toBeInTheDocument();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("never shows a cost as nothing", () => {
    const { unmount } = show(2_380, 5_000_000);
    expect(screen.getByText("less than $0.01 of $5.00 used this month")).toBeInTheDocument();
    unmount();
    const zero = show(0, 5_000_000);
    expect(screen.getByText("$0.00 of $5.00 used this month")).toBeInTheDocument();
    zero.unmount();
    show(3_002_380, 3_000_000);
    expect(
      screen.getByText(`You're over this month's budget by less than $0.01. ${ASKS}`),
    ).toBeInTheDocument();
  });
});
