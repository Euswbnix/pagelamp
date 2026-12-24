// Exams ahead (the desktop's ExamsAhead): each course's final exam or exam period from its own dates, soonest
// first. Its columns are the deadlines' below it: how long and which day on the left, then course and kind.

import SwiftUI
import PageLampKit
import PageLampModel

struct ExamsAheadSection: View {
    let exams: CourseLoadable<[ExamAhead]>
    let retry: () -> Void

    @Environment(\.l10n) private var l10n

    var body: some View {
        VStack(alignment: .leading, spacing: PLLayout.dayGroupGap) {
            SectionHeader(title: l10n("deadlines.exams.title"))
            switch exams {
            case .loading:
                EmptyView()
            case .failed(let failure):
                SectionError(title: l10n("deadlines.exams.errorTitle"), message: failure.localizedDescription(in: l10n), retry: retry)
            case .loaded(let rows):
                ForEach(rows, id: \.courseId) { ExamRow(exam: $0) }
            }
        }
    }
}

private struct ExamRow: View {
    let exam: ExamAhead

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.detailColumnWidth) private var detailWidth

    var body: some View {
        let text = ExamText(l10n: l10n, calendar: model.calendar)
        let above = ReadingMeasure.isColumn(of: detailWidth, narrowerThan: DeadlineDay.headingAboveBelow)
        let compact = ReadingMeasure.isColumn(of: detailWidth, narrowerThan: DeadlineRow.compactWithCourseBelow)
        let layout = above
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: PLSpace.s1))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: PLSpace.s4))
        layout {
            VStack(alignment: .leading, spacing: 2) {
                Text(text.left(exam))
                    .font(PLType.body.font.weight(.semibold))
                Text(text.when(exam))
                    .font(PLType.callout.font)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            .frame(width: above ? nil : PLLayout.deadlineDayColumn, alignment: .leading)
            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
                Image(systemName: "graduationcap")
                    .foregroundStyle(.secondary)
                    .frame(width: DeadlineTickBox.width)
                if compact {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(text.kind(exam))
                        Text(text.course(exam))
                            .font(PLType.callout.font)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    // An exam's day has no time: its place stays empty.
                    Color.clear.frame(width: DeadlineRow.timeColumn, height: 1)
                    Text(text.course(exam))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .frame(width: DeadlineRow.courseColumn, alignment: .leading)
                    Text(text.kind(exam))
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if exam.inDoubt {
                    Button(l10n("mac.actions.checkDates"), action: checkDates)
                        .linkButtonStyle()
                }
            }
            .font(PLType.body.font)
            .padding(PLLayout.rowPadding)
        }
        .contentShape(.rect)
        .contextMenu {
            Button(l10n("mac.actions.goToCourse"), action: checkDates)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(text.spoken(exam))
        .accessibilityAction(named: Text(l10n(exam.inDoubt ? "mac.actions.checkDates" : "mac.actions.goToCourse")), checkDates)
    }

    /// The course's dates are on its Timeline.
    private func checkDates() {
        ThisWeekNavigation.open(courseId: exam.courseId, section: .timeline, model: model)
    }
}
