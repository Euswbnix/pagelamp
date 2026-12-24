// A deadline as a row, and a list of them: in a course's Deadlines section and on the Deadlines page.
// A tick box where it can be done; done, it is struck through and says who says so in place of its kind,
// so that nothing below it moves.

import SwiftUI
import PageLampKit
import PageLampModel

/// Rows of deadlines with hairlines between them, and a Deadlines rotor.
struct DeadlineList: View {
    let deadlines: [Deadline]
    /// The day the rows were placed for: a new one draws them again ("Tomorrow" is "Today" then).
    let today: String
    let isPast: Bool
    /// The day stands above them (the Deadlines page's Open), so the rows leave it out.
    var showsDay = true
    /// Across courses: each row says which.
    var showsCourse = false
    /// Only the rows on the screen are built (a list that can be long and appears with one click).
    var isLazy = false
    /// How many rows may show yet (`PortionedDeadlines`). The rotor has them all from the start.
    var limit = Int.max
    @Environment(\.l10n) private var l10n
    @Environment(\.detailColumnWidth) private var detailWidth

    var body: some View {
        Group {
            if isLazy {
                LazyVStack(alignment: .leading, spacing: 0) { rows }
            } else {
                VStack(alignment: .leading, spacing: 0) { rows }
            }
        }
        .accessibilityRotor(
            Text(l10n("course.tabs.deadlines")),
            entries: deadlines,
            entryID: \.event.id,
            entryLabel: \.event.title
        )
    }

    private var rows: some View {
        ForEach(Array(deadlines.enumerated().prefix(limit)), id: \.element.event.id) { index, deadline in
            DeadlineRow(
                deadline: deadline, today: today, isPast: isPast, showsDay: showsDay, showsCourse: showsCourse,
                compact: ReadingMeasure.isColumn(of: detailWidth, narrowerThan: showsCourse ? DeadlineRow.compactWithCourseBelow : DeadlineRow.compactBelow)
            )
            if index < deadlines.count - 1 {
                Divider().padding(.leading, PLLayout.rowPadding)
            }
        }
    }
}

/// "☐  Today   11:59 PM   Problem Set 2 — q. 1–3   Assignment   ↗": tick box, day (120 pt), time (mono,
/// right-aligned), across courses the course (88 pt), title (Semibold when due today), kind (secondary),
/// Open in Browser. One stop for VoiceOver: a check box with the whole row as its name.
struct DeadlineRow: View {
    /// Below this list width the day and time move under the title. On one line the title needs what the
    /// longest text on the right leaves it ("Done: handed in, says Canvas"): in the 480 pt of the minimum
    /// window that was a column of letters.
    nonisolated static let compactBelow: CGFloat = 600
    /// The same with the course's column, the day beside the rows or in them (the Deadlines page).
    nonisolated static let compactWithCourseBelow: CGFloat = 700
    /// The time column's minimum, so "11:59 PM" and "9:00 AM" right-align.
    private static let timeColumn: CGFloat = 64
    /// The course's column: a code fits, a name without one is cut.
    private static let courseColumn: CGFloat = 88

    let deadline: Deadline
    let today: String
    let isPast: Bool
    var showsDay = true
    var showsCourse = false
    var compact = false

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.openURL) private var openURL

    var body: some View {
        let when = CourseDeadlines.when(deadline)
        let now = model.clock()
        let dueToday = when.map { CourseDates.isToday($0, now: now, calendar: model.calendar) } ?? false
        let link = CourseLink(deadline.event.url)
        let day = when.map { CourseDates.day($0, now: now, calendar: model.calendar, l10n: l10n) } ?? ""
        let time = when.map { CourseDates.time($0, calendar: model.calendar, l10n: l10n) } ?? ""
        let tick = model.deadlineMarks.tick(deadline)
        let mark = tick.mark(of: deadline)
        // Narrow, only that it is done: who says so would take a line more, and move the rows below.
        let kind = mark.map { l10n("common.doneBy.\(compact ? "done" : DeadlineCodes.name($0.by))") } ?? l10n.eventKind(deadline.event.kind)
        let course = showsCourse ? deadline.courseCode ?? deadline.courseName : nil
        let title = Text(deadline.event.title)
            .strikethrough(mark != nil)
            .font(PLType.body.font.weight(dueToday && !isPast && mark == nil ? .semibold : .regular))
        HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
            DeadlineTickBox(deadline: deadline, tick: tick)
            if compact {
                VStack(alignment: .leading, spacing: 2) {
                    title
                        .fixedSize(horizontal: false, vertical: true)
                    // Breaks only between the items, never inside a date or a time.
                    Text(TextWrap.items((showsDay ? [day, time] : [time]) + (course.map { [$0] } ?? []) + [kind]))
                        .font(PLType.callout.font)
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                if showsDay {
                    Text(day)
                        .font(PLType.body.font)
                        .monospacedDigit()
                        .frame(width: PLLayout.deadlineDayColumn, alignment: .leading)
                }
                Text(time)
                    .font(PLType.body.font)
                    .monospacedDigit()
                    .frame(minWidth: Self.timeColumn, alignment: .trailing)
                // Before the title: what stands on the right changes its width with a tick.
                if let course {
                    Text(course)
                        .font(PLType.body.font)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(width: Self.courseColumn, alignment: .leading)
                        .help(course)
                }
                title
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text(kind)
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .fixedSize()
            }
            Button {
                if let link { Links.open(link, openURL: openURL) }
            } label: {
                Label(l10n("mac.actions.openInBrowser"), systemImage: "arrow.up.forward.app")
                    .labelStyle(.iconOnly)
            }
            .quietButtonStyle()
            .help(l10n("mac.actions.openInBrowser"))
            .opacity(link == nil ? 0 : 1)
            .disabled(link == nil)
            .accessibilityHidden(link == nil)
        }
        .foregroundStyle(isPast || mark != nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
        .deadlineTickFailure(tick)
        .padding(PLLayout.rowPadding)
        .rowBorder()
        .contentShape(.rect)
        .contextMenu {
            DeadlineTickButton(deadline: deadline, tick: tick)
            if let link {
                Button(l10n("mac.actions.openInBrowser")) { Links.open(link, openURL: openURL) }
            }
            Button(l10n("mac.actions.copyTitle")) { Pasteboard.copy(deadline.event.title, announce: l10n("common.actions.copied")) }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken(when))
        .deadlineTickAccessibility(deadline, tick)
        .accessibilityAction(named: Text(l10n("mac.actions.openInBrowser"))) {
            if let link { Links.open(link, openURL: openURL) }
        }
    }

    /// "Problem Set 2. DEMO205, Assignment. Due Friday, September 25, 11:59 PM."
    private func spoken(_ when: Date?) -> String {
        l10n("mac.a11y.deadlineRow", [
            "title": deadline.event.title,
            "course": deadline.courseCode ?? deadline.courseName ?? "",
            "kind": l10n.eventKind(deadline.event.kind),
            "when": when.map { CourseDates.spoken($0, calendar: model.calendar, l10n: l10n) } ?? "",
        ])
    }
}
