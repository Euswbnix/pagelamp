// The course calendars the mock proposes (scenario "proposals", the Tauri mock's): one read by a
// model with dates to choose between, one found by the scan with nothing to choose, and one in force
// whose syllabus has changed since. Like the facade's answers in shape, not its rules: no weeks are
// counted, and what accepting changes is said in short.

import Foundation
import PageLampKit

/// The mock's calendars, by course id.
struct MockCalendars: Sendable {
    var proposals: [String: [CalendarProposal]] = [:]
    var accepted: [String: AcceptedCalendar] = [:]

    init() {}

    /// The scenario's: the first three courses' (`now`: today is a day of their week 4).
    init(courses: [MockCourse], now: Date, calendar: Calendar) {
        guard courses.count >= 3 else { return }
        let made = MockProposals(now: now, calendar: calendar)
        let ids = courses.map(\.course.id)
        proposals[ids[0]] = [made.withChoices(id: 11, course: ids[0])]
        proposals[ids[1]] = [made.simple(id: 12, course: ids[1])]
        accepted[ids[2]] = made.stale(id: 10)
    }
}

/// Synthetic proposals around `now`.
struct MockProposals {
    let now: Date
    let calendar: Calendar

    /// The day `weeks` after this week's Monday, and `days` more.
    private func on(_ weeks: Int, _ days: Int = 0) -> String {
        let today = IsoDate.string(from: now, calendar: calendar)
        let monday = IsoDate.date(from: MockCalendar.monday(of: today, calendar: calendar), calendar: calendar) ?? now
        return IsoDate.string(from: calendar.date(byAdding: .day, value: weeks * 7 + days, to: monday) ?? monday, calendar: calendar)
    }

    private func quote(_ title: String, _ words: String, at locator: String? = nil) -> DateEvidence {
        DateEvidence(materialId: "demo:\(title)", title: title, locator: locator, quote: words, url: "https://lms.example.edu/outline", derived: false)
    }

    private func date(
        _ kind: DateKind, _ date: String, to end: String? = nil, words: String, at locator: String,
        or alternatives: [AlternativeDate] = [], breakKind: BreakKind? = nil
    ) -> ProposedDate {
        ProposedDate(
            kind: kind, segment: 0, date: date, end: end, label: "", evidence: [quote(Self.outline, words, at: locator)],
            alternatives: alternatives, week: nil, breakKind: breakKind, numbered: nil, fromInstitution: false
        )
    }

    private func other(_ date: String, to end: String? = nil, _ evidence: [DateEvidence]) -> AlternativeDate {
        AlternativeDate(date: date, end: end, label: "", evidence: evidence, numbered: nil, firstWeekNumber: nil)
    }

    private static let outline = "Course outline"
    private static let schedule = "Lecture schedule"

    private func term(finalExam: String? = nil) -> CourseCalendar {
        CourseCalendar(
            segments: [TeachingSegment(firstClass: on(-3, 1), lastClass: on(10, 1), firstWeekNumber: 1)],
            breaks: [CalendarBreak(kind: .readingWeek, span: DateSpan(start: on(3), end: on(3, 4)), numbered: false, label: "Reading Week")],
            examPeriod: DateSpan(start: on(10, 3), end: on(12, 1)), finalExamOn: finalExam, weeks: []
        )
    }

    private func dates(firstClassOr others: [AlternativeDate] = []) -> [ProposedDate] {
        [
            date(.firstClass, on(-3, 1), words: "Classes begin on Tuesday of the first week.", at: "p. 1", or: others),
            date(.breakSpan, on(3), to: on(3, 4), words: "Reading Week: no classes.", at: "p. 2", breakKind: .readingWeek),
            date(.lastClass, on(10, 1), words: "The last lecture is on a Tuesday.", at: "p. 2"),
            date(.examPeriod, on(10, 3), to: on(12, 1), words: "The final exam period follows.", at: "p. 3"),
        ]
    }

    private var label: AiLabel {
        AiLabel(
            backendLabel: "Demo AI (API key)", model: "demo-model-1", createdAt: now.addingTimeInterval(-3600), onDevice: false
        )
    }

    /// Read by a model: two first classes in the materials (and one PageLamp worked out), a day of the
    /// final exam to choose, a break the school's calendar has another week for, and what the outline
    /// doesn't show.
    func withChoices(id: Int64, course: String) -> CalendarProposal {
        let firsts = [
            other(on(-3, 3), [quote(Self.schedule, "Week 1, Thursday: Introduction")]),
            other(on(-3), []),
        ]
        var dates = dates(firstClassOr: firsts)
        dates.append(date(
            .finalExam, on(11, 2), words: "The final exam is on a Wednesday.", at: "p. 3",
            or: [other(on(11, 4), [quote(Self.schedule, "Final exam: Friday, in the main hall")])]
        ))
        return CalendarProposal(
            id: id, courseId: course, origin: .ai, calendar: term(finalExam: on(11, 2)), dates: dates,
            conflicts: [CalendarConflict(
                code: .differsFromInstitutionCalendar, kind: .breakSpan, segment: 0,
                options: [other(on(3), to: on(3, 4), []), other(on(4), to: on(4, 4), [])]
            )],
            notShown: [
                NotShown(code: .weekAfterBreak, segment: 0, date: on(3), end: on(3, 4), week: 7, evidence: []),
                NotShown(code: .daysOff, segment: 0, date: nil, end: nil, week: nil, evidence: [quote(Self.outline, "No lecture on the day of the field trip.")]),
                NotShown(code: .daysOff, segment: 0, date: nil, end: nil, week: nil, evidence: [quote(Self.outline, "The lab is closed for one week.")]),
            ],
            noFinalExam: [], dropped: [DropCount(reason: .unsupportedQuote, count: 2), DropCount(reason: .dateNotInQuote, count: 1)],
            lowQuality: false, passing: false, lostQuotesIn: [], aiLabel: label, resultingWeekToday: 4, resultingPhase: .teaching,
            changes: [CalendarChange(code: .newCalendar, params: [])], createdAt: now.addingTimeInterval(-3600)
        )
    }

    /// Found by the scan: every date from the outline, nothing to choose.
    func simple(id: Int64, course: String) -> CalendarProposal {
        CalendarProposal(
            id: id, courseId: course, origin: .scan, calendar: term(), dates: dates(), conflicts: [], notShown: [],
            noFinalExam: [], dropped: [], lowQuality: false, passing: true, lostQuotesIn: [], aiLabel: nil,
            resultingWeekToday: 4, resultingPhase: .teaching,
            changes: [CalendarChange(code: .newCalendar, params: [])], createdAt: now.addingTimeInterval(-7200)
        )
    }

    /// In force, with words it quotes gone from the outline since.
    func stale(id: Int64) -> AcceptedCalendar {
        AcceptedCalendar(
            id: id, origin: .ai, calendar: term(), dates: dates(), aiLabel: label, acceptedAt: now.addingTimeInterval(-9 * 86_400),
            stale: true, staleSince: nil, changedMaterials: ["demo:\(Self.outline)"], lostQuotesIn: [Self.outline], inDoubt: false
        )
    }
}

extension MockService {
    public func acceptCalendarProposal(proposalId: Int64, edits: CourseDatesInput?) async throws(PageLampFailure) -> CourseCalendarView {
        await respond("acceptCalendarProposal")
        let (index, proposal) = try waiting(proposalId)
        if let edits { try Self.check(edits) }
        settle(index, proposal, dates: edits ?? Self.dates(of: proposal.calendar), as: proposal.origin)
        return calendarView(db.courses[index])
    }

    public func saveProposalDates(proposalId: Int64, dates: CourseDatesInput) async throws(PageLampFailure) -> CourseCalendarView {
        await respond("saveProposalDates")
        let (index, proposal) = try waiting(proposalId)
        try Self.check(dates)
        settle(index, proposal, dates: dates, as: .user)
        return calendarView(db.courses[index])
    }

    public func dismissCalendarProposal(proposalId: Int64) async throws(PageLampFailure) {
        await respond("dismissCalendarProposal")
        let (index, proposal) = try waiting(proposalId)
        db.features.calendars.proposals[db.courses[index].course.id]?.removeAll { $0.id == proposal.id }
    }

    public func previewCalendarProposal(proposalId: Int64, edits: CourseDatesInput?) async throws(PageLampFailure) -> ProposalPreview {
        await respond("previewCalendarProposal")
        let (_, proposal) = try waiting(proposalId)
        guard let edits else {
            return ProposalPreview(
                calendar: proposal.calendar, resultingWeekToday: proposal.resultingWeekToday,
                resultingPhase: proposal.resultingPhase, changes: proposal.changes
            )
        }
        try Self.check(edits)
        return ProposalPreview(
            calendar: Self.calendar(of: edits, from: proposal.calendar), resultingWeekToday: proposal.resultingWeekToday,
            resultingPhase: proposal.resultingPhase, changes: proposal.changes
        )
    }

    /// Another process (the command line) decides a proposal: the next call finds it gone (tests).
    public func decideElsewhere(proposal id: Int64) {
        for course in db.features.calendars.proposals.keys {
            db.features.calendars.proposals[course]?.removeAll { $0.id == id }
        }
    }

    /// A sync reads the materials again and a proposal comes back changed (tests).
    public func changeProposal(_ id: Int64, _ change: @Sendable (CalendarProposal) -> CalendarProposal) {
        for (course, waiting) in db.features.calendars.proposals {
            db.features.calendars.proposals[course] = waiting.map { $0.id == id ? change($0) : $0 }
        }
    }

    func calendarView(_ course: MockCourse) -> CourseCalendarView {
        let calendars = db.features.calendars
        return CourseCalendarView(
            courseId: course.course.id, accepted: calendars.accepted[course.course.id],
            proposals: calendars.proposals[course.course.id] ?? [], status: course.timeline.calendar,
            candidates: [], blocked: nil
        )
    }

    private func waiting(_ id: Int64) throws(PageLampFailure) -> (index: Int, proposal: CalendarProposal) {
        for (course, waiting) in db.features.calendars.proposals {
            if let proposal = waiting.first(where: { $0.id == id }), let index = db.courses.firstIndex(where: { $0.course.id == course }) {
                return (index, proposal)
            }
        }
        throw PageLampFailure(kind: .notFound, message: "No calendar proposal \(id)")
    }

    private func settle(_ index: Int, _ proposal: CalendarProposal, dates: CourseDatesInput, as origin: CalendarOrigin) {
        let course = db.courses[index].course.id
        savedDates(index, dates)
        db.features.calendars.proposals[course]?.removeAll { $0.id == proposal.id }
        db.features.calendars.accepted[course] = AcceptedCalendar(
            id: proposal.id, origin: origin, calendar: Self.calendar(of: dates, from: proposal.calendar), dates: proposal.dates,
            aiLabel: origin == .user ? nil : proposal.aiLabel, acceptedAt: now(), stale: false, staleSince: nil,
            changedMaterials: [], lostQuotesIn: [], inDoubt: !proposal.passing && origin != .user
        )
    }

    /// The facade's first refusal: a term whose days are in the wrong order.
    private static func check(_ dates: CourseDatesInput) throws(PageLampFailure) {
        guard let first = dates.firstClass, let last = dates.lastClass else { return }
        let late = dates.examsEnd.map { $0 < last } ?? false
        if last < first || late { throw PageLampFailure(kind: .invalid, message: "These dates don't fit together.") }
    }

    private static func dates(of calendar: CourseCalendar) -> CourseDatesInput {
        CourseDatesInput(
            firstClass: calendar.segments.first?.firstClass, firstWeekNumber: calendar.segments.first?.firstWeekNumber,
            lastClass: calendar.segments.first?.lastClass, examsEnd: calendar.examPeriod?.end, finalExamOn: calendar.finalExamOn,
            noFinalExam: calendar.finalExamOn == nil,
            breaks: calendar.breaks.map { BreakInput(kind: $0.kind, start: $0.span.start, end: $0.span.end, numbered: $0.numbered, label: $0.label) },
            secondSegment: nil
        )
    }

    private static func calendar(of dates: CourseDatesInput, from proposed: CourseCalendar) -> CourseCalendar {
        let first = dates.firstClass ?? proposed.segments.first?.firstClass ?? ""
        return CourseCalendar(
            segments: [TeachingSegment(firstClass: first, lastClass: dates.lastClass, firstWeekNumber: dates.firstWeekNumber ?? 1)],
            breaks: dates.breaks.map { CalendarBreak(kind: $0.kind, span: DateSpan(start: $0.start, end: $0.end), numbered: $0.numbered, label: $0.label ?? "") },
            examPeriod: dates.examsEnd.map { DateSpan(start: proposed.examPeriod?.start ?? $0, end: $0) },
            finalExamOn: dates.finalExamOn, weeks: []
        )
    }
}
