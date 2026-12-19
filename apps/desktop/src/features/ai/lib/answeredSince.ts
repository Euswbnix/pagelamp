import { type BlockReason, type MaterialSharing, materialSharing } from "@/api/ai";
import { toApiError } from "@/api/errors";
import type { Course } from "@/api/types";

/** The answer to question (b) each of its refusals names ("not allowed" too, which no screen asks about). */
const REFUSED_FOR: Partial<Record<BlockReason, MaterialSharing>> = {
  material_sharing_unanswered: "unanswered",
  material_sharing_not_sure: "not_sure",
  material_sharing_not_allowed: "not_allowed",
};

/**
 * Whether a start was refused only for the course's answer to question (b) and the course has
 * another one by now: the failure then says something that is no longer so.
 */
export function answeredSince(error: unknown, course: Course): boolean {
  const { blocked } = toApiError(error);
  const answer = blocked ? REFUSED_FOR[blocked] : undefined;
  return answer !== undefined && materialSharing(course) !== answer;
}
