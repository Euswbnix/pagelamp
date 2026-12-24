import { describe, expect, it } from "vitest";
import { createMockApi } from "@/api/mock";
import { sourceErrors } from "./sourceErrors";

describe("sourceErrors", () => {
  it("has the failing sources only, and none that waits for the keychain", async () => {
    const status = await createMockApi({ latencyMs: 0, scenario: "expired" }).status();
    const failing = status.sources.filter((s) => s.last_error_kind);
    expect(failing).toHaveLength(1);
    const id = failing[0]?.id ?? "";
    expect([...sourceErrors(status)]).toEqual([[id, "auth_expired_or_revoked"]]);
    expect(sourceErrors({ ...status, waits_for_keychain: [id] }).size).toBe(0);
    expect(sourceErrors(undefined).size).toBe(0);
  });
});
