import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";
import type { ModelInfo } from "../ai";
import { MOCK_MODELS } from "./ai-fixtures";
import { MOCK_CODEX_MODELS } from "./codex";

// Vitest runs from apps/desktop (vite.config.ts).
const read = (path: string) => readFileSync(join(process.cwd(), "../../crates", path), "utf8");

const marks = (models: ModelInfo[]) => [...new Set(models.flatMap((m) => m.suggested_for))].sort();

it("suggests models at each provider for what the release does there", () => {
  const release: Record<string, Set<string>> = {};
  const file = read("pagelamp-llm/data/suggested-models.toml");
  for (const block of file.split("[[suggestion]]").slice(1)) {
    const preset = /^preset = "(\w+)"$/m.exec(block)?.[1] ?? "";
    const features = /^features = \[(.*)\]$/m.exec(block)?.[1] ?? "";
    release[preset] ??= new Set();
    for (const [, feature] of features.matchAll(/"(\w+)"/g)) release[preset].add(feature ?? "");
  }
  expect([...(release.openai ?? [])]).toEqual(["course_calendar"]);
  expect(Object.keys(release).sort()).not.toContain("custom");
  for (const [preset, models] of Object.entries(MOCK_MODELS)) {
    expect(marks(models), preset).toEqual([...(release[preset] ?? [])].sort());
  }
});

it("suggests the ChatGPT plan's models for what the facade does", () => {
  const rust = read("pagelamp-app/src/ai/codex.rs");
  const list = /^const SUGGESTED_FEATURES: &\[AiFeature\] = &\[([^\]]*)\];/m.exec(rust)?.[1];
  const features = [...(list ?? "").matchAll(/AiFeature::(\w+)/g)].map(([, name]) =>
    (name ?? "").replace(/\B[A-Z]/g, "_$&").toLowerCase(),
  );
  expect(features).toEqual(["course_calendar"]);
  expect(marks(MOCK_CODEX_MODELS)).toEqual(features);
});
