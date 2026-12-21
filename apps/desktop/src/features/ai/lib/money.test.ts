import { describe, expect, it } from "vitest";
import {
  estimateAmount,
  formatTokens,
  formatUsd,
  overBudgetBy,
  parseUsd,
  usdInputValue,
} from "./money";

describe("money", () => {
  it("formats micro-USD as dollars", () => {
    expect(formatUsd(2_000_000, "en")).toBe("$2.00");
    expect(formatUsd(4_960_000, "en")).toBe("$4.96");
    expect(formatUsd(0, "en")).toBe("$0.00");
    expect(formatUsd(2_000_000, "zh-CN")).toBe("US$2.00");
  });

  it("never shows an estimate below its upper bound", () => {
    expect(estimateAmount(69_750, "en")).toEqual({ kind: "upTo", amount: "$0.07" });
    expect(estimateAmount(60_001, "en")).toEqual({ kind: "upTo", amount: "$0.07" });
    expect(estimateAmount(9_999, "en")).toEqual({ kind: "lessThan", amount: "$0.01" });
  });

  it("parses the budget field exactly, without floating point", () => {
    expect(parseUsd("5")).toBe(5_000_000);
    expect(parseUsd(" 2.50 ")).toBe(2_500_000);
    expect(parseUsd("$3.1")).toBe(3_100_000);
    expect(parseUsd("0.29")).toBe(290_000);
    expect(usdInputValue(5_000_000)).toBe("5.00");
  });

  // In micro-USD.
  it.each([
    // One separator before one or two digits is the decimal one, whichever it is.
    ["2,50", 2_500_000],
    ["2.50", 2_500_000],
    ["2,5", 2_500_000],
    ["1250,75", 1_250_750_000],
    ["1250", 1_250_000_000],
    ["0", 0],
    // Both kinds, in groups of three: only one way to read it.
    ["1,000.50", 1_000_500_000],
    ["1.000,50", 1_000_500_000],
    ["1,234,567.89", 1_234_567_890_000],
    ["1.234.567,8", 1_234_567_800_000],
    // Full-width, as a Chinese input method types them.
    ["２，５０", 2_500_000],
    ["２．５０", 2_500_000],
    ["　５　", 5_000_000],
    ["＄５", 5_000_000],
    ["US$2,50", 2_500_000],
    ["us$ 5", 5_000_000],
  ])("reads %s as one amount", (text, micro) => {
    expect(parseUsd(text)).toBe(micro);
  });

  it.each([
    // 1250 or 1.25, depending on who writes it.
    "1,250",
    "1.250",
    "1,000",
    "0.250",
    "１，２５０",
    // Groups that aren't groups, or no decimals to tell the separators apart.
    "1,00,0",
    "2,5,0",
    "1,000,000",
    "1.000.000",
    "1,0000.50",
    "1234,567.89",
    "1,000.5.0",
    "1,000,50",
    "0,001.50",
    "1 250",
    "1 250,50",
    // More than cents, or not an amount.
    "2.505",
    "1,000.505",
    "5.",
    ".50",
    ",50",
    "2。50",
    "-1",
    "$-5",
    "+5",
    "5e3",
    "5 USD",
    "5$",
    "$$5",
    "abc",
    "五",
    // Digits that only look like part of an amount: 52, 25, 12, 5.25, 1.50 once made plain.
    "5²",
    "²5",
    "①②",
    "5.₂5",
    "⒈50",
    "𝟓",
    "",
    " ",
    "$",
    // Beyond what a number holds exactly.
    "99999999999999999999",
  ])("refuses %j rather than guess", (text) => {
    expect(parseUsd(text)).toBeNull();
  });

  it("says by how much the month is over its budget, also one of 0", () => {
    const over = (spent_micro_usd: number, monthly_micro_usd: number | null) =>
      overBudgetBy({ spent_micro_usd, monthly_micro_usd, warn_at_percent: 80 });
    expect(over(4_960_000, 3_000_000)).toBe(1_960_000);
    expect(over(4_960_000, 0)).toBe(4_960_000);
    expect(over(3_000_000, 3_000_000)).toBe(0);
    expect(over(1, 3_000_000)).toBe(0);
    expect(over(4_960_000, null)).toBe(0);
  });

  it("shortens token counts", () => {
    expect(formatTokens(3_400_000, "en")).toBe("3.4M");
    expect(formatTokens(42_000, "en")).toBe("42K");
  });
});
