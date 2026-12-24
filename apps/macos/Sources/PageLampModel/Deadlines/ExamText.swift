// The words of a row of Exams ahead.

import Foundation
import PageLampKit

public struct ExamText: Sendable {
    public let l10n: L10n
    public let calendar: Calendar

    public init(l10n: L10n, calendar: Calendar) {
        self.l10n = l10n
        self.calendar = calendar
    }

    public func course(_ exam: ExamAhead) -> String { exam.courseCode ?? exam.courseName }

    public func kind(_ exam: ExamAhead) -> String {
        switch exam.kind {
        case .finalExam: l10n("deadlines.exams.kind.final_exam")
        case .examPeriod: l10n("deadlines.exams.kind.exam_period")
        case .examsEnd: l10n("deadlines.exams.kind.exams_end")
        }
    }

    /// "Thu, Dec 10", or "Dec 10 – 18" for an exam period.
    public func when(_ exam: ExamAhead) -> String {
        guard let start = IsoDate.date(from: exam.startsOn, calendar: calendar) else { return exam.startsOn }
        let style = Date.FormatStyle(locale: l10n.locale, calendar: calendar, timeZone: calendar.timeZone)
        guard exam.kind == .examPeriod, let end = IsoDate.date(from: exam.endsOn, calendar: calendar), end > start else {
            return start.formatted(style.weekday(.abbreviated).month(.abbreviated).day())
        }
        return (start ..< end).formatted(
            Date.IntervalFormatStyle(locale: l10n.locale, calendar: calendar, timeZone: calendar.timeZone).month(.abbreviated).day()
        )
    }

    /// "In 12 days", "Tomorrow", "Today", "Runs now".
    public func left(_ exam: ExamAhead) -> String {
        if exam.state == .running { return l10n("deadlines.exams.running").capitalizedFirst(l10n.locale) }
        let formatter = RelativeDateTimeFormatter()
        formatter.locale = l10n.locale
        formatter.dateTimeStyle = .named
        formatter.formattingContext = .beginningOfSentence
        return formatter.localizedString(from: DateComponents(day: Int(exam.daysLeft)))
    }

    /// "Final exam, DEMO101. In 12 days, Thu, Dec 10."
    public func spoken(_ exam: ExamAhead) -> String {
        l10n("mac.a11y.examRow", ["kind": kind(exam), "course": course(exam), "left": left(exam), "when": when(exam)])
    }
}

private extension String {
    func capitalizedFirst(_ locale: Locale) -> String { prefix(1).uppercased(with: locale) + dropFirst() }
}
