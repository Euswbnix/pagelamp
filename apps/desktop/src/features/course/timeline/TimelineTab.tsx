import { useRef } from "react";
import type { Course, CourseLifecycle, CourseTimeline } from "@/api/types";
import { Separator } from "@/components/ui/separator";
import { ProposalsSection } from "../proposals/ProposalsSection";
import { SyllabusSection } from "../proposals/SyllabusSection";
import { CheckDatesPrompt } from "./CheckDatesPrompt";
import { CourseDatesForm } from "./CourseDatesForm";
import { WhereCourseIsCard } from "./WhereCourseIsCard";

/**
 * Where the course is now and why we think so, its status, and the course dates form
 * (calendar design §7.13). Dates kept from version 0.1 get a one-time "Check this course's
 * dates" prompt first.
 */
export function TimelineTab({
  course,
  timeline,
  lifecycle,
}: {
  course: Course;
  timeline: CourseTimeline;
  lifecycle: CourseLifecycle;
}) {
  const headingRef = useRef<HTMLHeadingElement>(null);
  const startRef = useRef<HTMLInputElement>(null);
  // Dates kept from version 0.1 the student never confirmed (also a last day of classes alone).
  // Not on a course with a calendar of its own: those dates don't count its weeks.
  const unconfirmed = !timeline.term.student_dates_confirmed && !timeline.term.own_calendar;

  return (
    <div className="max-w-2xl space-y-8">
      {unconfirmed ? (
        <CheckDatesPrompt
          courseId={course.id}
          onEdit={() => startRef.current?.focus()}
          onDone={() => requestAnimationFrame(() => headingRef.current?.focus())}
        />
      ) : null}

      <ProposalsSection
        course={course}
        timeline={timeline}
        onEmptied={() => headingRef.current?.focus()}
      />

      <WhereCourseIsCard
        courseId={course.id}
        hidden={course.hidden}
        timeline={timeline}
        lifecycle={lifecycle}
        headingRef={headingRef}
      />

      <Separator />

      <SyllabusSection course={course} />

      <Separator />

      <CourseDatesForm course={course} timeline={timeline} startRef={startRef} />
    </div>
  );
}
