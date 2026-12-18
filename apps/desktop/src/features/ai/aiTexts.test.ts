import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { AI_FEATURES, type AiFeature } from "@/api/ai";
import en from "@/i18n/locales/en/ai.json";
import enUpdates from "@/i18n/locales/en/updates.json";
import zh from "@/i18n/locales/zh-CN/ai.json";
import zhUpdates from "@/i18n/locales/zh-CN/updates.json";

// What the AI settings and the disclosure say is what this build does: one list of features
// (AI_FEATURES), the same as the facade's, named in the texts, and a wording version in Rust that
// moves with the disclosure's paragraphs.

// Vitest runs from apps/desktop (vite.config.ts).
const facadeSrc = join(process.cwd(), "../../crates/pagelamp-app/src");
const cliTexts = join(process.cwd(), "../pagelamp-cli/src/text.rs");
const TEXTS = { en, "zh-CN": zh };
const UPDATES = { en: enUpdates, "zh-CN": zhUpdates };

/** How a text names each feature (a Record, so a feature added in Rust fails to compile here). */
const NAMES: Record<AiFeature, RegExp> = {
  study_plan: /study plans?|\bplans\b|计划/i,
  weekly_explanation: /explanations?|讲解/i,
  weekly_note: /weekly notes?|plans and notes|小结|周记/i,
  course_calendar: /syllab(us|i)|course calendars?|课程大纲/i,
};
const FEATURES = Object.keys(NAMES) as AiFeature[];
/** The features that send the text of course materials (the others, their structure only). */
const SEND_TEXT: readonly AiFeature[] = ["weekly_explanation", "course_calendar"];

describe("the features this build has", () => {
  it("are those the facade runs a model for", () => {
    const run = new Set<string>();
    for (const file of readdirSync(facadeSrc, { recursive: true, encoding: "utf8" })) {
      if (!file.endsWith(".rs")) continue;
      const source = readFileSync(join(facadeSrc, file), "utf8");
      for (const [, name] of source.matchAll(
        /\bRunRequest \{[^}]*?\bfeature: AiFeature::(\w+),/g,
      )) {
        // StudyPlan → study_plan, as serde names it.
        if (name) run.add(name.replace(/\B[A-Z]/g, "_$&").toLowerCase());
      }
    }
    expect([...AI_FEATURES].sort()).toEqual([...run].sort());
  });

  it.each(["en", "zh-CN"] as const)("are the ones the app's texts name, no other (%s)", (lang) => {
    const ai = TEXTS[lang];
    const { install } = UPDATES[lang];
    const texts = {
      "settings.description": ai.settings.description,
      "features.hint": ai.features.hint,
      "disclosure.gai.body": ai.disclosure.gai.body,
      "disclosure.sent.material_text": ai.disclosure.sent.material_text,
      "updates.availableAfterGeneration": install.availableAfterGeneration,
      "updates.heldGeneration": install.heldGeneration,
    };
    for (const feature of FEATURES) {
      const named = Object.entries(texts)
        .filter(([, text]) => NAMES[feature].test(text))
        .map(([key]) => key);
      if (!AI_FEATURES.includes(feature)) {
        expect({ feature, named }).toEqual({ feature, named: [] });
        continue;
      }
      // The disclosure names every feature it covers, and what each sends; an update waits for
      // any of them to finish.
      const needed = [
        "disclosure.gai.body",
        "updates.availableAfterGeneration",
        "updates.heldGeneration",
        ...(SEND_TEXT.includes(feature) ? ["disclosure.sent.material_text"] : []),
      ];
      expect({ feature, missing: needed.filter((key) => !named.includes(key)) }).toEqual({
        feature,
        missing: [],
      });
    }
  });

  it("are the ones the CLI's note says get material text, and no other", () => {
    const rust = readFileSync(cliTexts, "utf8");
    const line = /"( +• Your courses' titles[^"]*)"/.exec(rust)?.[1] ?? "";
    expect(line).toMatch(/text of course materials/);
    const named = FEATURES.filter((feature) => NAMES[feature].test(line));
    expect(named).toEqual(FEATURES.filter((f) => AI_FEATURES.includes(f) && SEND_TEXT.includes(f)));
  });
});

describe("the disclosure's wording", () => {
  it("asks again when it changes: DISCLOSURE_WORDING_VERSION moves with the paragraphs", () => {
    const rust = readFileSync(join(facadeSrc, "ai/mod.rs"), "utf8");
    const version = Number(/^const DISCLOSURE_WORDING_VERSION: u32 = (\d+);/m.exec(rust)?.[1]);
    // Its sections; the single strings beside them are titles and buttons.
    const paragraphs = Object.values(TEXTS).map(({ disclosure }) =>
      Object.entries(disclosure).filter(([, section]) => typeof section === "object"),
    );
    const sha256 = createHash("sha256").update(JSON.stringify(paragraphs)).digest("hex");
    // Failing here: the paragraphs changed. Raise the version in Rust (so whoever accepted the
    // old ones is asked again), then both values here.
    expect({ version, sha256 }).toEqual({
      version: 2,
      sha256: "1a6270e993c570edfe29ee7191c139692a47610aacb44786f740f4dad56fa7e2",
    });
  });

  it("promises only that a not-allowed course's material text stays here", () => {
    expect(en.sharing.optionHint.not_allowed).toMatch(
      /^{{product}} never sends the text of this course's materials to a cloud service\. /,
    );
    expect(zh.sharing.optionHint.not_allowed).toMatch(
      /^{{product}} 绝不会把这门课资料的正文发给云端服务。/,
    );
    const { cloudViaLocal, cloudModels } = en.disclosure.sent;
    for (const text of [cloudViaLocal, cloudModels]) {
      expect(text).toMatch(
        / The text of the materials of courses you answered “No, it's not allowed” for is never sent to it\.$/,
      );
    }
    for (const text of [zh.disclosure.sent.cloudViaLocal, zh.disclosure.sent.cloudModels]) {
      expect(text).toMatch(/。你回答“不可以”的课程，其资料的正文永远不会发给它。$/);
    }
  });
});
