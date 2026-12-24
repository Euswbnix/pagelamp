import { describe, expect, it } from "vitest";
import { BLOCK_REASONS, MODEL_ERROR_KINDS } from "@/api/ai";
import { resources } from "@/i18n";

function keys(obj: Record<string, unknown>, prefix = ""): string[] {
  return Object.entries(obj).flatMap(([k, v]) =>
    v && typeof v === "object"
      ? keys(v as Record<string, unknown>, `${prefix}${k}.`)
      : [`${prefix}${k}`],
  );
}

function placeholders(text: string): string[] {
  return [...text.matchAll(/\{\{\s*(\w+)\s*\}\}/g)].map((m) => m[1] ?? "").sort();
}

function lookup(obj: Record<string, unknown>, path: string): unknown {
  return path.split(".").reduce<unknown>((o, k) => (o as Record<string, unknown>)?.[k], obj);
}

describe("translations", () => {
  const en = resources.en ?? {};
  const zh = resources["zh-CN"] ?? {};

  it("has the same namespaces in every language", () => {
    expect(Object.keys(zh).sort()).toEqual(Object.keys(en).sort());
  });

  for (const ns of Object.keys(en)) {
    it(`zh-CN/${ns}.json has exactly the keys of en/${ns}.json`, () => {
      expect(keys(zh[ns] ?? {}).sort()).toEqual(keys(en[ns] ?? {}).sort());
    });

    it(`zh-CN/${ns}.json uses the same {{placeholders}} as English`, () => {
      for (const key of keys(en[ns] ?? {})) {
        const e = lookup(en[ns] ?? {}, key);
        const z = lookup(zh[ns] ?? {}, key);
        if (typeof e === "string" && typeof z === "string") {
          expect({ key, vars: placeholders(z) }).toEqual({ key, vars: placeholders(e) });
        }
      }
    });
  }

  // Looked up by a key built at run time (useAiErrorText): a code without words would show the
  // general "AI service" error instead.
  it("says in every language why a model call was refused or failed", () => {
    for (const { ai } of [en, zh]) {
      for (const kind of MODEL_ERROR_KINDS) {
        expect(lookup(ai ?? {}, `modelError.${kind}`), kind).toBeTypeOf("string");
      }
      for (const reason of BLOCK_REASONS) {
        expect(lookup(ai ?? {}, `blocked.${reason}`), reason).toBeTypeOf("string");
      }
    }
  });

  // What OpenRouter says it charged counts, also for a model PageLamp has no price for.
  it("never says that a model without a price costs the budget nothing", () => {
    for (const { ai, weeklyNote } of [en, zh]) {
      for (const key of [
        "features.noPriceNote",
        "estimate.useUnpricedHint",
        "blocked.price_unknown_not_acknowledged",
      ]) {
        expect(lookup(ai ?? {}, key), key).toContain("OpenRouter");
      }
      expect(lookup(weeklyNote ?? {}, "settings.costUnpriced")).toContain("OpenRouter");
    }
  });

  // The check adds a margin that the amount shown beside it doesn't have.
  it("says that a run the budget holds back could go over it, not that it would", () => {
    for (const key of ["estimate.overBudget", "blocked.budget_reached"]) {
      expect(lookup(en.ai ?? {}, key), key).toContain("could go over");
      expect(lookup(zh.ai ?? {}, key), key).toContain("可能会超出");
    }
  });

  it("doesn't say who turned a course's AI access off: a folder sync can do it too", () => {
    for (const [locale, you] of [
      [en, /\byou\b/i],
      [zh, /你/],
    ] as const) {
      const ai = locale.ai as { blocked: Record<string, string> };
      expect(ai.blocked.course_ai_turned_off).not.toMatch(you);
    }
  });

  it("keeps the required policy wording verbatim", () => {
    const common = en.common as Record<string, unknown>;
    expect(common.canvasNotice).toBe(
      "Personal access tokens are for your own use only, and they expire — Canvas shows the maximum when you create one (often 30–90 days).",
    );
    expect((common.disclosure as Record<string, string>).full).toBe(
      "When you ask your AI app about a course, it reads that course's materials from {{product}} and sends them to your AI provider under your own account. {{product}} itself stores nothing remotely. It sends a course's materials to a cloud AI service only if you set one up, say that this is allowed for the course, and start the reading yourself. If you turn on the weekly note for Mondays, {{product}} also writes one by itself once on a Monday while it's running (when it starts, or within the hour if it's already running), unless you already wrote one that day, and never over your monthly budget. For it, {{product}} sends the titles and dates of your courses' materials and deadlines and how much of your study plan you've done, but no text from your materials, to the model you chose for weekly notes. You're responsible for following each course's AI policy — and you can turn sharing off for any course.",
    );
  });
});
