// The performance probe's proposals mode (M-B2): the cards of a course's proposed dates, on the mock's
// own scenario for them. The Timeline with a card coming in, a question answered (what it changes comes
// in a moment later), "Edit…" opened and closed, Accept, and the page scrolled. Does nothing unless
// PAGELAMP_PERF_PROBE=proposals.

import AppKit
import SwiftUI
import PageLampKit
import PageLampModel

extension PerfProbe {
    /// The Timeline without a proposal, to compare with: a course of the usual mock data.
    func runTimeline(model: AppModel, toggles: Int) async -> [String: Any] {
        guard case .mock = model.dataMode else { return ["error": "needs mock data"] }
        await model.useMock(.demo)
        guard let course = model.courses.first?.course.id else { return ["error": "no course"] }
        model.inspectorShown = false
        model.ui(for: course).section = .week
        model.destination = .course(course)
        await sleep(1.5)
        var shown: [[String: Double]] = []
        var left: [[String: Double]] = []
        for _ in 0 ..< toggles {
            shown.append(await measure { model.ui(for: course).section = .timeline })
            left.append(await measure { model.ui(for: course).section = .week })
        }
        return ["show": Self.summarise(shown), "leave": Self.summarise(left)]
    }

    /// The page as it is with nobody touching it (the probe's own display link would wake the main
    /// thread every frame).
    private func rest() async -> [String: Any] {
        link?.isPaused = true
        defer { link?.isPaused = false }
        await sleep(2)
        return await idle(seconds: 30)
    }

    func runProposals(model: AppModel, view: NSView, toggles: Int) async -> [String: Any] {
        guard case .mock = model.dataMode else { return ["error": "needs mock data"] }
        var shown: [[String: Double]] = []
        var chosen: [[String: Double]] = []
        var opened: [[String: Double]] = []
        var closed: [[String: Double]] = []
        var accepted: [[String: Double]] = []
        var ownOpened: [[String: Double]] = []
        var course = ""
        for _ in 0 ..< toggles {
            // Accepting takes the card away: each round starts from the scenario's again.
            await model.useMock(.proposals)
            guard let first = model.courses.first?.course.id else { return ["error": "no course"] }
            course = first
            model.inspectorShown = false
            model.ui(for: course).section = .week
            model.destination = .course(course)
            await sleep(1.5)
            guard let detail = model.shownCourse, let card = detail.proposals.cards.first else { return ["error": "no proposal"] }
            shown.append(await measure { model.ui(for: course).section = .timeline })
            guard let question = card.card.questions.first(where: { !$0.required }) else { return ["error": "no question"] }
            for option in question.options.dropFirst() {
                chosen.append(await measure { card.choose(option.answer, for: question, using: model) })
            }
            opened.append(await measure(for: 1.2, watchWindows: true) { detail.editProposal(card, in: model) })
            closed.append(await measure(watchWindows: true) { detail.dates.closeForm(using: model) })
            for question in card.card.questions where question.required { card.choose(question.options[0].answer, for: question, using: model) }
            await sleep(1)
            accepted.append(await measure(for: 1.2) { Task { await detail.acceptProposal(card, in: model) } })
            await sleep(0.5)
            // The course's own form over the same dates, a break among them: what "Edit…" compares with.
            ownOpened.append(await measure(for: 1.2, watchWindows: true) { detail.showDatesForm(in: model) })
            detail.dates.closeForm(using: model)
            await sleep(1)
        }
        await model.useMock(.proposals)
        return [
            "timeline": Self.summarise(shown), "choose": Self.summarise(chosen),
            "editOpen": Self.summarise(opened), "editClose": Self.summarise(closed),
            "accept": Self.summarise(accepted), "ownDatesOpen": Self.summarise(ownOpened),
            "scroll": await runScroll(model: model, view: view, courseId: course, toggles: toggles),
            "idle": await rest(),
        ]
    }
}
