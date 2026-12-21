import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { AI_WRITING_ENABLED, aiWritingEnabled, mockScreensEnabled } from "./features";

// Vitest runs from apps/desktop (vite.config.ts), where the .env files live.
const desktopDir = process.cwd();
const workflowsDir = join(desktopDir, "../../.github/workflows");

describe("mock-only screens", () => {
  it("show in the mock, not in a real build, and not with ?shipped", () => {
    expect(mockScreensEnabled({ VITE_API: "mock" }, "")).toBe(true);
    expect(mockScreensEnabled({ VITE_API: "tauri" }, "")).toBe(false);
    expect(mockScreensEnabled({ MODE: "production", PROD: true }, "?scenario=demo")).toBe(false);
    expect(mockScreensEnabled({ VITE_API: "mock" }, "?shipped")).toBe(false);
    expect(mockScreensEnabled({ VITE_API: "mock", VITE_PAGELAMP_SHIPPED: "1" }, "")).toBe(false);
  });
});

describe("the AI writing switch", () => {
  it("is off in a production build, on in mock mode, and a test build can turn it on", () => {
    expect(aiWritingEnabled({ MODE: "production", PROD: true })).toBe(false);
    expect(aiWritingEnabled({ MODE: "development", VITE_API: "tauri" })).toBe(false);
    expect(aiWritingEnabled({ MODE: "mock", VITE_API: "mock" }, "")).toBe(true);
    expect(aiWritingEnabled({ MODE: "production", VITE_PAGELAMP_AI_WRITING: "1" })).toBe(true);
    // Only its own variable: the one of the AI settings, which have no switch now, doesn't.
    expect(aiWritingEnabled({ MODE: "production", VITE_PAGELAMP_AI_SETUP: "1" })).toBe(false);
    // Tests run against the mock without ?shipped, so the screens are tested.
    expect(AI_WRITING_ENABLED).toBe(true);
  });

  it("is off in the mock as the release ships it (?shipped)", () => {
    expect(aiWritingEnabled({ VITE_API: "mock" }, "?shipped")).toBe(false);
    expect(aiWritingEnabled({ VITE_API: "mock", VITE_PAGELAMP_SHIPPED: "1" }, "")).toBe(false);
    expect(aiWritingEnabled({ VITE_API: "mock" }, "?scenario=demo")).toBe(true);
  });

  it("isn't turned on by any env file a real build reads, nor by a workflow", () => {
    const envFiles = readdirSync(desktopDir).filter((f) => f.startsWith(".env"));
    expect(envFiles).toContain(".env.mock");
    const workflows = readdirSync(workflowsDir).filter((f) => /\.ya?ml$/.test(f));
    expect(workflows).toContain("release.yml");
    const files = [
      ...envFiles.filter((f) => f !== ".env.mock").map((f) => join(desktopDir, f)),
      ...workflows.map((f) => join(workflowsDir, f)),
    ];
    // Not named at all, so no way of writing "on" slips through.
    const naming = files.filter((f) =>
      readFileSync(f, "utf8").includes("VITE_PAGELAMP_AI_WRITING"),
    );
    expect(naming).toEqual([]);
  });
});

describe("mock mode", () => {
  it("isn't turned on by any env file a real build reads", () => {
    const envFiles = readdirSync(desktopDir).filter((f) => f.startsWith(".env"));
    expect(envFiles).toContain(".env.mock");
    for (const file of envFiles.filter((f) => f !== ".env.mock")) {
      const text = readFileSync(join(desktopDir, file), "utf8");
      expect({ file, mock: /^\s*VITE_API\s*=\s*mock/m.test(text) }).toEqual({ file, mock: false });
    }
  });
});
