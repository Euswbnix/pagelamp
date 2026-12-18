import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";
import { MOCK_MODELS, SUGGESTED } from "./ai-fixtures";
import { MOCK_CODEX_MODELS } from "./codex";

const marks = [...Object.values(MOCK_MODELS).flat(), ...MOCK_CODEX_MODELS].flatMap(
  (m) => m.suggested_for,
);

it("suggests models for what the facade does, and nothing else before it is measured", () => {
  // Vitest runs from apps/desktop (vite.config.ts).
  const rust = readFileSync(
    join(process.cwd(), "../../crates/pagelamp-llm/src/suggest.rs"),
    "utf8",
  );
  const list = /^pub const SUGGESTED_FEATURES: &\[AiFeature\] = &\[([^\]]*)\];/m.exec(rust)?.[1];
  const features = [...(list ?? "").matchAll(/AiFeature::(\w+)/g)].map(([, name]) =>
    (name ?? "").replace(/\B[A-Z]/g, "_$&").toLowerCase(),
  );
  expect(features).toEqual(["course_calendar"]);
  expect(SUGGESTED).toEqual(features);
  expect([...new Set(marks)]).toEqual(features);
});
