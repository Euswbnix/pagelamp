import { expect, it } from "vitest";
import { AI_FEATURES } from "../ai";
import { MOCK_MODELS } from "./ai-fixtures";
import { MOCK_CODEX_MODELS } from "./codex";

const marks = [...Object.values(MOCK_MODELS).flat(), ...MOCK_CODEX_MODELS].flatMap(
  (m) => m.suggested_for,
);

it("suggests no model for explanations, like the facade until it is measured", () => {
  expect(marks.length).toBeGreaterThan(0);
  expect(marks).not.toContain("weekly_explanation");
});

it("suggests a model only for features this build runs, like the facade", () => {
  expect(marks.filter((feature) => !AI_FEATURES.includes(feature))).toEqual([]);
});
