// The course page's Deadlines section (spec §3.2 W3a): the rule-4 note first, then Coming up
// (14 days) and Recently past (7 days, secondary). Rows end with a labelled Open in Browser.

import SwiftUI
import PageLampKit
import PageLampModel

struct CourseDeadlinesSection: View {
    let detail: CourseDetailModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        VStack(alignment: .leading, spacing: PLLayout.sectionGapCourse) {
            // Rule 4, always first and never truncated.
            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
                Image(systemName: "info.circle")
                    .symbolRenderingMode(.hierarchical)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(l10n("course.deadlines.note"))
                    .font(PLType.body.font)
                    .foregroundStyle(.secondary)
                    .paragraphLineSpacing()
                    .fixedSize(horizontal: false, vertical: true)
            }
            switch detail.deadlines {
            case .loading:
                CoursePlaceholderRows(rows: 3)
            case .failed(let failure):
                SectionError(title: l10n("course.deadlines.loadError"), message: failure.localizedDescription(in: l10n)) {
                    Task { await detail.loadDeadlines(using: model) }
                }
            case .loaded(let deadlines):
                upcoming(deadlines.upcoming, today: deadlines.today)
                past(deadlines.past, today: deadlines.today)
            }
        }
    }

    private func upcoming(_ deadlines: [Deadline], today: String) -> some View {
        let days = l10n.number(CourseDeadlines.daysAhead)
        return VStack(alignment: .leading, spacing: PLSpace.s2) {
            SectionHeader(
                title: l10n("course.deadlines.upcomingTitle"),
                detail: l10n("course.deadlines.upcomingDescription", ["days": days])
            )
            if deadlines.isEmpty {
                QuietState(
                    symbol: "calendar",
                    title: l10n("course.deadlines.empty.title", ["days": days]),
                    message: l10n("course.deadlines.empty.description")
                ) {
                    Button(l10n("mac.actions.openSourcesAndSync")) { model.destination = .sources }
                        .buttonStyle(.bordered)
                }
                .padding(.top, PLSpace.s2)
            } else {
                DeadlineList(deadlines: deadlines, today: today, isPast: false)
            }
        }
    }

    private func past(_ deadlines: [Deadline], today: String) -> some View {
        let days = l10n.number(CourseDeadlines.daysBack)
        return VStack(alignment: .leading, spacing: PLSpace.s2) {
            SectionHeader(
                title: l10n("course.deadlines.pastTitle"),
                detail: l10n("course.deadlines.pastDescription", ["days": days])
            )
            if deadlines.isEmpty {
                Text(l10n("course.deadlines.pastEmpty", ["days": days]))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .padding(.top, PLSpace.s1)
            } else {
                DeadlineList(deadlines: deadlines, today: today, isPast: true)
            }
        }
    }
}
