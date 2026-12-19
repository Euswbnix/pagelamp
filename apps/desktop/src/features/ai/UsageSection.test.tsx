import { screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { createMockApi } from "@/api/mock";
import i18n from "@/i18n";
import { useUiStore } from "@/stores/ui";
import { renderRoute } from "@/test/render";
import { recentMonths } from "./UsageSection";

function monthName(monthsAgo: number) {
  const now = new Date();
  return new Intl.DateTimeFormat("en", { year: "numeric", month: "long" }).format(
    new Date(now.getFullYear(), now.getMonth() - monthsAgo, 1),
  );
}

async function usageSection(name = "AI usage") {
  const heading = await screen.findByRole("heading", { level: 2, name });
  const region = heading.closest("section");
  if (!region) throw new Error("no AI usage section");
  return region;
}

describe("Settings → AI usage", () => {
  it("lists this month's runs, tokens and cost, with the budget", async () => {
    renderRoute("/settings", { scenario: "ai-key" });
    const section = await usageSection();
    const table = await within(section).findByRole("table", {
      name: `AI usage in ${monthName(0)}`,
    });
    const readings = within(table).getByRole("row", { name: /gpt-6-luna/ });
    expect(within(readings).getByText("Reading course calendars")).toBeInTheDocument();
    expect(within(readings).getByText("6")).toBeInTheDocument();
    expect(within(readings).getByText("85.2K in, 14.4K out")).toBeInTheDocument();
    expect(within(readings).getByText("$0.40")).toBeInTheDocument();
    // An estimated cost is marked, and so is the total that includes it.
    expect(within(table).getByRole("row", { name: /gpt-5\.4-mini/ })).toHaveTextContent("≈ $1.60");
    expect(within(table).getByRole("row", { name: /Total/ })).toHaveTextContent("≈ $2.00");
    expect(await within(section).findByText("$2.00 of $5.00 used this month")).toBeInTheDocument();
  });

  it("shows an earlier month", async () => {
    const { user } = renderRoute("/settings", { scenario: "ai-key" });
    const section = await usageSection();
    await user.click(within(section).getByRole("combobox", { name: "Month" }));
    await user.click(await screen.findByRole("option", { name: monthName(1) }));
    const table = await within(section).findByRole("table", {
      name: `AI usage in ${monthName(1)}`,
    });
    expect(within(table).getByRole("row", { name: /Total/ })).toHaveTextContent("$3.10");
    expect(within(section).queryByText(/used this month/)).toBeNull();
  });

  it("counts local runs as free and unpriced ones in tokens only", async () => {
    renderRoute("/settings", { scenario: "ai-local" });
    const section = await usageSection();
    const table = await within(section).findByRole("table");
    expect(within(table).getByRole("row", { name: /qwen3\.5:9b/ })).toHaveTextContent("Free");
    expect(within(table).getByRole("row", { name: /gpt-oss:120b-cloud/ })).toHaveTextContent(
      "No price",
    );
  });

  it("shows a cost under a cent as one, in the row, the total and the budget", async () => {
    renderRoute("/settings", { scenario: "proposals" });
    const section = await usageSection();
    const table = await within(section).findByRole("table");
    expect(within(table).getByRole("row", { name: /gpt-6-luna/ })).toHaveTextContent(
      "less than $0.01",
    );
    expect(within(table).getByRole("row", { name: /Total/ })).toHaveTextContent("less than $0.01");
    expect(
      await within(section).findByText("less than $0.01 of $5.00 used this month"),
    ).toBeInTheDocument();
    expect(within(section).queryByText(/\$0\.00/)).toBeNull();
  });

  it("shows it in Chinese too", async () => {
    useUiStore.setState({ locale: "zh-CN" });
    await i18n.changeLanguage("zh-CN");
    renderRoute("/settings", { scenario: "proposals" });
    const section = await usageSection("AI 用量");
    const table = await within(section).findByRole("table");
    expect(within(table).getByRole("row", { name: /gpt-6-luna/ })).toHaveTextContent(
      "不到 US$0.01",
    );
    expect(
      await within(section).findByText("本月已用 不到 US$0.01，预算 US$5.00"),
    ).toBeInTheDocument();
  });

  it.each(["demo", "ai-local"] as const)(
    "shows no budget where there is none to set and nothing was spent (%s)",
    async (scenario) => {
      const { queryClient } = renderRoute("/settings", { scenario });
      const section = await usageSection();
      // What this month had is shown, and so is what is set up.
      await within(section).findByText(/No AI runs in|Total/);
      await waitFor(() => expect(queryClient.isFetching()).toBe(0));
      expect(within(section).queryByText(/used this month/)).toBeNull();
    },
  );

  it("still shows the budget once the API key is gone, if something was spent", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "ai-key" });
    await api.removeModelProvider("openai");
    renderRoute("/settings", { api });
    const section = await usageSection();
    expect(await within(section).findByText("$2.00 of $5.00 used this month")).toBeInTheDocument();
  });

  it("says by how much this month is over the budget", async () => {
    const api = createMockApi({ latencyMs: 0, scenario: "ai-budget" });
    await api.setMonthlyBudget(3_000_000);
    renderRoute("/settings", { api });
    const section = await usageSection();
    expect(
      await within(section).findByText(/^You're over this month's budget by \$1\.96\. /),
    ).toBeInTheDocument();
  });

  it("says when a month has no runs", async () => {
    renderRoute("/settings");
    const section = await usageSection();
    expect(await within(section).findByText(`No AI runs in ${monthName(0)}.`)).toBeInTheDocument();
  });

  it("offers the 13 months the ledger keeps", () => {
    const months = recentMonths("2026-01-15");
    expect(months).toHaveLength(13);
    expect(months.slice(0, 2)).toEqual(["2026-01-01", "2025-12-01"]);
    expect(months.at(-1)).toBe("2025-01-01");
  });
});
