import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { mockScreensEnabled } from "./features";

// Vitest runs from apps/desktop (vite.config.ts), where the .env files live.
const desktopDir = process.cwd();

describe("mock-only screens", () => {
  it("show in the mock, not in a real build, and not with ?shipped", () => {
    expect(mockScreensEnabled({ VITE_API: "mock" }, "")).toBe(true);
    expect(mockScreensEnabled({ VITE_API: "tauri" }, "")).toBe(false);
    expect(mockScreensEnabled({ MODE: "production", PROD: true }, "?scenario=demo")).toBe(false);
    expect(mockScreensEnabled({ VITE_API: "mock" }, "?shipped")).toBe(false);
    expect(mockScreensEnabled({ VITE_API: "mock", VITE_PAGELAMP_SHIPPED: "1" }, "")).toBe(false);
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
