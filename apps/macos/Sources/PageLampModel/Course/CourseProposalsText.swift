// A proposal's card in words (the desktop's ProposalCard, NotShownList and changes.ts): its dates,
// where each comes from, what the materials don't show, the questions, and what accepting changes.
// Words only: every date and every question is the core's. Titles and quotes are the materials' own
// text, shown as it is.

import Foundation
import PageLampKit

extension CalendarCodes {
    public static func name(_ kind: DateKind) -> String {
        switch kind {
        case .firstClass: "first_class"
        case .lastClass: "last_class"
        case .breakSpan: "break_span"
        case .examPeriod: "exam_period"
        case .finalExam: "final_exam"
        case .weekStart: "week_start"
        }
    }

    public static func name(_ code: ConflictCode) -> String {
        switch code {
        case .syllabusFromAnotherYear: "syllabus_from_another_year"
        case .inconsistent: "inconsistent"
        case .disagreesWithNotes: "disagrees_with_notes"
        case .disagreesWithLmsDates: "disagrees_with_lms_dates"
        case .disagreesWithClassEvent: "disagrees_with_class_event"
        case .differsFromInstitutionCalendar: "differs_from_institution_calendar"
        }
    }

    public static func name(_ reason: DropReason) -> String {
        switch reason {
        case .unknownSource: "unknown_source"
        case .unsupportedQuote: "unsupported_quote"
        case .dateNotInQuote: "date_not_in_quote"
        case .ambiguousYear: "ambiguous_year"
        case .outsideFrame: "outside_frame"
        case .inconsistent: "inconsistent"
        case .tableDropped: "table_dropped"
        }
    }

    public static func name(_ phase: CoursePhase) -> String {
        switch phase {
        case .notStarted: "not_started"
        case .teaching: "teaching"
        case .break: "break"
        case .examPeriod: "exam_period"
        case .ended: "ended"
        case .unknown: "unknown"
        }
    }

    public static func name(_ code: ChangeCode) -> String {
        switch code {
        case .newCalendar: "new_calendar"
        case .firstClassMoved: "first_class_moved"
        case .lastClassMoved: "last_class_moved"
        case .breakAdded: "break_added"
        case .breakRemoved: "break_removed"
        case .examsEndMoved: "exams_end_moved"
        case .examsRemoved: "exams_removed"
        case .finalExamMoved: "final_exam_moved"
        case .finalExamRemoved: "final_exam_removed"
        case .finalExamAdded: "final_exam_added"
        case .weekTodayChanges: "week_today_changes"
        case .phaseChanges: "phase_changes"
        }
    }
}

public struct CourseProposalsText: Sendable {
    /// What the materials don't show, with the words that say so ("days off" of one kind are one line).
    public struct NotShownLine: Equatable, Sendable {
        public let text: String
        public private(set) var evidence: [DateEvidence]

        mutating func add(_ more: [DateEvidence]) { evidence += more }
    }

    private let l10n: L10n
    private let dates: CourseDatesText

    public init(l10n: L10n, calendar: Calendar) {
        self.l10n = l10n
        dates = CourseDatesText(l10n: l10n, calendar: calendar)
    }

    // MARK: Dates

    /// "Sep 8, 2026", or "Oct 26, 2026 – Oct 30, 2026".
    public func when(_ date: String, _ end: String?) -> String {
        guard let end else { return dates.date(date) }
        return l10n("proposals.card.span", ["start": dates.date(date), "end": dates.date(end)])
    }

    /// "Last day of classes", "Week 6 starts"; "… (second part)" in the second half of a year.
    public func kind(_ kind: DateKind, segment: UInt32, week: UInt32? = nil) -> String {
        let name = kind == .weekStart && week == nil
            ? l10n("proposals.card.weekDates")
            : kind == .weekStart
            ? l10n("proposals.card.kind.week_start", ["week": l10n.number(week ?? 0)])
            : l10n("proposals.card.kind.\(CalendarCodes.name(kind))")
        return segment > 0 ? l10n("proposals.card.secondPart", ["kind": name]) : name
    }

    /// "Break · Reading week" of a date in the list.
    public func label(_ date: ProposedDate) -> String {
        let kind = kind(date.kind, segment: date.segment, week: date.week)
        guard date.kind == .breakSpan, let of = date.breakKind else { return kind }
        return "\(kind) · \(l10n("calendar.breakKind.\(CalendarCodes.name(of))"))"
    }

    // MARK: The card

    public func title(_ origin: CalendarOrigin) -> String {
        switch origin {
        case .scan, .ai, .aiApp: l10n("proposals.card.title.\(CalendarCodes.name(origin))")
        case .user, .legacy, .restored: l10n("proposals.card.title.other")
        }
    }

    /// "Course outline, p. 2".
    public func source(_ evidence: DateEvidence) -> String {
        guard let locator = evidence.locator else { return l10n("proposals.card.source", ["title": evidence.title]) }
        return l10n("proposals.card.sourceAt", ["title": evidence.title, "locator": locator])
    }

    /// What the materials don't show, or no longer show; empty: every date was found.
    public func notShown(_ proposal: CalendarProposal) -> [NotShownLine] {
        var lines: [NotShownLine] = []
        func add(_ text: String, _ evidence: [DateEvidence]) {
            if let index = lines.firstIndex(where: { $0.text == text }) {
                lines[index].add(evidence)
            } else {
                lines.append(NotShownLine(text: text, evidence: evidence))
            }
        }
        if !proposal.lostQuotesIn.isEmpty {
            add(l10n("proposals.stale.proposed", ["materials": list(proposal.lostQuotesIn)]), [])
        }
        for what in proposal.notShown {
            let key = Self.reasonKey(what, parts: proposal.calendar.segments.count)
            let text = l10n("proposals.notShown.\(key)", [
                "when": what.date.map { when($0, what.end) } ?? "",
                "week": what.week.map { l10n.number($0) } ?? "",
            ])
            add(text, what.evidence)
        }
        return lines
    }

    /// The text of a reason: some codes say more where they know a date or a week.
    static func reasonKey(_ what: NotShown, parts: Int) -> String {
        switch what.code {
        case .anotherYear: "another_year"
        case .year: "year"
        case .firstClass: "first_class"
        case .lastClass:
            what.date != nil ? "last_class_date" : parts < 2 ? "last_class" : what.segment > 0 ? "last_class_second" : "last_class_first"
        case .finalExam: "final_exam"
        case .weekNumbers: "week_numbers"
        case .weekAfterBreak: what.week == nil ? "after_break" : "week_after_break"
        case .secondHalfNumber: "second_half_number"
        case .breakNotStated: "break_not_stated"
        case .daysOff: "days_off"
        case .weekDoesNotFit: what.date == nil ? "week_after_the_end" : "week_does_not_fit"
        case .classInReadingWeek: "class_in_reading_week"
        case .unreadDate: "unread_date"
        case .datesDontFit: what.date == nil ? "dates_dont_fit" : "date_doesnt_fit"
        case .notesDisagree: "notes_disagree"
        }
    }

    /// A date the student reads and compares: what disagrees, or that only the exams' first day does.
    public func notice(_ notice: ProposalNotice) -> String {
        let what: String
        if let code = notice.code {
            what = sentences([l10n("proposals.conflict.\(CalendarCodes.name(code))"), l10n("proposals.card.checkOrEdit")])
        } else {
            what = l10n("proposals.card.examStartDiffers", ["date": notice.options.first.map { dates.date($0.date) } ?? ""])
        }
        return "\(kind(notice.kind, segment: notice.segment))\(l10n("common.punctuation.colon"))\(what)"
    }

    /// One of a notice's dates: "Dec 9, 2026 – Dec 22, 2026 — from Course outline".
    public func option(_ option: AlternativeDate) -> String {
        self.option(option.date, option.end, from: option.evidence.first.map { [$0.title] } ?? [])
    }

    // MARK: Questions

    /// Every reason for the question, then what to do.
    public func legend(_ question: ProposalQuestion) -> String {
        let reasons = question.codes.map { l10n("proposals.conflict.\(CalendarCodes.name($0))") }
        let ask = l10n(question.materialsDiffer ? "proposals.card.choose" : "proposals.card.chooseRight")
        return "\(kind(question.kind, segment: question.segment))\(l10n("common.punctuation.colon"))\(sentences(reasons + [ask]))"
    }

    /// An answer: its days, what gives it, and whether it is what the course has now.
    public func answer(_ option: ProposalOption, of question: ProposalQuestion) -> String {
        let from = (option.evidence.first.map { [$0.title] } ?? []).filter { !$0.isEmpty }
            + option.sources.map { l10n("proposals.card.from.\(CalendarCodes.name($0))") }
        return marked(self.option(option.date, option.end, from: from), option.answer == question.now)
    }

    /// "No break then".
    public func noBreak(_ question: ProposalQuestion) -> String {
        marked(l10n("proposals.card.optionNoBreak"), question.now == proposalNoBreak())
    }

    private func option(_ date: String, _ end: String?, from: [String]) -> String {
        from.isEmpty
            ? l10n("proposals.card.optionOwn", ["date": when(date, end)])
            : l10n("proposals.card.optionFrom", ["date": when(date, end), "title": list(from)])
    }

    /// Beside the answer that changes nothing: the student may not know their dates by heart.
    private func marked(_ answer: String, _ now: Bool) -> String {
        now ? "\(answer) · \(l10n("proposals.card.sameAsNow"))" : answer
    }

    /// One after the other, with a space between them only after a full stop that has none in it (a
    /// Chinese one is as wide as a character).
    private func sentences(_ all: [String]) -> String {
        all.reduce("") { said, next in
            said.isEmpty || said.last.map { "。？！".contains($0) } == true ? said + next : "\(said) \(next)"
        }
    }

    // MARK: After accepting

    /// "Today will be: Week 4", or where the course would be.
    public func after(_ preview: ProposalPreview) -> String {
        l10n("proposals.card.after", ["label": week(preview.resultingPhase, preview.resultingWeekToday)])
    }

    private func week(_ phase: CoursePhase, _ week: UInt32?) -> String {
        if phase == .teaching, let week { return l10n("calendar.phase.teaching", ["week": l10n.number(week)]) }
        return l10n("proposals.card.phase.\(CalendarCodes.name(phase))")
    }

    /// One line of "what changes".
    public func change(_ change: CalendarChange) -> String {
        let given = Dictionary(change.params.map { ($0.key, $0.value) }, uniquingKeysWith: { first, _ in first })
        func date(_ key: String) -> String { given[key].map { dates.date($0) } ?? "—" }
        /// "Week 4", or "Week unknown" without a number.
        func week(_ key: String) -> String {
            given[key].map { l10n("calendar.phase.teaching", ["week": $0]) } ?? l10n("calendar.phase.unknown")
        }
        let key = "proposals.card.change.\(CalendarCodes.name(change.code))"
        switch change.code {
        case .newCalendar:
            return l10n(key)
        case .firstClassMoved, .finalExamMoved:
            return l10n(key, ["from": date("from"), "to": date("to")])
        case .lastClassMoved, .examsEndMoved:
            return given["from"] == nil ? l10n("\(key)_no_from", ["to": date("to")]) : l10n(key, ["from": date("from"), "to": date("to")])
        case .examsRemoved:
            return l10n(key, ["start": date("start"), "end": date("end")])
        case .finalExamRemoved:
            return l10n(key, ["from": date("from")])
        case .finalExamAdded:
            return l10n(key, ["to": date("to")])
        case .breakAdded, .breakRemoved:
            return l10n(key, ["kind": l10n("calendar.breakKind.\(given["kind"] ?? "other")"), "start": date("start"), "end": date("end")])
        case .weekTodayChanges:
            return l10n(key, ["from": week("from"), "to": week("to")])
        case .phaseChanges:
            return l10n(key, [
                "from_phase": l10n("proposals.card.phase.\(given["from_phase"] ?? "unknown")"),
                "to_phase": l10n("proposals.card.phase.\(given["to_phase"] ?? "unknown")"),
            ])
        }
    }

    // MARK: The section

    /// "The syllabus has changed": which materials lost words the dates in force quote.
    public func stale(_ accepted: AcceptedCalendar) -> String {
        accepted.lostQuotesIn.isEmpty
            ? l10n("mac.course.proposals.staleNoNames")
            : l10n("mac.course.proposals.stale", ["materials": list(accepted.lostQuotesIn)])
    }

    /// "Course outline and Lecture schedule".
    private func list(_ items: [String]) -> String {
        items.formatted(.list(type: .and).locale(l10n.locale))
    }
}
