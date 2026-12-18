import type { PageLampApi } from "@/api/client";

/**
 * Gives a course of the mock dates kept from version 0.1 that the student hasn't confirmed
 * (`start` or `end` null: that one was never set). They come only with a profile, so this puts
 * them there the one way there is: as what a copy from another course of the session replaced,
 * undone. That course must have no dates of its own, and is left as it was.
 */
export async function keepLegacyDates(
  api: PageLampApi,
  courseId: string,
  dates: { start: string | null; end: string | null },
) {
  const { courses } = await api.sessionCourses(courseId);
  const from = courses.find((c) => !c.own_dates && !c.own_calendar)?.course_id;
  if (!from) throw new Error(`no other course of the session without dates: ${courseId}`);
  await api.setCourseTerm(from, "2026-09-08", null);
  const { replaced } = await api.applyCourseDatesTo(from, [courseId]);
  await api.restoreCourseDates(replaced.map((r) => ({ ...r, ...dates, legacy: true })));
  await api.setCourseTerm(from, null, null);
}
