// Money in the AI screens: the facade stores and sends integer micro-USD (1 USD = 1 000 000),
// never floating-point dollars. Only formatting and parsing the budget field touch dollars.

import type { TFunction } from "i18next";
import type { BudgetStatus } from "@/api/ai";

export const MICRO_PER_USD = 1_000_000;
const MICRO_PER_CENT = 10_000;

function currency(locale: string) {
  return new Intl.NumberFormat(locale, {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
}

/** "$2.00" (en) / "US$2.00" (zh-CN), rounded to the nearest cent. */
export function formatUsd(micro: number, locale: string): string {
  return currency(locale).format(Math.round(micro / MICRO_PER_CENT) / 100);
}

/**
 * What was spent, as text: "less than $0.01" for an amount above zero but under a cent, as the
 * estimate says it. "$0.00" would read as a run that cost nothing.
 */
export function spentText(micro: number, locale: string, t: TFunction<"ai">): string {
  return micro > 0 && micro < MICRO_PER_CENT
    ? t("usage.lessThan", { amount: formatUsd(MICRO_PER_CENT, locale) })
    : formatUsd(micro, locale);
}

/** By how much this month's spend is over the budget, in micro-USD; 0 when it isn't. */
export function overBudgetBy({ monthly_micro_usd, spent_micro_usd }: BudgetStatus): number {
  return Math.max(0, spent_micro_usd - (monthly_micro_usd ?? spent_micro_usd));
}

/**
 * How to show an upper-bound estimate: under a cent it's "less than $0.01"; otherwise the bound
 * rounded UP to the cent, so the shown amount is never below the real bound.
 */
export function estimateAmount(
  micro: number,
  locale: string,
): { kind: "lessThan" | "upTo"; amount: string } {
  if (micro < MICRO_PER_CENT)
    return { kind: "lessThan", amount: formatUsd(MICRO_PER_CENT, locale) };
  const cents = Math.ceil(micro / MICRO_PER_CENT);
  return { kind: "upTo", amount: currency(locale).format(cents / 100) };
}

/** What an amount is typed with, plain or full-width, as Chinese input methods type it. */
const TYPED = /^[\d０-９.,．，$＄USＵＳ\s]*$/i;
/** "5"; "2.50" or "2,50", where the one separator before one or two digits is the decimal one. */
const PLAIN = /^(\d+)(?:[.,](\d{1,2}))?$/;
/** "1,000.50" or "1.000,50": groups of three, then the other separator. */
const GROUPED = /^([1-9]\d{0,2}(?:,\d{3})+)\.(\d{1,2})$|^([1-9]\d{0,2}(?:\.\d{3})+),(\d{1,2})$/;

/**
 * The budget field → micro-USD, or null for what isn't an amount, or could be two. The budget is
 * a safety net, so nothing is guessed: "1,250" and "1.250" are 1250 or 1.25, depending on who
 * writes them. NFKC makes full-width digits and signs plain, but others too ("5²" would be 52),
 * so those are refused first.
 */
export function parseUsd(text: string): number | null {
  if (!TYPED.test(text)) return null;
  const amount = text
    .normalize("NFKC")
    .trim()
    .replace(/^(US)?\$\s*/i, "");
  const plain = PLAIN.exec(amount);
  const grouped = plain ? null : GROUPED.exec(amount);
  const whole = plain?.[1] ?? grouped?.[1] ?? grouped?.[3];
  if (whole === undefined) return null;
  const cents = (plain?.[2] ?? grouped?.[2] ?? grouped?.[4] ?? "").padEnd(2, "0");
  const micro = Number(whole.replace(/[.,]/g, "")) * MICRO_PER_USD + Number(cents) * MICRO_PER_CENT;
  // Past this, a number is no longer exactly what was typed.
  return Number.isSafeInteger(micro) ? micro : null;
}

/** The budget field's text for a stored value: "5.00". */
export function usdInputValue(micro: number): string {
  return (Math.round(micro / MICRO_PER_CENT) / 100).toFixed(2);
}

/** 3 400 000 → "3.4M", 42 000 → "42K" (token counts). */
export function formatTokens(count: number, locale: string): string {
  return new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 }).format(
    count,
  );
}
