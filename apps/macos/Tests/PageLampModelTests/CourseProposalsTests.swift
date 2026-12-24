// The cards of a course's proposed dates as models: the student's answers, what accepting would
// change with them, Accept, Dismiss and "Edit…". The rules of the card itself are tested in the core
// (proposal_card_tests.rs).

import Foundation
import PageLampKit
import PageLampModel
import Testing

/// Over the mock: the next preview held, or every one refused.
private struct PreviewDouble: ForwardingService {
    actor Seen {
        private(set) var asked: [CourseDatesInput?] = []
        private(set) var refuses = false
        func ask(_ edits: CourseDatesInput?) -> Bool {
            asked.append(edits)
            return refuses
        }
        func refuse(_ refuses: Bool) { self.refuses = refuses }
    }

    let base: any PageLampService
    let hold: CallHold
    let seen: Seen

    func previewCalendarProposal(proposalId: Int64, edits: CourseDatesInput?) async throws(PageLampFailure) -> ProposalPreview {
        let refuses = await seen.ask(edits)
        if let failure = await hold.pass() { throw failure }
        if refuses { throw PageLampFailure(kind: .invalid, message: "These dates don't fit together.") }
        return try await base.previewCalendarProposal(proposalId: proposalId, edits: edits)
    }
}

/// Over the mock: the next read of a course's proposals held, before it reads or once it has.
private struct ReadDouble: ForwardingService {
    let base: any PageLampService
    let hold: CallHold
    var afterReading = false

    func courseCalendar(course: String) async throws(PageLampFailure) -> CourseCalendarView {
        let early: CourseCalendarView? = if afterReading { try await base.courseCalendar(course: course) } else { nil }
        if let failure = await hold.pass() { throw failure }
        if let early { return early }
        return try await base.courseCalendar(course: course)
    }
}

/// Over the mock: the next Accept, Dismiss or Save of a proposal fails with what its hold is armed with.
private struct FailingDouble: ForwardingService {
    let base: any PageLampService
    let hold: CallHold

    func acceptCalendarProposal(proposalId: Int64, edits: CourseDatesInput?) async throws(PageLampFailure) -> CourseCalendarView {
        if let failure = await hold.pass() { throw failure }
        return try await base.acceptCalendarProposal(proposalId: proposalId, edits: edits)
    }

    func dismissCalendarProposal(proposalId: Int64) async throws(PageLampFailure) {
        if let failure = await hold.pass() { throw failure }
        try await base.dismissCalendarProposal(proposalId: proposalId)
    }

    func saveProposalDates(proposalId: Int64, dates: CourseDatesInput) async throws(PageLampFailure) -> CourseCalendarView {
        if let failure = await hold.pass() { throw failure }
        return try await base.saveProposalDates(proposalId: proposalId, dates: dates)
    }
}

@Suite("A course's proposed dates") @MainActor
struct CourseProposalsTests {
    private func page(_ code: String, wrap: (MockService) -> any PageLampService = { $0 }) async throws -> (AppModel, MockService, CourseDetailModel) {
        let (model, mock) = makeModel(scenario: .proposals, wrap: wrap)
        await model.refresh()
        let course = try #require(model.courses.first { $0.course.code == code })
        let detail = CourseDetailModel(courseId: course.course.id)
        model.shownCourse = detail
        await detail.loadAll(using: model)
        return (model, mock, detail)
    }

    /// A proposal in which nothing is in doubt: the scan's.
    private func certain(_ mock: MockService) async throws -> CalendarProposal {
        let course = try #require(try await mock.listCourses().first { $0.course.code == "DEMO205" })
        return try #require(try await mock.courseCalendar(course: course.course.id).proposals.first)
    }

    private func settled(_ card: ProposalCardModel) async {
        for _ in 0 ..< 200 where card.checking { try? await Task.sleep(for: .milliseconds(5)) }
    }

    @Test("a proposal with nothing to choose is accepted as it is; its card goes and its dates count")
    func acceptsAsItIs() async throws {
        let (model, mock, detail) = try await page("DEMO205")
        let card = try #require(detail.proposals.cards.first)
        #expect(card.card.questions.isEmpty && card.held == nil && !card.acceptWaits)
        #expect(card.after.changes == card.proposal.changes)
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.cards.isEmpty && detail.proposals.gone == 1)
        #expect(detail.dates.outcome == .proposalAccepted)
        #expect(detail.proposals.accepted?.id == card.id)
        #expect(try await mock.courseCalendar(course: detail.courseId).proposals.isEmpty)
    }

    @Test("the card goes and the page says so as soon as Accept is through; the course is read again after it")
    func goesAtOnce() async throws {
        let hold = CallHold()
        let (model, _, detail) = try await page("DEMO205") { ReadDouble(base: $0, hold: hold) }
        let card = try #require(detail.proposals.cards.first)
        let before = detail.proposals.accepted
        await hold.arm()
        let accepting = Task { await detail.acceptProposal(card, in: model) }
        await hold.waitUntilHeld()
        #expect(detail.proposals.cards.isEmpty && detail.proposals.gone == 1)
        #expect(detail.dates.outcome == .proposalAccepted)
        #expect(detail.proposals.accepted == before)  // not read yet
        await hold.release()
        await accepting.value
        #expect(detail.proposals.cards.isEmpty && detail.proposals.gone == 1)
        #expect(detail.proposals.accepted?.id == card.id)
    }

    @Test("Save in Edit…: the card goes, the form closes and the page says so before the course is read again")
    func savesAtOnce() async throws {
        let hold = CallHold()
        let (model, _, detail) = try await page("DEMO205") { ReadDouble(base: $0, hold: hold) }
        let card = try #require(detail.proposals.cards.first)
        #expect(detail.proposals.goesOn == .proposals)
        detail.editProposal(card, in: model)
        let draft = try #require(detail.dates.draft)
        let typed = try #require(draft.lastClass.flatMap { IsoDate.date(from: $0, calendar: TestClock.calendar) }).addingTimeInterval(86_400)
        draft.lastClass = IsoDate.string(from: typed, calendar: TestClock.calendar)
        await hold.arm(failing: PageLampFailure(kind: .internal, message: "The database is locked."))
        let saving = Task { await detail.dates.save(using: model, undoManager: nil) }
        await hold.waitUntilHeld()
        #expect(detail.proposals.cards.isEmpty && detail.dates.draft == nil)
        #expect(detail.dates.outcome == .proposalAccepted)
        #expect(detail.proposals.gone == 1 && detail.proposals.wentWithForm && detail.proposals.goesOn == .timeline)
        // Also when that read fails: no card stands there with nothing behind it.
        await hold.release()
        await saving.value
        #expect(detail.proposals.cards.isEmpty && detail.proposals.readFailure != nil)
        #expect(detail.dates.outcome == .proposalAccepted)
        #expect(model.course(id: detail.courseId)?.timeline.term.studentEnd == draft.lastClass)
        await detail.loadProposals(using: model)
        #expect(detail.proposals.cards.isEmpty && detail.proposals.readFailure == nil)
    }

    @Test("a read begun before Accept that comes after it doesn't bring the card back")
    func earlierRead() async throws {
        let hold = CallHold()
        let (model, _, detail) = try await page("DEMO205") { ReadDouble(base: $0, hold: hold, afterReading: true) }
        let card = try #require(detail.proposals.cards.first)
        // The course is gone from the model's sight for the read after Accept: only the earlier one lands.
        await hold.arm()
        let earlier = Task { await detail.loadProposals(using: model) }
        await hold.waitUntilHeld()
        model.shownCourse = nil
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.cards.isEmpty)
        await hold.release()
        await earlier.value
        #expect(detail.proposals.cards.isEmpty)
    }

    @Test("Accept may be the page's tinted action only for one card that nothing holds back")
    func tintCandidate() async throws {
        func candidates(_ detail: CourseDetailModel, _ cards: [ProposalCardModel], _ model: AppModel) throws -> [PrimaryActionCandidate] {
            let summary = try #require(model.course(id: detail.courseId))
            return CourseDetailModel.primaryActionCandidates(source: nil, timeline: summary.timeline, proposals: cards)
        }
        let hold = CallHold()
        let (model, _, simple) = try await page("DEMO205") { FailingDouble(base: $0, hold: hold) }
        let card = try #require(simple.proposals.cards.first)
        #expect(try candidates(simple, [card], model).first == .acceptProposal(card.id))
        // While it is accepted its button does nothing, and none is tinted in its stead.
        await hold.arm()
        let accepting = Task { await simple.acceptProposal(card, in: model) }
        await hold.waitUntilHeld()
        #expect(card.work == .accepting)
        let unknown = try #require(model.courses.first { CourseDetailModel.needsTermDates($0.timeline) }).timeline
        #expect(CourseDetailModel.primaryActionCandidates(source: nil, timeline: unknown, proposals: []) == [.setTermDates])
        #expect(CourseDetailModel.primaryActionCandidates(source: nil, timeline: unknown, proposals: [card]).isEmpty)
        await hold.release()
        await accepting.value
        #expect(try !candidates(simple, [card, card], model).contains(.acceptProposal(card.id)))
        #expect(try !candidates(simple, [], model).contains(.acceptProposal(card.id)))
        let (other, _, asking) = try await page("DEMO101")
        let waits = try #require(asking.proposals.cards.first)
        #expect(waits.held == .chooseFirst)
        #expect(try !candidates(asking, [waits], other).contains(.acceptProposal(waits.id)))
    }

    @Test("Accept waits for each question without a default; the choices are what it sends and what the card shows")
    func waitsForChoices() async throws {
        let (model, _, detail) = try await page("DEMO101")
        let card = try #require(detail.proposals.cards.first)
        let required = card.card.questions.filter(\.required)
        #expect(required.count == 2)  // the break, the day of the final exam
        #expect(card.held == .chooseFirst && card.acceptWaits)
        #expect(required.allSatisfy { card.value(of: $0) == nil })
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.cards.count == 1)  // it did nothing

        for question in required { card.choose(question.options[1].answer, for: question, using: model) }
        #expect(card.checking && card.acceptWaits)
        await settled(card)
        #expect(card.held == nil && !card.acceptWaits)
        #expect(card.card.edits?.finalExamOn == required.first { $0.kind == .finalExam }?.options[1].date)
        #expect(card.after.calendar.breaks.first?.span.start == required.first { $0.kind == .breakSpan }?.options[1].date)
        let sent = card.card.edits
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.accepted?.calendar.finalExamOn == sent?.finalExamOn)
        #expect(detail.proposals.cards.isEmpty)
    }

    @Test("what the latest choice brings counts, also when an earlier one's answer comes last")
    func latestPreviewCounts() async throws {
        let (hold, seen) = (CallHold(), PreviewDouble.Seen())
        let (model, _, detail) = try await page("DEMO101") { PreviewDouble(base: $0, hold: hold, seen: seen) }
        await hold.arm()
        let card = try #require(detail.proposals.cards.first)
        let first = try #require(card.card.questions.first { $0.kind == .firstClass })
        card.choose(first.options[1].answer, for: first, using: model)
        await hold.waitUntilHeld()
        card.choose(first.options[2].answer, for: first, using: model)
        await settled(card)
        #expect(card.after.calendar.segments.first?.firstClass == first.options[2].date)
        await hold.release()
        try? await Task.sleep(for: .milliseconds(50))
        #expect(card.after.calendar.segments.first?.firstClass == first.options[2].date && !card.checking)
        // Back to the proposal's own: nothing to ask, its own changes again.
        card.choose(first.options[0].answer, for: first, using: model)
        #expect(!card.checking && card.after.calendar == card.proposal.calendar)
        #expect(await seen.asked.count == 2)
    }

    @Test("dates that can't stand together hold Accept back until another choice")
    func refusedChoices() async throws {
        let (hold, seen) = (CallHold(), PreviewDouble.Seen())
        let (model, _, detail) = try await page("DEMO101") { PreviewDouble(base: $0, hold: hold, seen: seen) }
        let card = try #require(detail.proposals.cards.first)
        for question in card.card.questions where question.required { card.choose(question.options[0].answer, for: question, using: model) }
        await settled(card)
        #expect(card.held == nil)
        await seen.refuse(true)
        let first = try #require(card.card.questions.first { $0.kind == .firstClass })
        card.choose(first.options[1].answer, for: first, using: model)
        await settled(card)
        #expect(card.held == .chosenDontFit && card.acceptWaits)
        #expect(card.after.calendar == card.proposal.calendar)  // not the last choice's
        await seen.refuse(false)
        card.choose(first.options[2].answer, for: first, using: model)
        await settled(card)
        #expect(card.held == nil && !card.acceptWaits)
        #expect(card.after.calendar.segments.first?.firstClass == first.options[2].date)
        // Not worked out for another reason: that says nothing about the dates, Accept itself will.
        await hold.arm(failing: PageLampFailure(kind: .internal, message: "The database is locked."))
        card.choose(first.options[1].answer, for: first, using: model)
        await hold.waitUntilHeld()
        #expect(card.checking && card.acceptWaits)
        await hold.release()
        await settled(card)
        #expect(card.held == nil && !card.acceptWaits)
        #expect(card.after.calendar == card.proposal.calendar)
    }

    @Test("a sync that brings another date to a question asks it again; the other answers stay")
    func asksAgain() async throws {
        let (model, mock, detail) = try await page("DEMO101")
        let card = try #require(detail.proposals.cards.first)
        for question in card.card.questions where question.required { card.choose(question.options[0].answer, for: question, using: model) }
        await settled(card)
        #expect(card.held == nil)
        await mock.changeProposal(card.id) { old in
            let more = old.conflicts.map { conflict in
                CalendarConflict(code: conflict.code, kind: conflict.kind, segment: conflict.segment, options: conflict.options + [
                    AlternativeDate(date: "2027-03-01", end: "2027-03-05", label: "", evidence: [], numbered: nil, firstWeekNumber: nil),
                ])
            }
            return old.with(conflicts: more)
        }
        await model.refresh()
        #expect(detail.proposals.cards.first === card)
        let asked = card.card.questions.filter { $0.required && card.value(of: $0) == nil }
        #expect(asked.map(\.kind) == [.breakSpan])
        #expect(card.held == .chooseFirst)
    }

    @Test("the proposal changes and asks nothing any more: what was refused or on its way for the old answers counts no longer")
    func ownDatesAgain() async throws {
        let (hold, seen) = (CallHold(), PreviewDouble.Seen())
        let (model, mock, detail) = try await page("DEMO101") { PreviewDouble(base: $0, hold: hold, seen: seen) }
        let card = try #require(detail.proposals.cards.first)
        for question in card.card.questions where question.required { card.choose(question.options[0].answer, for: question, using: model) }
        await settled(card)
        let first = try #require(card.card.questions.first { $0.kind == .firstClass })
        await seen.refuse(true)
        card.choose(first.options[1].answer, for: first, using: model)
        await settled(card)
        #expect(card.held == .chosenDontFit)
        // One more preview, still on its way as the sync comes.
        await seen.refuse(false)
        await hold.arm()
        card.choose(first.options[2].answer, for: first, using: model)
        await hold.waitUntilHeld()
        let certain = try await certain(mock)
        await mock.changeProposal(card.id) { $0.with(datesOf: certain) }
        await model.refresh()
        #expect(card.card.questions.isEmpty && card.card.edits == nil)
        #expect(card.held == nil && !card.checking && !card.acceptWaits)
        #expect(card.after.calendar == card.proposal.calendar)
        await hold.release()
        try? await Task.sleep(for: .milliseconds(30))
        #expect(card.after.calendar == card.proposal.calendar && !card.checking)
    }

    @Test("refused dates hold nothing back once the proposal changed so that they are its own")
    func refusedThenOwn() async throws {
        let (hold, seen) = (CallHold(), PreviewDouble.Seen())
        let (model, mock, detail) = try await page("DEMO101") { PreviewDouble(base: $0, hold: hold, seen: seen) }
        let card = try #require(detail.proposals.cards.first)
        await seen.refuse(true)
        for question in card.card.questions where question.required { card.choose(question.options[0].answer, for: question, using: model) }
        let first = try #require(card.card.questions.first { $0.kind == .firstClass })
        card.choose(first.options[1].answer, for: first, using: model)
        await settled(card)
        #expect(card.held == .chosenDontFit)
        let certain = try await certain(mock)
        await mock.changeProposal(card.id) { $0.with(datesOf: certain) }
        await model.refresh()
        #expect(card.card.edits == nil && card.held == nil && !card.acceptWaits)
    }

    @Test("Try Again on the proposals works out again what the answers bring, as every read does")
    func tryAgainWorksItOut() async throws {
        let (hold, seen) = (CallHold(), PreviewDouble.Seen())
        let (model, mock, detail) = try await page("DEMO101") { PreviewDouble(base: $0, hold: hold, seen: seen) }
        let card = try #require(detail.proposals.cards.first)
        let first = try #require(card.card.questions.first { $0.kind == .firstClass })
        for question in card.card.questions { card.choose(question.options[1].answer, for: question, using: model) }
        await settled(card)
        let asked = await seen.asked.count
        await mock.changeProposal(card.id) { $0.with(conflicts: []) }  // the break isn't in doubt any more
        await detail.loadProposals(using: model)
        #expect(card.card.questions.count == 2 && card.card.edits != nil)
        await settled(card)
        #expect(await seen.asked.count == asked + 1)
        #expect(card.after.calendar.segments.first?.firstClass == first.options[1].date && card.held == nil)
    }

    @Test("when Accept, Dismiss or Save fails, the card stays with its answers, the form with what was typed, and each can be tried again")
    func failures() async throws {
        let hold = CallHold()
        let (model, _, detail) = try await page("DEMO101") { FailingDouble(base: $0, hold: hold) }
        let card = try #require(detail.proposals.cards.first)
        for question in card.card.questions { card.choose(question.options[1].answer, for: question, using: model) }
        await settled(card)
        let answers = card.card.questions.map { card.value(of: $0) }
        #expect(answers == card.card.questions.map(\.options[1].answer) && !card.acceptWaits)
        let failure = PageLampFailure(kind: .busy, message: "Another PageLamp is syncing.")
        func failed(_ run: @escaping @MainActor () async -> Void) async {
            await hold.arm(failing: failure)
            let running = Task { await run() }
            await hold.waitUntilHeld()
            await hold.release()
            await running.value
        }
        await failed { await detail.acceptProposal(card, in: model) }
        #expect(detail.proposals.cards.first === card && card.failure == failure && card.failures == 1)
        #expect(card.work == nil && !card.acceptWaits)
        await failed { await detail.dismissProposal(card, in: model) }
        #expect(detail.proposals.cards.first === card && card.failures == 2)
        #expect(card.card.questions.map { card.value(of: $0) } == answers)
        #expect(detail.proposals.goneFailure == nil && detail.proposals.gone == 0 && detail.dates.outcome == nil)
        detail.editProposal(card, in: model)
        let draft = try #require(detail.dates.draft)
        draft.examsEnd = "2026-12-23"
        await failed { await detail.dates.save(using: model, undoManager: nil) }
        #expect(detail.dates.draft === draft && draft.examsEnd == "2026-12-23")
        #expect(detail.dates.saveFailure == failure && detail.dates.outcome == nil && detail.proposals.gone == 0)
        detail.dates.closeForm(using: model)
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.cards.isEmpty && detail.dates.outcome == .proposalAccepted)
        #expect(detail.proposals.accepted?.calendar.segments.first?.firstClass == card.card.questions.first { $0.kind == .firstClass }?.options[1].date)
    }

    @Test("one decided elsewhere goes when Accept finds out, and the page says why")
    func decidedElsewhere() async throws {
        let (model, mock, detail) = try await page("DEMO205")
        let card = try #require(detail.proposals.cards.first)
        await mock.decideElsewhere(proposal: card.id)
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.cards.isEmpty)
        #expect(detail.proposals.goneFailure?.kind == .notFound)
        #expect(detail.dates.outcome == nil)
        detail.proposals.dismissGoneFailure()
        #expect(detail.proposals.goneFailure == nil)
    }

    @Test("another data source starts the cards over, also one whose proposals have the same numbers")
    func anotherSource() async throws {
        let (model, _, detail) = try await page("DEMO205")
        let card = try #require(detail.proposals.cards.first)
        await detail.acceptProposal(card, in: model)
        #expect(detail.proposals.cards.isEmpty)
        await model.useMock(.proposals)
        let again = try #require(detail.proposals.cards.first)
        #expect(again.id == card.id && again !== card)
        await model.useMock(.demo)
        #expect(detail.proposals.cards.isEmpty && detail.proposals.accepted == nil)
    }

    @Test("Dismiss takes the card away and changes no dates")
    func dismisses() async throws {
        let (model, _, detail) = try await page("DEMO101")
        let before = model.course(id: detail.courseId)?.timeline.term
        let card = try #require(detail.proposals.cards.first)
        await detail.dismissProposal(card, in: model)  // also with questions open
        #expect(detail.proposals.cards.isEmpty && detail.dates.outcome == .proposalDismissed)
        #expect(model.course(id: detail.courseId)?.timeline.term == before)
    }

    @Test("Edit… starts from the answers; what is typed stays through a sync and is saved as the student's own")
    func edits() async throws {
        let (model, mock, detail) = try await page("DEMO101")
        let card = try #require(detail.proposals.cards.first)
        let first = try #require(card.card.questions.first { $0.kind == .firstClass })
        card.choose(first.options[1].answer, for: first, using: model)
        await settled(card)
        detail.editProposal(card, in: model)
        let draft = try #require(detail.dates.draft)
        #expect(draft.firstClass == first.options[1].date && draft.proposal != nil)
        #expect(draft.proposal?.examDays.count == 2)  // the day of the final exam is asked here too
        draft.finalExamOn = draft.proposal?.examDays.first
        // Meanwhile a sync changes the proposal, then the command line decides it.
        await mock.changeProposal(card.id) { $0.with(conflicts: []) }
        await model.refresh()
        #expect(detail.dates.draft === draft && card.card.questions.contains { $0.kind == .breakSpan })
        await mock.decideElsewhere(proposal: card.id)
        await model.refresh()
        #expect(detail.dates.draft === draft && detail.proposals.cards.count == 1)
        await detail.dates.save(using: model, undoManager: nil)
        #expect(detail.dates.draft == nil && detail.proposals.cards.isEmpty)
        #expect(detail.dates.outcome == .proposalAccepted)
        #expect(model.course(id: detail.courseId)?.timeline.term.studentStart == first.options[1].date)
    }

    @Test("a form closed without saving goes back to the card, or to none where it was decided meanwhile")
    func closesTheForm() async throws {
        let (model, mock, detail) = try await page("DEMO205")
        let card = try #require(detail.proposals.cards.first)
        detail.editProposal(card, in: model)
        detail.dates.closeForm(using: model)
        #expect(detail.dates.editedProposal == nil && detail.proposals.cards.count == 1)
        detail.editProposal(card, in: model)
        await mock.decideElsewhere(proposal: card.id)
        detail.dates.closeForm(using: model)
        for _ in 0 ..< 200 where !detail.proposals.cards.isEmpty { try? await Task.sleep(for: .milliseconds(5)) }
        #expect(detail.proposals.cards.isEmpty)
        // The course's own form after it: no proposal's.
        await detail.dates.openForm(using: model)
        #expect(detail.dates.draft?.proposal == nil && detail.dates.editedProposal == nil)
    }
}

extension CalendarProposal {
    /// The same proposal with another one's dates, as a sync that read a clearer outline brings it.
    fileprivate func with(datesOf other: CalendarProposal) -> CalendarProposal {
        CalendarProposal(
            id: id, courseId: courseId, origin: origin, calendar: other.calendar, dates: other.dates, conflicts: other.conflicts, notShown: other.notShown,
            noFinalExam: other.noFinalExam, dropped: other.dropped, lowQuality: lowQuality, passing: passing, lostQuotesIn: other.lostQuotesIn,
            aiLabel: aiLabel, resultingWeekToday: resultingWeekToday, resultingPhase: resultingPhase, changes: changes, createdAt: createdAt
        )
    }

    /// The same proposal with other conflicts, as a sync brings it.
    fileprivate func with(conflicts: [CalendarConflict]) -> CalendarProposal {
        CalendarProposal(
            id: id, courseId: courseId, origin: origin, calendar: calendar, dates: dates, conflicts: conflicts, notShown: notShown,
            noFinalExam: noFinalExam, dropped: dropped, lowQuality: lowQuality, passing: passing, lostQuotesIn: lostQuotesIn,
            aiLabel: aiLabel, resultingWeekToday: resultingWeekToday, resultingPhase: resultingPhase, changes: changes, createdAt: createdAt
        )
    }
}
