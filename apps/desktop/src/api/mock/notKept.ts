import { ApiError } from "../errors";

/** How a run whose provider went while it ran ends (the facade's `not_kept`). */
export function notKept(doing: string): ApiError {
  return new ApiError(
    "cancelled",
    `AI data was removed while ${doing}: the model's answer wasn't kept.`,
  );
}
