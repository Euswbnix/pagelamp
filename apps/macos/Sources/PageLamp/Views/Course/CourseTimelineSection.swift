// The course page's Timeline section (spec §3.2 W3b; the term strip is M2): where the course is
// now, how sure PageLamp is (in words), the evidence (the core's items in the student's language;
// an older core's English lines verbatim, tagged), the dates the weeks are counted from and those
// left out (the desktop's "Where this course is"), and "Wrong week? Set Term Dates…" (tinted only
// via the arbiter).

import SwiftUI
import PageLampKit
import PageLampModel

struct CourseTimelineSection: View {
    let timeline: CourseTimeline
    let detail: CourseDetailModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {

        let _ = PerfProbe.bodyRan("timelineSection")  // the perf probe's body counter: does nothing unless it runs
        VStack(alignment: .leading, spacing: PLLayout.sectionGapCourse) {
            if CourseDatesModel.asksToCheck(timeline.term) {
                CheckDatesPrompt(dates: detail.dates) { detail.showDatesForm(in: model) }
            }
            CourseProposalsSection(detail: detail)
            VStack(alignment: .leading, spacing: PLSpace.s3) {
                SectionHeader(title: l10n("course.timeline.title"))
                    .goesOnHere(.timeline, after: detail.proposals)
                InlineText.joined(weekParts)
                    .font(PLType.title3.font.weight(.regular))
                    .monospacedDigit()
                Text(l10n(CourseCodes.confidenceSentenceKey(timeline.confidence)))
                    .font(PLType.body.font)
                    .foregroundStyle(.secondary)
                    .paragraphLineSpacing()
                    .fixedSize(horizontal: false, vertical: true)
                if timeline.outsideTerm {
                    CalloutNote(symbol: "calendar", text: Text(l10n("course.timeline.outsideTerm"))) { EmptyView() }
                        .padding(.top, PLSpace.s1)
                }
            }
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(l10n("course.timeline.evidenceTitle"))
                    .font(PLType.headline.font)
                    .accessibilityAddTraits(.isHeader)
                if evidence.lines.isEmpty {
                    Text(l10n("course.timeline.evidenceEmpty"))
                        .font(PLType.body.font)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    VStack(alignment: .leading, spacing: PLSpace.s1) {
                        ForEach(evidence.lines, id: \.self) { reason in
                            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
                                Text(verbatim: "•")
                                    .foregroundStyle(.tertiary)
                                    .accessibilityHidden(true)
                                (evidence.english ? Text.english(reason) : Text(verbatim: reason))
                                    .font(PLType.body.font)
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
            }
            DatesUsedList(rows: words.datesUsed(timeline.term, evidence: timeline.evidenceItems))
            DatesNotUsedList(items: words.datesNotUsed(timeline.term.notUsed))
            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
                Text(l10n("mac.course.timeline.wrongWeek"))
                    .font(PLType.body.font)
                Button(l10n("mac.actions.setTermDates")) { detail.showDatesForm(in: model) }
                    .arbitratedButtonStyle(.setTermDates)
            }
        }
    }

    /// "Week 4 · high confidence", or "Week unknown" / "Outside term".
    private var weekParts: [Text] {
        let week = CourseWeekLine(section: .timeline, selectedWeek: nil, currentWeek: timeline.currentWeek, outsideTerm: timeline.outsideTerm)
        var parts = [Text(week.title(l10n)).fontWeight(.semibold)]
        if timeline.currentWeek != nil {
            parts.append(Text(verbatim: " · "))
            parts.append(Text(l10n(CourseCodes.confidenceKey(timeline.confidence))).foregroundStyle(.secondary))
        }
        if timeline.outsideTerm, timeline.currentWeek != nil {
            parts.append(Text(verbatim: " · "))
            parts.append(Text(l10n("common.week.outsideTerm")).foregroundStyle(.secondary))
        }
        return parts
    }

    private var words: CourseDatesText {
        CourseDatesText(l10n: l10n, calendar: model.calendar)
    }

    /// The evidence in the student's language, without repeats (an older core's English lines).
    private var evidence: (lines: [String], english: Bool) {
        words.evidence(timeline)
    }
}

/// "Dates used": label and value side by side, notes under the value.
private struct DatesUsedList: View {
    let rows: [CourseDatesText.Row]

    @Environment(\.l10n) private var l10n

    var body: some View {
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(l10n("calendar.where.datesUsed"))
                    .font(PLType.headline.font)
                    .accessibilityAddTraits(.isHeader)
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: PLSpace.s4, verticalSpacing: PLSpace.s2) {
                    ForEach(rows, id: \.label) { row in
                        GridRow {
                            Text(row.label)
                                .foregroundStyle(.secondary)
                                .gridColumnAlignment(.leading)
                            VStack(alignment: .leading, spacing: PLSpace.s1) {
                                ForEach(Array(row.lines.enumerated()), id: \.offset) { _, line in
                                    Text(verbatim: line.text)
                                        .foregroundStyle(line.secondary ? .secondary : .primary)
                                        .monospacedDigit()
                                        .textSelection(.enabled)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .font(PLType.body.font)
            }
        }
    }
}

/// "Dates not used": each date a source gave that doesn't count weeks, and why.
private struct DatesNotUsedList: View {
    let items: [CourseDatesText.NotUsed]

    @Environment(\.l10n) private var l10n

    var body: some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(l10n("calendar.where.datesNotUsed"))
                    .font(PLType.headline.font)
                    .accessibilityAddTraits(.isHeader)
                // Two left out for two reasons can read alike: by place, not by words.
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    VStack(alignment: .leading, spacing: PLSpace.s1) {
                        Text(item.what)
                            .monospacedDigit()
                        Text(item.why)
                            .foregroundStyle(.secondary)
                    }
                    .font(PLType.body.font)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }
}
