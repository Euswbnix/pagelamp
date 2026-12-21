import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { AI_FEATURES, type AiFeature } from "@/api/ai";
import type { CandidateReason } from "@/api/generated";
import en from "@/i18n/locales/en/ai.json";
import enCommon from "@/i18n/locales/en/common.json";
import enConnect from "@/i18n/locales/en/connect.json";
import enCourse from "@/i18n/locales/en/course.json";
import enProposals from "@/i18n/locales/en/proposals.json";
import enSettings from "@/i18n/locales/en/settings.json";
import enUpdates from "@/i18n/locales/en/updates.json";
import zh from "@/i18n/locales/zh-CN/ai.json";
import zhCommon from "@/i18n/locales/zh-CN/common.json";
import zhConnect from "@/i18n/locales/zh-CN/connect.json";
import zhCourse from "@/i18n/locales/zh-CN/course.json";
import zhProposals from "@/i18n/locales/zh-CN/proposals.json";
import zhSettings from "@/i18n/locales/zh-CN/settings.json";
import zhUpdates from "@/i18n/locales/zh-CN/updates.json";

// What the AI settings and the disclosure say is what this build does: one list of features
// (AI_FEATURES), the same as the facade's, named in the texts, and a wording version in Rust that
// moves with the disclosure's paragraphs.

// Vitest runs from apps/desktop (vite.config.ts).
const facadeSrc = join(process.cwd(), "../../crates/pagelamp-app/src");
const candidatesRs = join(process.cwd(), "../../crates/pagelamp-core/src/calendar/candidates.rs");
const buildersRs = join(process.cwd(), "../../crates/pagelamp-core/src/ai_gate/builders.rs");
const cliTexts = join(process.cwd(), "../pagelamp-cli/src/text.rs");
const TEXTS = { en, "zh-CN": zh };
const PROPOSALS = { en: enProposals, "zh-CN": zhProposals };
const COMMON = { en: enCommon, "zh-CN": zhCommon };
const COURSE = { en: enCourse, "zh-CN": zhCourse };
const CONNECT = { en: enConnect, "zh-CN": zhConnect };
const SETTINGS = { en: enSettings, "zh-CN": zhSettings };
const UPDATES = { en: enUpdates, "zh-CN": zhUpdates };

/** A Rust variant as serde names it: StudyPlan → study_plan. */
const snake = (variant: string) => variant.replace(/\B[A-Z]/g, "_$&").toLowerCase();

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

/**
 * How the note names each kind of material a syllabus reading sends, in full but for the last (a
 * Record, so a kind added in Rust fails to compile here until the note names it).
 */
const SOURCES: Record<CandidateReason, { en: RegExp; "zh-CN": RegExp }> = {
  syllabus: { en: /the syllabus,/, "zh-CN": /课程大纲、/ },
  linked_from_syllabus: { en: /files it links to/, "zh-CN": /大纲链接到的文件/ },
  // An outline is the syllabus by another name, and so is the one a course.toml names.
  title_outline: { en: /the syllabus,/, "zh-CN": /课程大纲、/ },
  named_in_course_toml: { en: /the syllabus,/, "zh-CN": /课程大纲、/ },
  title_schedule: { en: /the schedule/, "zh-CN": /课程安排/ },
  title_info: { en: /course information/, "zh-CN": /课程信息/ },
  front_page: { en: /the course home page/, "zh-CN": /课程主页/ },
  start_module: { en: /“Start here” modules/, "zh-CN": /“从这里开始”模块/ },
  announcement: { en: /up to four announcements/, "zh-CN": /最多四条公告/ },
  student_added: { en: /any you add/, "zh-CN": /你添加的资料/ },
  // Only those passages of them.
  dated_parts: {
    en: /plus passages with dates from other materials/,
    "zh-CN": /其他资料只发送带日期的段落/,
  },
};

/**
 * How the note names each part of the course structure sent with them (calendar_structure's
 * headings). The session's dates are the term's.
 */
const STRUCTURE: Record<string, { en: RegExp; "zh-CN": RegExp }> = {
  Course: { en: /the course's name/, "zh-CN": /课程名称/ },
  "LMS term": { en: /term dates/, "zh-CN": /学期日期/ },
  Session: { en: /term dates/, "zh-CN": /学期日期/ },
  Modules: { en: /titles, dates .* modules/, "zh-CN": /模块.*标题、日期/ },
  "Materials with week numbers": {
    en: /dates and week numbers of its .*materials/,
    "zh-CN": /资料.*标题、日期和周次/,
  },
  // The events that aren't an assignment, a quiz or an exam; what a calendar feed doesn't say is
  // one can be a deadline (the facade's course_calendar_api.rs pins both).
  "Class events": {
    en: /class events \(which can include some deadlines\)/,
    "zh-CN": /上课日程.*（上课日程中可能有一些截止日期）/,
  },
};

describe("the features this build has", () => {
  it("are the facade's list, and those it runs a model for", () => {
    const list = /^pub const AI_FEATURES: &\[AiFeature\] = &\[([^\]]*)\];/m.exec(
      readFileSync(join(facadeSrc, "ai/mod.rs"), "utf8"),
    )?.[1];
    const listed = [...(list ?? "").matchAll(/AiFeature::(\w+)/g)].map(([, name]) =>
      snake(name ?? ""),
    );
    // In the same order: the CLI's and the app's lists look alike.
    expect(listed).toEqual([...AI_FEATURES]);

    const run = new Set<string>();
    for (const file of readdirSync(facadeSrc, { recursive: true, encoding: "utf8" })) {
      if (!file.endsWith(".rs")) continue;
      const source = readFileSync(join(facadeSrc, file), "utf8");
      for (const [, name] of source.matchAll(
        /\bRunRequest \{[^}]*?\bfeature: AiFeature::(\w+),/g,
      )) {
        if (name) run.add(snake(name));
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
      "settings.privacy.aiProvider": SETTINGS[lang].privacy.aiProvider,
      "connect.howItWorks.local": CONNECT[lang].howItWorks.local,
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
      // The disclosure names every feature it covers, and what each sends; what says when course
      // text leaves this computer names each that sends it; an update waits for any to finish.
      const needed = [
        "disclosure.gai.body",
        "updates.availableAfterGeneration",
        "updates.heldGeneration",
        ...(SEND_TEXT.includes(feature)
          ? [
              "disclosure.sent.material_text",
              "settings.privacy.aiProvider",
              "connect.howItWorks.local",
            ]
          : []),
      ];
      expect({ feature, missing: needed.filter((key) => !named.includes(key)) }).toEqual({
        feature,
        missing: [],
      });
    }
  });

  it("are the ones the CLI's note says get material text, and no other", () => {
    // Its string's lines joined as Rust joins them.
    const rust = readFileSync(cliTexts, "utf8").replace(/\\\r?\n\s*/g, "");
    const line = /"( +• Your courses' names[^"]*)"/.exec(rust)?.[1] ?? "";
    expect(line).toMatch(/text of course materials/);
    const named = FEATURES.filter((feature) => NAMES[feature].test(line));
    expect(named).toEqual(FEATURES.filter((f) => AI_FEATURES.includes(f) && SEND_TEXT.includes(f)));
  });
});

describe("what the note says a syllabus reading sends", () => {
  it.each(["en", "zh-CN"] as const)("names every kind of material it takes (%s)", (lang) => {
    const rust = readFileSync(candidatesRs, "utf8");
    const body = /^pub enum CandidateReason \{([\s\S]*?)^\}/m.exec(rust)?.[1] ?? "";
    const variants = [...body.matchAll(/^ {4}(\w+),/gm)].map(([, name]) => snake(name ?? ""));
    expect(variants.sort()).toEqual(Object.keys(SOURCES).sort());
    // "up to four announcements"
    expect(/^pub const MAX_ANNOUNCEMENTS: usize = (\d+);/m.exec(rust)?.[1]).toBe("4");

    const text = TEXTS[lang].disclosure.sent.material_text;
    const unnamed = Object.entries(SOURCES).filter(([, name]) => !name[lang].test(text));
    expect(unnamed.map(([reason]) => reason)).toEqual([]);
  });

  it("says they go in full, and only dated passages of the others", () => {
    expect(en.disclosure.sent.material_text).toMatch(
      / in full as far as they fit, plus passages with dates from other materials\. /,
    );
    expect(zh.disclosure.sent.material_text).toMatch(
      /在篇幅允许的范围内全文发送；其他资料只发送带日期的段落。/,
    );
  });

  it.each(["en", "zh-CN"] as const)("names every part of the structure (%s)", (lang) => {
    const rust = readFileSync(buildersRs, "utf8");
    const body = /^fn calendar_structure\(([\s\S]*?)^\}/m.exec(rust)?.[1] ?? "";
    // Its headings: "Course: …", "LMS term: …", "Modules:", …
    const headings = [...body.matchAll(/"([A-Z][A-Za-z ]+?)(?: \{\})?:/g)].map(([, name]) => name);
    expect(headings.sort()).toEqual(Object.keys(STRUCTURE).sort());
    const text = TEXTS[lang].disclosure.sent.structure;
    const unnamed = Object.entries(STRUCTURE).filter(([, name]) => !name[lang].test(text));
    expect(unnamed.map(([heading]) => heading)).toEqual([]);
  });

  it("says what stops it for every model, and what one in the cloud waits for", () => {
    // The gate (ai_gate's calendar_context): the course's policy and AI access, for every model;
    // any answer but "allowed", for one in the cloud (D37).
    const sent = { en: en.disclosure.sent, zh: zh.disclosure.sent };
    expect(sent.en.material_text).toMatch(
      / Never from a course marked “No AI” or with AI access turned off\.$/,
    );
    expect(sent.zh.material_text).toMatch(
      /。标为“禁止使用 AI”或已关闭 AI 读取资料的课程，绝不会发送。$/,
    );
    expect(sent.en.materialTextCloud).toBe(
      "The text of a course's materials is sent only if you answered “Yes, it's allowed” for the " +
        "course. Before you answer, or if you aren't sure, none of it is sent.",
    );
    expect(sent.zh.materialTextCloud).toBe(
      "只有你回答“可以”的课程，才会发送资料中的文字。在你回答之前，或者你回答了“不确定”，都不会发送。",
    );
    // What every note says, a model's on this computer too, speaks of no cloud service.
    for (const { structure, material_text, onDevice } of Object.values(sent)) {
      expect(`${structure} ${material_text} ${onDevice}`).not.toMatch(/cloud|云端/i);
    }
  });
});

describe("the sharing question", () => {
  it("is named by the same words wherever a text refers to its answers", () => {
    // The texts quote the answers: a choice worded anew has to be quoted anew.
    expect(en.sharing.option).toEqual({
      allowed: "Yes, it's allowed",
      not_sure: "Not sure",
      not_allowed: "No, it's not allowed",
    });
    expect(zh.sharing.option).toEqual({
      allowed: "可以",
      not_sure: "不确定",
      not_allowed: "不可以",
    });
    for (const { sharing, disclosure } of Object.values(TEXTS)) {
      const { option, optionHint, unanswered, ask } = sharing;
      const { materialTextCloud, cloudViaLocal, cloudModels } = disclosure.sent;
      for (const text of [
        optionHint.not_sure,
        unanswered,
        materialTextCloud,
        cloudViaLocal,
        cloudModels,
      ]) {
        expect(text).toContain(`“${option.allowed}”`);
      }
      expect(ask.first.material_sharing_not_sure).toContain(`“${option.not_sure}”`);
    }
  });

  it.each(["en", "zh-CN"] as const)(
    "promises no local model where the course's own rules stop every model (%s)",
    (l) => {
      const { optionHint, optionHintOff, off } = TEXTS[l].sharing;
      // The same words but for what doesn't hold then.
      for (const answer of ["not_sure", "not_allowed"] as const) {
        expect(optionHint[answer].startsWith(optionHintOff[answer])).toBe(true);
        expect(optionHint[answer]).toMatch(/on this computer|这台电脑上/);
        expect(optionHintOff[answer]).not.toMatch(/on this computer|这台电脑上/);
      }
      // Why, by the name that has on the tab.
      for (const why of [off, off.reason]) {
        expect(why.withheld_by_policy).toContain(`“${COMMON[l].policy.prohibited}”`);
        expect(why.turned_off).toContain(`“${COURSE[l].aiAccess.label}”`);
      }
    },
  );

  it.each(["en", "zh-CN"] as const)("comes first in every text: none says it follows (%s)", (l) => {
    const all = JSON.stringify([TEXTS[l], SETTINGS[l], CONNECT[l], PROPOSALS[l]]);
    expect(all).not.toMatch(/remind|still sends|提醒|仍会发送/i);
  });

  it.each(["en", "zh-CN"] as const)(
    "speaks for the models PageLamp runs itself, not for the student's own AI app (%s)",
    (l) => {
      const { hint, ask } = TEXTS[l].sharing;
      const { label } = COURSE[l].aiAccess;
      for (const text of [hint, ask.scope]) {
        expect(text).toMatch(
          /cloud model(s)? \{\{product\}\} runs itself|\{\{product\}\} 自己运行的/,
        );
        expect(text).toMatch(/your own AI app|你自己的 AI 应用/i);
      }
      // The switch that does decide about that app, by the name it has on the tab.
      expect(hint).toContain(`“${label}”`);
      expect(ask.scope).toContain(`“${COURSE[l].tabs.policy}”`);
    },
  );

  it.each(["en", "zh-CN"] as const)(
    "says who sends nothing, never that nothing is sent (%s)",
    (l) => {
      const { batch, sources } = PROPOSALS[l];
      const { settings, sharing, blocked } = TEXTS[l];
      const texts = JSON.stringify([settings.description, sharing, blocked, batch, sources]);
      expect(texts).not.toMatch(/nothing (is|was) sent|\bnot sent\b|weren't read|not read \(/i);
      expect(texts).not.toMatch(/没有发送|没有读取|不会有任何内容/);
      // In Chinese the subject is easily left out.
      for (const [sentence] of texts.matchAll(/[^。"]*不会[^。"]*(发送|发给|发送给)[^。"]*/g)) {
        expect(sentence).toMatch(/\{\{product\}\}|它/);
      }
    },
  );

  it.each(["en", "zh-CN"] as const)("claims no knowledge of the rules, and no law (%s)", (l) => {
    const { ask } = TEXTS[l].sharing;
    expect(ask.rules).toMatch(/can't give legal advice|不提供法律意见/);
    expect(ask.rules).toMatch(/your instructor and your university|任课老师和学校/);
    // Who decides, not what PageLamp thinks: nothing tells the student which answer to give.
    expect(JSON.stringify(ask)).not.toMatch(
      /recommend|usually|most (courses|students)|建议|通常|一般/,
    );
  });
});

describe("what the AI settings promise", () => {
  it.each(["en", "zh-CN"] as const)(
    "is about course data: a key is checked with its provider before the note is read (%s)",
    (l) => {
      const { settings, addKey } = TEXTS[l];
      expect(addKey.keyHint).toMatch(/free call to the provider|向服务商发一个免费请求/);
      expect(settings.description).toMatch(
        /sends no course data to an AI service until|不会把任何课程内容发给 AI 服务/,
      );
    },
  );

  it.each(["en", "zh-CN"] as const)(
    "names the copy from before the last update among what “Remove all” deletes (%s)",
    (l) => {
      const { hint, body, bodyCodex } = TEXTS[l].removeAll;
      for (const text of [hint, body, bodyCodex]) {
        expect(text).toMatch(/copy of your data .*if there is one|如果有.*备份|备份（如果有）/);
      }
      for (const text of [body, bodyCodex]) {
        expect(text).toMatch(/can't go back to the earlier version|不能再用它退回更新前的版本/);
      }
    },
  );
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
    // old ones is asked again), then both values here. One exception: no release has carried
    // version 3 yet (v0.3.0-alpha.1 has 1), so nobody has accepted its paragraphs and they may
    // still change under it. From the first release with 3 on, every change raises it.
    expect({ version, sha256 }).toEqual({
      version: 3,
      sha256: "3503341395b23fa2f89ab9b18e6fce7f05e49c4e46ee9291dff928630b148565",
    });
  });

  it("says the note changed when it did, not what the service receives", () => {
    // A new wording version asks again although the same is sent as before.
    expect(en.backend.problem.disclosure_changed).toBe(
      "The note about this service has changed since you last read it.",
    );
    expect(zh.backend.problem.disclosure_changed).toBe(
      "自你上次查看以来，关于这个服务的说明有了变化。",
    );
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
        / It gets the text of a course's materials only if you answered “Yes, it's allowed” for the course\.$/,
      );
    }
    for (const text of [zh.disclosure.sent.cloudViaLocal, zh.disclosure.sent.cloudModels]) {
      expect(text).toMatch(/。只有你回答“可以”的课程，它才会收到资料的正文。$/);
    }
  });
});
