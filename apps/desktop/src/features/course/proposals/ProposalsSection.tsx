import { FileWarning } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useCourseCalendar } from "@/api/proposalQueries";
import type { AcceptedCalendar, CalendarProposal, Course, CourseTimeline } from "@/api/types";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { translateWithText } from "../timeline/evidence";
import { ProposalCard } from "./ProposalCard";
import { READ_SYLLABUS_HEADING } from "./ReadSyllabus";

/**
 * On the Timeline tab (F3): the stale banner for the calendar in force, and under a heading of
 * their own every pending proposal (scan, AI, the student's AI app), which count only once
 * accepted. Renders nothing when there is neither.
 */
export function ProposalsSection({
  course,
  timeline,
  onEmptied,
}: {
  course: Course;
  timeline: CourseTimeline;
  /** Where focus goes when the last proposal is gone (the section goes with it). */
  onEmptied: () => void;
}) {
  const { t } = useTranslation("proposals");
  const headingId = useId();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const view = useCourseCalendar(course.id);
  const [edited, setEdited] = useState<readonly CalendarProposal[]>([]);
  const data = view.data;
  if (!data) return null;
  const stale = data.accepted?.stale ? data.accepted : null;
  // While the student types in a proposal's form, it stays as it was when the form was opened:
  // the dates there are their own. A sync can change what it asks, and the form would start again
  // then. One decided elsewhere (the command line, a newer scan) stays too: saving works without
  // it.
  const decided = edited.filter((e) => !data.proposals.some((p) => p.id === e.id));
  const proposals = [
    ...decided,
    ...data.proposals.map((p) => edited.find((e) => e.id === p.id) ?? p),
  ];
  // A proposal accepted or dismissed goes away; continue from this section's heading.
  // …or from the card below when the section went too.
  const focusHeading = () =>
    requestAnimationFrame(() =>
      headingRef.current?.isConnected ? headingRef.current.focus() : onEmptied(),
    );

  function setEditing(proposal: CalendarProposal, open: boolean) {
    setEdited((all) => [...all.filter((e) => e.id !== proposal.id), ...(open ? [proposal] : [])]);
    // Closed without saving, a decided one has no card to go back to.
    if (!open && decided.some((e) => e.id === proposal.id)) focusHeading();
  }

  return (
    <>
      {stale ? <StaleBanner accepted={stale} /> : null}
      {proposals.length > 0 ? (
        <section aria-labelledby={headingId} className="space-y-4">
          <div className="space-y-1">
            <h2
              id={headingId}
              ref={headingRef}
              tabIndex={-1}
              className="font-heading text-base font-semibold tracking-tight outline-none"
            >
              {t("section.title")}
            </h2>
            <p className="text-sm text-muted-foreground">{t("section.description")}</p>
          </div>
          {proposals.map((proposal) => (
            <ProposalCard
              key={proposal.id}
              proposal={proposal}
              inForce={data.accepted?.calendar ?? null}
              course={course}
              timeline={timeline}
              onEditing={(open) => setEditing(proposal, open)}
              onGone={focusHeading}
            />
          ))}
        </section>
      ) : null}
    </>
  );
}

/**
 * "The syllabus has changed: read it again?" (design §7.8): the calendar stays in force. No date:
 * nothing stored says when the words went.
 */
function StaleBanner({ accepted }: { accepted: AcceptedCalendar }) {
  const { t, i18n } = useTranslation("proposals");
  const list = new Intl.ListFormat(i18n.language, { type: "conjunction" });
  const materials = accepted.lost_quotes_in ?? [];
  return (
    <Alert role="status">
      <FileWarning aria-hidden />
      <AlertTitle>{t("stale.title")}</AlertTitle>
      <AlertDescription>
        {materials.length > 0
          ? // Material titles come from the source: plain text, never interpolated.
            translateWithText(t, "stale.body", {}, { materials: list.format(materials) })
          : t("stale.bodyNoNames")}
      </AlertDescription>
      <div className="col-start-2 mt-2">
        <Button type="button" size="sm" variant="outline" onClick={goToReading}>
          {t("stale.reread")}
        </Button>
      </div>
    </Alert>
  );
}

/** To the scan and "Read with AI", further down the Timeline tab. */
function goToReading() {
  const heading = document.getElementById(READ_SYLLABUS_HEADING);
  heading?.scrollIntoView({ block: "center" });
  heading?.focus({ preventScroll: true });
}
