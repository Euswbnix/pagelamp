import { expect, it } from "vitest";
import { MOCK_MODELS } from "./ai-fixtures";
import { MOCK_CODEX_MODELS } from "./codex";

it("suggests no model for explanations, like the facade's file until it is measured", () => {
  const models = [...Object.values(MOCK_MODELS).flat(), ...MOCK_CODEX_MODELS];
  const marked = models.filter((m) => m.suggested_for.length > 0);
  expect(marked.length).toBeGreaterThan(0);
  expect(marked.filter((m) => m.suggested_for.includes("weekly_explanation"))).toEqual([]);
});
