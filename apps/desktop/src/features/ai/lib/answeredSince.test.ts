import { describe, expect, it } from "vitest";
import type { BlockReason, CourseWithSharing, MaterialSharing } from "@/api/ai";
import { ApiError } from "@/api/errors";
import { answeredSince } from "./answeredSince";

const ANSWERS: MaterialSharing[] = ["unanswered", "not_sure", "not_allowed", "allowed"];
const course = (material_sharing: MaterialSharing) => ({ material_sharing }) as CourseWithSharing;
const refused = (blocked: BlockReason) => new ApiError("blocked", "Held.", { blocked });

describe("a start refused for the answer to the sharing question", () => {
  it.each([
    ["material_sharing_unanswered", "unanswered"],
    ["material_sharing_not_sure", "not_sure"],
    ["material_sharing_not_allowed", "not_allowed"],
  ] as const)("%s holds while the answer is the same, and for no other", (reason, held) => {
    for (const answer of ANSWERS)
      expect(answeredSince(refused(reason), course(answer)), answer).toBe(answer !== held);
  });

  it("says nothing of any other failure", () => {
    for (const answer of ANSWERS) {
      expect(answeredSince(refused("budget_reached"), course(answer))).toBe(false);
      expect(answeredSince(new Error("no network"), course(answer))).toBe(false);
    }
  });
});
