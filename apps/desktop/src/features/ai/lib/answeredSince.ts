import {
  type AwaitsSharingAnswer,
  awaitsSharingAnswer,
  type MaterialSharing,
  materialSharing,
} from "@/api/ai";
import { toApiError } from "@/api/errors";
import type { Course } from "@/api/types";

/** The answer each held start waited on. */
const HELD_FOR: Record<AwaitsSharingAnswer, MaterialSharing> = {
  material_sharing_unanswered: "unanswered",
  material_sharing_not_sure: "not_sure",
};

/**
 * Whether a start failed only for want of a "yes" to question (b) and the course has another
 * answer by now: the failure is then about nothing that is still so.
 */
export function answeredSince(error: unknown, course: Course): boolean {
  const { blocked } = toApiError(error);
  return awaitsSharingAnswer(blocked) && materialSharing(course) !== HELD_FOR[blocked];
}
