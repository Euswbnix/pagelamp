import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { AI_FEATURES, type AiFeature } from "@/api/ai";
import type { CandidateReason } from "@/api/generated";
import en from "@/i18n/locales/en/ai.json";
import enConnect from "@/i18n/locales/en/connect.json";
import enSettings from "@/i18n/locales/en/settings.json";
import enUpdates from "@/i18n/locales/en/updates.json";
import zh from "@/i18n/locales/zh-CN/ai.json";
import zhConnect from "@/i18n/locales/zh-CN/connect.json";
import zhSettings from "@/i18n/locales/zh-CN/settings.json";
import zhUpdates from "@/i18n/locales/zh-CN/updates.json";

// What the AI settings and the disclosure say is what this build does: one list of features
// (AI_FEATURES), the same as the facade's, named in the texts, and a wording version in Rust that
// moves with the disclosure's paragraphs.

// Vitest runs from apps/desktop (vite.config.ts).
const facadeSrc = join(process.cwd(), "../../crates/pagelamp-app/src");
const candidatesRs = join(process.cwd(), "../../crates/pagelamp-core/src/calendar/candidates.rs");
const buildersRs = join(process.cwd(), "../../crates/pagelamp-core/src/ai_gate/builders.rs");
const viewsRs = join(process.cwd(), "../../crates/pagelamp-core/src/views.rs");
const cliTexts = join(process.cwd(), "../pagelamp-cli/src/text.rs");
const TEXTS = { en, "zh-CN": zh };
const CONNECT = { en: enConnect, "zh-CN": zhConnect };
const SETTINGS = { en: enSettings, "zh-CN": zhSettings };
const UPDATES = { en: enUpdates, "zh-CN": zhUpdates };

/** A Rust variant as serde names it: StudyPlan → study_plan. */
const snake = (variant: string) => variant.replace(/\B[A-Z]/g, "_$&").toLowerCase();

/** How a text names each feature (a Record, so a feature added in Rust fails to compile here). */
const NAMES: Record<AiFeature, RegExp> = {
  study_plan: /study plans?|\bplans\b|计划/i,
  weekly_explanation: /explanations?|explain|讲解/i,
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
  announcement: { en: /up to two announcements/, "zh-CN": /最多两条公告/ },
  student_added: { en: /any you add/, "zh-CN": /你添加的资料/ },
  // Only those passages of them.
  dated_parts: {
    en: /plus passages with dates from other materials/,
    "zh-CN": /其他资料只发送带日期的段落/,
  },
};

/**
 * How the note names each part of the course structure sent with them (calendar_structure's
 * headings). The session's dates are the term's, and what a calendar feed doesn't say is an
 * assignment, a quiz or an exam goes as a class event (the facade's course_calendar_api.rs).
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
  "Class events": { en: /titles, dates .* class events/, "zh-CN": /上课日程.*标题、日期/ },
};

/** How the note names each line a study plan, a weekly note and an explanation start with. */
const LINES: Record<string, { en: RegExp; "zh-CN": RegExp }> = {
  Course: { en: /the course's name/, "zh-CN": /课程名称/ },
  "AI may read its materials": {
    en: /whether AI may read its materials/,
    "zh-CN": /AI 能否读取它的资料/,
  },
  "Current week": { en: /current week/, "zh-CN": /当前周次/ },
  Week: { en: /current week/, "zh-CN": /当前周次/ },
  "Week materials": { en: /titles, dates .* materials/, "zh-CN": /资料.*标题、日期/ },
  "Recent materials": { en: /titles, dates .* materials/, "zh-CN": /资料.*标题、日期/ },
  "Deadlines in the next days": {
    en: /titles, dates .* and deadlines/,
    "zh-CN": /截止日期的标题、日期/,
  },
  Lifecycle: { en: /whether it is in classes/, "zh-CN": /课程正在上课/ },
  Phase: { en: /in classes, a break or exams/, "zh-CN": /正在上课、放假还是考试/ },
  "Study plan progress": {
    en: /a weekly note also sends how much of your study plan you've done/,
    "zh-CN": /每周小结还会发送学习计划完成了多少/,
  },
  Today: { en: /what it has for today/, "zh-CN": /今天的计划项/ },
  "The plan": { en: /the days it covers/, "zh-CN": /要计划的日期/ },
  "Study time": { en: /your study hours/, "zh-CN": /学习时间/ },
  "Days off": { en: /days off/, "zh-CN": /休息日/ },
};

/** Lines that tell the model about the calendar or about what is sent, nothing of the student's. */
const NOTHING_NEW = [
  "This week",
  "The next days",
  "Only the first part of these materials is given, the rest was too long",
];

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
      // The disclosure names every feature it covers, and each that sends the text of materials;
      // what says when something leaves this computer names them all, and so does what says when
      // an update can be installed.
      const needed = [
        "disclosure.gai.body",
        "settings.privacy.aiProvider",
        "connect.howItWorks.local",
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
    // Its string's lines joined as Rust joins them.
    const rust = readFileSync(cliTexts, "utf8").replace(/\\\r?\n\s*/g, "");
    const line = /"( +• Your courses' names[^"]*)"/.exec(rust)?.[1] ?? "";
    expect(line).toMatch(/text of course materials/);
    const named = FEATURES.filter((feature) => NAMES[feature].test(line));
    expect(named).toEqual(FEATURES.filter((f) => AI_FEATURES.includes(f) && SEND_TEXT.includes(f)));
  });
});

describe("what the note says is sent", () => {
  it.each(["en", "zh-CN"] as const)("names every kind of material it takes (%s)", (lang) => {
    const rust = readFileSync(candidatesRs, "utf8");
    const body = /^pub enum CandidateReason \{([\s\S]*?)^\}/m.exec(rust)?.[1] ?? "";
    const variants = [...body.matchAll(/^ {4}(\w+),/gm)].map(([, name]) => snake(name ?? ""));
    expect(variants.sort()).toEqual(Object.keys(SOURCES).sort());
    // "up to two announcements"
    expect(/^pub const MAX_ANNOUNCEMENTS: usize = (\d+);/m.exec(rust)?.[1]).toBe("2");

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

  it.each(["en", "zh-CN"] as const)(
    "names every part of a syllabus reading's structure (%s)",
    (lang) => {
      const rust = readFileSync(buildersRs, "utf8");
      const body = /^fn calendar_structure\(([\s\S]*?)^\}/m.exec(rust)?.[1] ?? "";
      // Its headings: "Course: …", "LMS term: …", "Modules:", …
      const headings = [...body.matchAll(/"([A-Z][A-Za-z ]+?)(?: \{\})?:/g)].map(
        ([, name]) => name,
      );
      expect(headings.sort()).toEqual(Object.keys(STRUCTURE).sort());
      const text = TEXTS[lang].disclosure.sent.structure;
      const unnamed = Object.entries(STRUCTURE).filter(([, name]) => !name[lang].test(text));
      expect(unnamed.map(([heading]) => heading)).toEqual([]);
    },
  );

  it.each(["en", "zh-CN"] as const)("names what plans, notes and explanations add (%s)", (lang) => {
    const rust = readFileSync(buildersRs, "utf8");
    const built = new Set<string>();
    for (const name of [
      "plan_facts",
      "plan_context",
      "note_facts",
      "note_context",
      "week_context_including",
      "course_structure",
      "list_deadlines",
      "list_materials",
    ]) {
      const body = new RegExp(`^(?:pub )?fn ${name}\\(([\\s\\S]*?)^\\}`, "m")
        .exec(rust)?.[1]
        ?.replace(/\/\/.*/g, "");
      expect(body, name).toBeDefined();
      // The lines its strings write that start with a capital: "Week {n} materials" → "Week
      // materials", "Course: {}" → "Course".
      for (const [, string] of (body ?? "").matchAll(/"((?:[^"\\]|\\.)*)"/g)) {
        for (const line of (string ?? "").split("\\n")) {
          const start = line.split(":")[0]?.replace(/ ?\{\w*\}/g, "") ?? "";
          if (/^[A-Z]/.test(start)) built.add(start);
        }
      }
    }
    expect([...built].sort()).toEqual([...Object.keys(LINES), ...NOTHING_NEW].sort());

    const { structure, material_text } = TEXTS[lang].disclosure.sent;
    const unnamed = Object.entries(LINES).filter(([, name]) => !name[lang].test(structure));
    expect(unnamed.map(([line]) => line)).toEqual([]);
    // Plans and notes: the ids beside the titles, and courses no AI may read; a plan's own words.
    expect(rust).toContain("[course_id: {}]");
    const plansAndNotes = {
      en: /including those marked “No AI” or with AI access turned off, and sends {{product}}'s ids for courses and materials, which include your Canvas site's address or your folder and file names\. A study plan also sends the days it covers, your study hours and days off, and what you ask it to focus on;/,
      "zh-CN":
        /包括标为“禁止使用 AI”或已关闭 AI 读取资料的课程，并会发送 {{product}} 给课程和资料的编号，其中含有你的 Canvas 网站地址，或你的文件夹和文件的名称。学习计划还会发送要计划的日期、学习时间、休息日，以及你填写的想重点准备的内容；/,
    };
    expect(structure).toMatch(plansAndNotes[lang]);
    // An explanation: one week, or the last days when the weeks aren't known; graded work only
    // when included.
    expect(/^pub const RECENT_DAYS: u32 = (\d+);/m.exec(readFileSync(viewsRs, "utf8"))?.[1]).toBe(
      "14",
    );
    const explanation = {
      en: /For an explanation: the week's materials \(those of the last 14 days, .*\), as far as they fit; those whose titles look like graded work only if you include them\./,
      "zh-CN":
        /讲解：发送那一周的资料（.*最近 14 天的资料），以篇幅允许为限；标题看起来像评分作业的资料，只有你选择包含时才发送。/,
    };
    expect(material_text).toMatch(explanation[lang]);
  });

  it("says what stops it for every model, and for one in the cloud, where no answer doesn't", () => {
    // The gate (ai_gate's calendar_context): the course's policy and AI access, for every model;
    // "not allowed", for one in the cloud. Anything else is sent, with one reminder (D37).
    const sent = { en: en.disclosure.sent, zh: zh.disclosure.sent };
    expect(sent.en.material_text).toMatch(
      / Never from a course marked “No AI” or with AI access turned off\.$/,
    );
    expect(sent.zh.material_text).toMatch(
      /。标为“禁止使用 AI”或已关闭 AI 读取资料的课程，绝不会发送。$/,
    );
    expect(sent.en.materialTextCloud).toBe(
      "The text of a course's materials isn't sent if you answered “No, it's not allowed” for the " +
        "course. If you haven't answered, or aren't sure, it is sent, and {{product}} then reminds " +
        "you, once per course, to check.",
    );
    expect(sent.zh.materialTextCloud).toBe(
      "你回答“不可以”的课程，不会发送资料中的文字。如果你还没有回答，或回答了“不确定”，则会发送，" +
        "之后 {{product}} 会提醒你确认，每门课只提醒一次。",
    );
    // What every note says, a model's on this computer too, speaks of no cloud service and no
    // reminder.
    for (const { structure, material_text, onDevice } of Object.values(sent)) {
      expect(`${structure} ${material_text} ${onDevice}`).not.toMatch(/cloud|remind|云端|提醒/i);
    }
    // The same words as the choices it refers to.
    expect(en.sharing.option.not_allowed).toBe("No, it's not allowed");
    expect(zh.sharing.option).toMatchObject({ not_allowed: "不可以", not_sure: "不确定" });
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
      version: 3,
      sha256: "3b3b580bbb3b5acf045aeafae5e3e268c1236a1430456e7841a5edaab537fbed",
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
        / The text of the materials of courses you answered “No, it's not allowed” for is never sent to it\.$/,
      );
    }
    for (const text of [zh.disclosure.sent.cloudViaLocal, zh.disclosure.sent.cloudModels]) {
      expect(text).toMatch(/。你回答“不可以”的课程，其资料的正文永远不会发给它。$/);
    }
  });
});
