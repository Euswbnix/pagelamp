import type { EstimateRequest } from "@/api/ai";
import type { StudyPlanRequest } from "@/api/plan";

/** What "≈ $x" prices for this plan: everything in the request that makes its prompt longer. */
export function planEstimate(request: StudyPlanRequest): EstimateRequest {
  return {
    feature: "study_plan",
    courses: request.courses ?? [],
    horizon_days: request.horizon_days,
    note: request.note,
  };
}
