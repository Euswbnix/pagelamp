// Pure helpers for the course list.

import type { CourseSummary } from "@/api/types";

function sortKey(summary: CourseSummary): string {
  return summary.course.code ?? summary.course.name;
}

/** Visible courses by code, then hidden ones (when shown) by code. */
export function sortCourses(list: CourseSummary[]): CourseSummary[] {
  return [...list].sort(
    (a, b) =>
      Number(a.course.hidden) - Number(b.course.hidden) ||
      sortKey(a).localeCompare(sortKey(b), undefined, { numeric: true, sensitivity: "base" }),
  );
}

/**
 * The short label to show for a study-plan item's course. Plan items name a course by id
 * (or sometimes by code). Unknown ids look like "canvas:host/course/42", which is not worth
 * showing; a bare unknown code is.
 */
export function courseLabelFor(
  courseIdOrCode: string | null | undefined,
  courses: CourseSummary[] | undefined,
): string | null {
  if (!courseIdOrCode) return null;
  const match = courses?.find(
    (c) => c.course.id === courseIdOrCode || c.course.code === courseIdOrCode,
  );
  if (match) return match.course.code ?? match.course.name;
  return /[:/]/.test(courseIdOrCode) ? null : courseIdOrCode;
}
