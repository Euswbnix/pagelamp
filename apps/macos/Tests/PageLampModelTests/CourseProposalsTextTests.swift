// A proposal's card in words, and its picture of the term.

import Foundation
import PageLamp
import PageLampKit
import PageLampModel
import Testing

@Suite("The words of a proposal's card") @MainActor
struct CourseProposalsTextTests {
    private func words(_ language: AppLanguage = .english) -> CourseProposalsText {
        CourseProposalsText(l10n: makeModel(language: language).0.l10n, calendar: TestClock.calendar)
    }

    private func change(_ code: ChangeCode, _ params: [String: String] = [:]) -> CalendarChange {
        CalendarChange(code: code, params: params.map { EvidenceParam(key: $0.key, value: $0.value) })
    }

    @Test("every change has its sentence, also without a date or a week before")
    func changes() {
        let words = words()
        #expect(words.change(change(.newCalendar)) == "Sets this course's dates for the first time")
        #expect(words.change(change(.lastClassMoved, ["from": "2026-12-01", "to": "2026-12-08"])) == "Last day of classes: Dec 1, 2026 → Dec 8, 2026")
        #expect(words.change(change(.lastClassMoved, ["to": "2026-12-08"])) == "Last day of classes: Dec 8, 2026")
        #expect(words.change(change(.breakAdded, ["kind": "reading_week", "start": "2026-10-26", "end": "2026-10-30"])) == "Reading week added: Oct 26, 2026 – Oct 30, 2026")
        #expect(words.change(change(.weekTodayChanges, ["to": "4"])) == "Today's week: Week unknown → Week 4")
        #expect(words.change(change(.phaseChanges, ["from_phase": "not_started", "to_phase": "teaching"])) == "Where the course is: not started → teaching")
        // None is left without words, in either language, whatever its params are.
        for language in [AppLanguage.english, .simplifiedChinese] {
            for code in ChangeCode.allCases {
                let text = self.words(language).change(change(code))
                #expect(!text.isEmpty && !text.contains("proposals."), "\(code)")
            }
        }
    }

    @Test("the sentences that send the student to the dates form call it what its button says")
    func namesTheForm() {
        for language in [AppLanguage.english, .simplifiedChinese] {
            let l10n = makeModel(language: language).0.l10n
            let button = l10n("mac.actions.setTermDates")
            #expect(l10n("mac.course.proposals.compareEstimate").contains(button))
            #expect(l10n("mac.course.proposals.staleNoNames").contains(button))
            #expect(l10n("mac.course.proposals.stale", ["materials": "Course outline"]).contains(button))
            for count in [1, 2] {
                #expect(l10n.plural("mac.course.dates.skippedOwnCalendar", count: count, ["courses": "DEMO205"]).contains(button))
            }
        }
    }

    @Test("what the materials don't show says the date and the week where it knows them; one kind is one line")
    func notShown() throws {
        func line(_ code: NotShownCode, segment: UInt32 = 0, date: String? = nil, end: String? = nil, week: UInt32? = nil, _ quotes: Int = 0) -> NotShown {
            let quote = DateEvidence(materialId: "m", title: "Course outline", locator: nil, quote: "No class.", url: nil, derived: false)
            return NotShown(code: code, segment: segment, date: date, end: end, week: week, evidence: Array(repeating: quote, count: quotes))
        }
        let words = words()
        func texts(_ lines: [NotShown], lost: [String] = []) -> [CourseProposalsText.NotShownLine] {
            words.notShown(proposal(notShown: lines, lostQuotesIn: lost))
        }
        #expect(texts([]).isEmpty)
        let lines = texts([
            line(.weekAfterBreak, date: "2026-10-26", end: "2026-10-30", week: 7), line(.weekAfterBreak, date: "2026-10-26", end: "2026-10-30"),
            line(.daysOff, 1), line(.lastClass), line(.daysOff, 2),
        ], lost: ["Course outline", "Lecture schedule"])
        #expect(lines.map(\.text) == [
            "Some quoted words can't be found in Course outline and Lecture schedule any more, so these dates may be out of date.",
            "The outline doesn't show which week number follows the break of Oct 26, 2026 – Oct 30, 2026. These dates go on with week 7.",
            "The outline doesn't show whether the break of Oct 26, 2026 – Oct 30, 2026 has a week number.",
            "The outline names days off that PageLamp couldn't match with these dates.",
            "The outline doesn't show when the last class is.",
        ])
        #expect(lines[3].evidence.count == 3)
        for code in NotShownCode.allCases {
            for line in texts([line(code), line(code, segment: 1, date: "2026-10-26", week: 3)]) {
                #expect(!line.text.contains("proposals."), "\(code)")
            }
        }
    }

    @Test("a question says every reason and what to do; an answer says what gives it and marks the one in force")
    func questions() throws {
        let words = words()
        let evidence = DateEvidence(materialId: "m", title: "Lecture schedule", locator: "p. 2", quote: "Week 1", url: nil, derived: false)
        let option = ProposalOption(
            date: "2026-10-19", end: "2026-10-23", label: "", evidence: [evidence], numbered: nil, firstWeekNumber: nil,
            sources: [.differsFromInstitutionCalendar], answer: "2026-10-19/2026-10-23"
        )
        let own = ProposalOption(date: "2026-10-12", end: nil, label: "", evidence: [], numbered: nil, firstWeekNumber: nil, sources: [], answer: "2026-10-12/2026-10-12")
        func question(now: String?, differ: Bool = false) -> ProposalQuestion {
            ProposalQuestion(
                key: "k", kind: .breakSpan, segment: 1, materialsDiffer: differ, codes: [.inconsistent, .differsFromInstitutionCalendar],
                options: [own, option], required: true, orNone: true, now: now, answers: []
            )
        }
        #expect(words.legend(question(now: nil)) == "Break (second part): These dates don't fit together. This differs from the university's calendar. Choose the one that's right.")
        #expect(words.legend(question(now: nil, differ: true)).hasSuffix("The materials give different dates for this. Which is right?"))
        #expect(words.answer(option, of: question(now: nil)) == "Oct 19, 2026 – Oct 23, 2026 — from Lecture schedule and the university's calendar")
        #expect(words.answer(own, of: question(now: own.answer)) == "Oct 12, 2026 — from the dates PageLamp worked out · Same as your dates now")
        #expect(words.noBreak(question(now: proposalNoBreak())) == "No break then · Same as your dates now")
        #expect(words.noBreak(question(now: own.answer)) == "No break then")
        #expect(words.source(evidence) == "Lecture schedule, p. 2")
        // Chinese sentences follow each other without a space.
        #expect(!self.words(.simplifiedChinese).legend(question(now: nil)).contains("。 "))
    }

    @Test("the picture of a term: its parts between the first and the last day, today only within it")
    func strip() throws {
        let term = CourseCalendar(
            segments: [TeachingSegment(firstClass: "2026-09-01", lastClass: "2026-11-10", firstWeekNumber: 1)],
            breaks: [CalendarBreak(kind: .holiday, span: DateSpan(start: "2026-10-12", end: "2026-10-12"), numbered: true, label: "")],
            examPeriod: DateSpan(start: "2026-11-30", end: "2026-12-10"), finalExamOn: nil, weeks: []
        )
        let strip = try #require(TermStrip(term, today: "2026-10-21", calendar: TestClock.calendar))
        #expect(strip.teaching.count == 1 && strip.teaching.first?.start == 0 && strip.teaching.first?.width == 0.7)
        #expect(strip.breaks.first?.start == 0.41 && strip.breaks.first?.width == 0.008)  // one day is still seen
        #expect(strip.exams?.start == 0.9 && abs((strip.exams?.width ?? 0) - 0.1) < 0.0001)
        #expect(strip.today == 0.5)
        #expect(TermStrip(term, today: "2027-01-01", calendar: TestClock.calendar)?.today == nil)
        let none = CourseCalendar(segments: [], breaks: [], examPeriod: nil, finalExamOn: nil, weeks: [])
        #expect(TermStrip(none, today: "2026-10-21", calendar: TestClock.calendar) == nil)
    }

    private func proposal(notShown: [NotShown], lostQuotesIn: [String]) -> CalendarProposal {
        let term = CourseCalendar(
            segments: [TeachingSegment(firstClass: "2026-09-01", lastClass: "2026-12-01", firstWeekNumber: 1)], breaks: [],
            examPeriod: nil, finalExamOn: nil, weeks: []
        )
        return CalendarProposal(
            id: 1, courseId: "c", origin: .scan, calendar: term, dates: [], conflicts: [], notShown: notShown, noFinalExam: [],
            dropped: [], lowQuality: false, passing: false, lostQuotesIn: lostQuotesIn, aiLabel: nil, resultingWeekToday: nil,
            resultingPhase: .unknown, changes: [], createdAt: TestClock.now
        )
    }
}
