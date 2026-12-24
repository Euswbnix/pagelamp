// The course's proposed dates on its Timeline (M-B2): each found by a scan, read by a model or sent
// by the student's AI app, and counting only once accepted. Every rule is the core's
// (`proposal_card`): which questions a proposal asks, what is chosen, whether Accept waits, and the
// dates it sends. These models hold what the student clicked, ask the facade what accepting would
// change, and run Accept and Dismiss. "Edit…" is the dates form (`CourseDatesModel`).

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class CourseProposalsModel {
    public let courseId: String
    /// The proposals waiting, in the facade's order (one being edited stays, also when it was
    /// decided elsewhere meanwhile).
    public private(set) var cards: [ProposalCardModel] = []
    /// The calendar in force, for "The syllabus has changed" (`stale`).
    public private(set) var accepted: AcceptedCalendar?
    /// Why the proposals couldn't be read; the last ones read stay.
    public private(set) var readFailure: PageLampFailure?
    /// One was decided elsewhere (the command line, a newer reading) before Accept or Dismiss here:
    /// its card went, and this says why.
    public private(set) var goneFailure: PageLampFailure?
    /// Counts the cards that went (accepted, dismissed, saved from their form, decided elsewhere):
    /// VoiceOver goes on from `goesOn` then.
    public private(set) var gone = 0
    /// The last card that went was saved from its form, which closes with it.
    public private(set) var wentWithForm = false

    /// Where VoiceOver goes on once a card went.
    public enum GoesOn: Sendable {
        /// The section's heading, with the next card below it.
        case proposals
        /// No card is left: "Where this course is now", which has the new dates.
        case timeline
    }

    public var goesOn: GoesOn { cards.isEmpty ? .timeline : .proposals }

    /// Accepted or dismissed here: a read begun before that may still bring them.
    @ObservationIgnored private var decided: Set<Int64> = []
    /// The service the cards came from: another one (Debug ▸ Data Source) starts them over, its
    /// proposals can have the same numbers.
    @ObservationIgnored private var service = -1

    public init(courseId: String) {
        self.courseId = courseId
    }

    /// Shows what a read found, all in this one change. A card keeps the student's answers; the one
    /// in the dates form stays as it was when the form opened (`editing`), because the dates there
    /// are the student's own. Where a proposal changed under the student's answers, what they bring is
    /// worked out again.
    func land(_ result: CourseLoadable<CourseCalendarView>, editing: Int64?, using model: AppModel) {
        if service != model.serviceGeneration {
            service = model.serviceGeneration
            decided = []
            if !cards.isEmpty { cards = [] }
            if goneFailure != nil { goneFailure = nil }
        }
        switch result {
        case .loading:
            return
        case .failed(let failure):
            if readFailure != failure { readFailure = failure }
        case .loaded(let view):
            if readFailure != nil { readFailure = nil }
            if accepted != view.accepted { accepted = view.accepted }
            let waiting = view.proposals.filter { !decided.contains($0.id) }
            var next: [ProposalCardModel] = []
            if let editing, !waiting.contains(where: { $0.id == editing }), let card = card(editing) { next.append(card) }
            for proposal in waiting {
                guard let card = card(proposal.id) else {
                    next.append(ProposalCardModel(proposal, inForce: view.accepted?.calendar))
                    continue
                }
                if proposal.id != editing { card.update(proposal, inForce: view.accepted?.calendar, using: model.service) }
                next.append(card)
            }
            if next.map(\.id) != cards.map(\.id) { cards = next }
        }
    }

    public func card(_ id: Int64) -> ProposalCardModel? {
        cards.first { $0.id == id }
    }

    /// Accept: the dates count from now on, with the student's choices in them. One decided
    /// elsewhere (the command line, a newer reading) goes too, and the failure says so.
    /// `done`: once the facade has it, before the course is read again (the page's line).
    public func accept(_ card: ProposalCardModel, using model: AppModel, done: () -> Void = {}) async {
        guard card.begin(.accepting) else { return }
        goneFailure = nil
        do throws(PageLampFailure) {
            _ = try await model.service.acceptCalendarProposal(proposalId: card.id, edits: card.card.edits)
        } catch {
            await failed(card, error, using: model)
            return
        }
        model.datesUndo.datesChanged([courseId])
        done()
        await decide(card, using: model)
    }

    public func dismiss(_ card: ProposalCardModel, using model: AppModel, done: () -> Void = {}) async {
        guard card.begin(.dismissing) else { return }
        goneFailure = nil
        do throws(PageLampFailure) {
            try await model.service.dismissCalendarProposal(proposalId: card.id)
        } catch {
            await failed(card, error, using: model)
            return
        }
        done()
        await decide(card, using: model)
    }

    /// The dates form saved this proposal's dates as the student's own: its card goes at once, as
    /// with Accept.
    func settle(_ id: Int64) {
        decided.insert(id)
        remove(id, withForm: true)
    }

    /// The card goes at once and the course is read again after it: the page with its new dates (the
    /// sidebar's row, the header, the Timeline) is a change of its own, and drawing both in one held a
    /// frame for about 40 ms.
    private func decide(_ card: ProposalCardModel, using model: AppModel) async {
        decided.insert(card.id)
        remove(card.id)
        await model.refresh()
        card.end()
    }

    private func failed(_ card: ProposalCardModel, _ error: PageLampFailure, using model: AppModel) async {
        card.end(failure: error)
        guard error.kind == .notFound else { return }
        decided.insert(card.id)
        goneFailure = error
        remove(card.id)
        await model.refresh()
    }

    /// The line about a proposal that was decided elsewhere goes.
    public func dismissGoneFailure() {
        goneFailure = nil
    }

    private func remove(_ id: Int64, withForm: Bool = false) {
        if cards.contains(where: { $0.id == id }) { cards.removeAll { $0.id == id } }
        wentWithForm = withForm
        gone += 1
    }
}

/// One proposal's card: the student's answers to its questions, and what accepting would change with
/// them.
@Observable @MainActor
public final class ProposalCardModel: Identifiable {
    /// Why Accept waits for the student (`card.chooseFirst`, `card.chosenDontFit`).
    public enum Held: Equatable, Sendable {
        /// A question without a default has no answer yet.
        case chooseFirst
        /// The dates chosen can't stand together: accepting them would be refused.
        case chosenDontFit
    }

    public enum Work: Equatable, Sendable {
        case accepting
        case dismissing
    }

    public nonisolated let id: Int64
    public private(set) var proposal: CalendarProposal
    /// The core's card for the proposal, the dates in force and the answers.
    public private(set) var card: ProposalCard
    /// What accepting would bring: the proposal's own, or with the student's choices once the facade
    /// has worked them out (until then the last one's; where it couldn't, the proposal's own).
    public private(set) var after: ProposalPreview
    /// The facade is working out what the last choice changes.
    public private(set) var checking = false
    public private(set) var work: Work?
    /// Why the last Accept or Dismiss failed; gone with the next one and with a new answer.
    public private(set) var failure: PageLampFailure?
    /// Counts the failures: VoiceOver hears the same one again.
    public private(set) var failures = 0

    private var refused = false
    @ObservationIgnored private var inForce: CourseCalendar?
    /// The last answer to each question, with every answer it took then.
    @ObservationIgnored private var answers: [String: ProposalAnswer] = [:]
    @ObservationIgnored private var previews = 0

    init(_ proposal: CalendarProposal, inForce: CourseCalendar?) {
        id = proposal.id
        self.proposal = proposal
        self.inForce = inForce
        card = proposalCard(proposal: proposal, inForce: inForce, answers: [])
        after = Self.own(proposal)
    }

    public var held: Held? {
        card.unanswered ? .chooseFirst : refused ? .chosenDontFit : nil
    }

    /// Accept does nothing now.
    public var acceptWaits: Bool { work != nil || checking || held != nil }

    /// The answer chosen for a question: the student's, or the proposal's own where it has a default.
    public func value(of question: ProposalQuestion) -> String? {
        guard let index = card.questions.firstIndex(where: { $0.key == question.key }), card.values.indices.contains(index) else { return nil }
        return card.values[index]
    }

    /// The student chose `answer` for `question`: it counts everywhere in the card.
    public func choose(_ answer: String, for question: ProposalQuestion, using model: AppModel) {
        guard work == nil, value(of: question) != answer else { return }
        answers[question.key] = ProposalAnswer(key: question.key, answer: answer, among: question.answers)
        failure = nil
        work(outWith: model.service)
    }

    /// Read again with other dates or questions: the answers that still hold stay, and what they bring
    /// is worked out again.
    func update(_ proposal: CalendarProposal, inForce: CourseCalendar?, using service: any PageLampService) {
        guard proposal != self.proposal || inForce != self.inForce else { return }
        let own = after == Self.own(self.proposal)
        self.proposal = proposal
        self.inForce = inForce
        if own { after = Self.own(proposal) }
        work(outWith: service)
    }

    func begin(_ work: Work) -> Bool {
        guard self.work == nil, work == .dismissing || !acceptWaits else { return false }
        self.work = work
        failure = nil
        return true
    }

    func end(failure: PageLampFailure? = nil) {
        work = nil
        guard let failure else { return }
        self.failure = failure
        failures += 1
    }

    /// The card for the answers now, and (where they choose other dates) what the facade says they
    /// bring. The latest call counts: an earlier one's answer that comes later is dropped, also when
    /// the dates are the proposal's own again and nothing is asked.
    private func work(outWith service: any PageLampService) {
        let card = proposalCard(proposal: proposal, inForce: inForce, answers: Array(answers.values))
        if card != self.card { self.card = card }
        previews += 1
        let preview = previews
        refused = false
        guard let edits = card.edits else {
            checking = false
            after = Self.own(proposal)
            return
        }
        checking = true
        Task {
            let result: Result<ProposalPreview, PageLampFailure>
            do throws(PageLampFailure) {
                result = .success(try await service.previewCalendarProposal(proposalId: id, edits: edits))
            } catch {
                result = .failure(error)
            }
            guard preview == previews else { return }
            switch result {
            case .success(let bring): if after != bring { after = bring }
            case .failure(let failure):
                // The last choice's dates don't stand under this one.
                after = Self.own(proposal)
                // Only a refusal of the dates holds Accept back; anything else Accept itself will say.
                refused = failure.kind == .invalid
            }
            checking = false
        }
    }

    private static func own(_ proposal: CalendarProposal) -> ProposalPreview {
        ProposalPreview(
            calendar: proposal.calendar, resultingWeekToday: proposal.resultingWeekToday,
            resultingPhase: proposal.resultingPhase, changes: proposal.changes
        )
    }
}
