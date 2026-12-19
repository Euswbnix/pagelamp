// The question whether a course's materials may be shared with an AI service, before an
// explanation by a model in the cloud (question (b), design D37): asked by whichever button would
// start the run, about what that run would send; an answer is saved and starts nothing; what it
// says, and to whom the text would go.

import Foundation
import PageLamp
import PageLampKit
@testable import PageLampModel
import Testing

private let en = L10n(locale: Locale(identifier: "en_US"), table: .app)
private let zh = L10n(locale: Locale(identifier: "zh-Hans_CN"), table: .app)

private func mock(
    _ scenario: MockScenario = .aiKey, answer: MaterialSharing = .unanswered, gate: SyncStepGate? = nil
) -> MockService {
    MockService(
        scenario: scenario, timing: MockService.Timing(latency: .zero, syncStep: .zero, gate: gate),
        sharing: ["DEMO101": answer], calendar: TestClock.calendar, now: { TestClock.now }
    )
}

/// Holds each answer before it is saved, or fails it.
private struct SlowAnswers: ForwardingService {
    let base: any PageLampService
    var gate: SyncStepGate?
    var failure: PageLampFailure?

    func setCourseMaterialSharing(course: String, answer: MaterialSharing) async throws(PageLampFailure) {
        if let failure { throw failure }
        await gate?.pass(SyncStepPosition(sourceId: "answer", step: 0))
        try await base.setCourseMaterialSharing(course: course, answer: answer)
    }
}

@Suite("The sharing question before an explanation") @MainActor
struct ExplainSharingTests {
    private static let assignment = "Assignment 4 — Survey Simulation"

    private func model(_ service: any PageLampService) async -> ExplainModel {
        let explain = ExplainModel(courseId: "folder:demo-courses/course/DEMO101", service: service, debounce: .zero)
        await explain.load(week: 4)
        await explain.estimate.settle()
        return explain
    }

    private func titles(_ explain: ExplainModel) -> [String]? {
        explain.questionMaterials.value?.map(\.title)
    }

    private func ran(_ service: MockService) async -> Int { await service.callCount("explainWeek") }

    @Test("Explain asks instead of starting, with what the run would send; nothing is sent or saved",
          arguments: [MaterialSharing.unanswered, .notSure])
    func asks(answer: MaterialSharing) async throws {
        let service = mock(answer: answer)
        let explain = await model(service)
        #expect(explain.estimate.asksFirst && !explain.estimate.canGenerate && explain.offers(explain.estimate))
        await explain.ask(explain.estimate)
        let question = try #require(explain.question)
        #expect(question.week == 4 && question.include.isEmpty)
        #expect(titles(explain) == ["Week 4 slides — Sampling and Surveys", "Reading: Chapter 4, Who Gets Asked"])
        // A start by other means is refused here too.
        await explain.generate(week: 4, uiLanguage: "en")
        #expect(await ran(service) == 0)
        explain.closeQuestion()
        #expect(explain.question == nil)
        #expect(await service.callCount("setCourseMaterialSharing") == 0)
    }

    @Test("yes is saved and starts nothing; the button then starts the run")
    func yes() async throws {
        let service = mock()
        let explain = await model(service)
        await explain.ask(explain.estimate)
        #expect(await explain.answerSharing(.allowed))
        #expect(explain.question == nil && explain.estimate.canGenerate && !explain.estimate.asksFirst)
        #expect(await ran(service) == 0)
        guard case .idle = explain.run.phase else {
            Issue.record("an answer starts nothing")
            return
        }
        await explain.generate(week: 4, uiLanguage: "en")
        guard case .finished = explain.run.phase else {
            Issue.record("expected an explanation")
            return
        }
    }

    @Test("not sure keeps asking; no ends it: no button starts or asks")
    func others() async throws {
        let service = mock()
        let explain = await model(service)
        await explain.ask(explain.estimate)
        #expect(await explain.answerSharing(.notSure))
        #expect(explain.question == nil && explain.estimate.asksFirst)
        await explain.ask(explain.estimate)
        #expect(await explain.answerSharing(.notAllowed))
        #expect(explain.estimate.block == .materialSharingNotAllowed && !explain.offers(explain.estimate))
        await explain.ask(explain.estimate)
        #expect(explain.question == nil)
        #expect(await ran(service) == 0)
    }

    @Test("Include It asks about what it sends; Write Again about the week's")
    func lines() async throws {
        let service = mock(answer: .allowed)
        let explain = await model(service)
        await explain.generate(week: 4, uiLanguage: "en")
        let shown = try #require(explain.shown(week: 4))
        // Changed since (from another app): every line is held.
        try await service.setCourseMaterialSharing(course: "DEMO101", answer: .unanswered)
        await explain.refresh(week: 4)
        explain.prepare(for: shown, week: 4)
        await explain.includeEstimate.settle()
        #expect(explain.includeEstimate.asksFirst && explain.againEstimate(for: shown) === explain.estimate)
        await explain.ask(explain.includeEstimate)
        #expect(explain.question?.include == explain.includeIds(shown))
        #expect(titles(explain)?.contains(Self.assignment) == true)
        await explain.ask(explain.againEstimate(for: shown))
        #expect(explain.question?.include == [] && titles(explain)?.contains(Self.assignment) == false)
        // One answer settles them all.
        #expect(await explain.answerSharing(.allowed))
        #expect(explain.estimate.canGenerate && explain.includeEstimate.canGenerate)
        #expect(await ran(service) == 1)
    }

    @Test("nothing starts while an answer is being saved, and an answer not saved keeps the question")
    func saving() async throws {
        let gate = SyncStepGate()
        let base = mock(answer: .allowed)
        let explain = await model(SlowAnswers(base: base, gate: gate))
        #expect(explain.offers(explain.estimate))
        let save = Task { await explain.answerSharing(.notSure) }
        _ = await gate.held()
        #expect(explain.savingSharing && !explain.offers(explain.estimate))
        await explain.generate(week: 4, uiLanguage: "en")
        #expect(await ran(base) == 0)
        await gate.open()
        #expect(await save.value && !explain.savingSharing)

        let broken = PageLampFailure(kind: .internal, message: "disk full")
        let failing = await model(SlowAnswers(base: mock(), failure: broken))
        await failing.ask(failing.estimate)
        #expect(await failing.answerSharing(.allowed) == false)
        #expect(failing.question != nil && failing.sharingFailure == broken && !failing.savingSharing)
        #expect(!failing.estimate.canGenerate)
        // The sheet says so while it is open; once it is closed, the section does, until the
        // question is asked again.
        #expect(failing.closedSharingFailure == nil)
        failing.closeQuestion()
        #expect(failing.closedSharingFailure == broken)
        await failing.ask(failing.estimate)
        #expect(failing.question != nil && failing.sharingFailure == nil)
    }

    @Test("a start refused for the answer: its failure goes once there is another one",
          arguments: [(MaterialSharing.unanswered, BlockReason.materialSharingUnanswered), (.notSure, .materialSharingNotSure),
                      (.notAllowed, .materialSharingNotAllowed)])
    func refusedStart(answer: MaterialSharing, reason: BlockReason) async throws {
        let service = mock(answer: .allowed)
        let explain = await model(service)
        // Changed since, from another app; this page still has "allowed".
        try await service.setCourseMaterialSharing(course: "DEMO101", answer: answer)
        await explain.generate(week: 4, uiLanguage: "en")
        guard case .failed(let failure) = explain.run.phase, failure.blocked == reason else {
            Issue.record("expected the gate to refuse")
            return
        }
        // Only a "no" isn't asked about again: it is changed in the inspector.
        #expect(explain.estimate.asksFirst == (answer != .notAllowed) && reason.awaitsSharingAnswer == (answer != .notAllowed))
        explain.settleHeldStart(answer)
        guard case .failed = explain.run.phase else {
            Issue.record("still so: the failure stays")
            return
        }
        #expect(await explain.answerSharing(.allowed))
        guard case .idle = explain.run.phase else {
            Issue.record("the failure should be gone")
            return
        }
    }

    @Test("a model on this computer is never held, whatever the answer",
          arguments: [MaterialSharing.unanswered, .notSure, .notAllowed])
    func onDevice(answer: MaterialSharing) async throws {
        let explain = await model(mock(.aiLocal, answer: answer))
        #expect(explain.estimate.canGenerate && !explain.estimate.asksFirst)
        await explain.ask(explain.estimate)
        #expect(explain.question == nil)
    }

    // MARK: The mock, as the facade does it

    @Test("the mock: what would be sent whatever the answer, or the course's reason")
    func materials() async throws {
        for answer in [MaterialSharing.unanswered, .notSure, .notAllowed, .allowed] {
            let service = mock(answer: answer)
            let plain = try await service.explanationMaterials(course: "DEMO101", week: nil, include: [])
            #expect(plain.map(\.title) == ["Week 4 slides — Sampling and Surveys", "Reading: Chapter 4, Who Gets Asked"])
            #expect(plain.allSatisfy { !$0.inPart })
        }
        for (course, week, reason) in [
            ("DEMO310", nil, .coursePolicyProhibited), ("DEMO099", nil, .courseHidden), ("DEMO205", 4, .noReadableMaterials),
        ] as [(String, UInt32?, BlockReason)] {
            do {
                _ = try await mock().explanationMaterials(course: course, week: week, include: [])
                Issue.record("expected \(reason)")
            } catch {
                #expect(error.blocked == reason)
            }
        }
    }

    @Test("the mock: another answer stops a cloud run and keeps nothing; one on this computer goes on",
          arguments: [(MockScenario.aiKey, false), (.aiLocal, true)])
    func stops(scenario: MockScenario, kept: Bool) async throws {
        for step in 1...3 {
            let gate = SyncStepGate()
            let service = mock(scenario, answer: .allowed, gate: gate)
            let run = Task {
                try? await service.explainWeek(
                    course: "DEMO101", week: 4, generationId: "ex-1", options: ExplainOptions(), observer: GenEventStream()
                )
            }
            for _ in 1..<step {
                _ = await gate.held()
                await gate.advance()
            }
            _ = await gate.held()
            try await service.setCourseMaterialSharing(course: "DEMO101", answer: .notSure)
            await gate.open()
            #expect(await (run.value != nil) == kept, "step \(step)")
            #expect(try await service.savedExplanations(course: "DEMO101", week: 4).count == (kept ? 1 : 0))
        }
    }

    // MARK: Words

    @Test("who would get the text: the service and the model, the address where the name doesn't say")
    func recipient() async throws {
        func said(_ preset: String, _ url: String?, _ model: String, key: String? = "sk-demo-key-7731") async throws -> String {
            let service = mock(.demo)
            let added = try await service.addModelProvider(preset: preset, baseUrl: url, apiKey: key)
            try await service.setFeatureModel(
                feature: .weeklyExplanation,
                choice: ModelChoice(backend: .provider(providerId: added.providerId), model: model, effort: .lowest)
            )
            return en.sharingRecipient(try await service.aiStatus(), feature: .weeklyExplanation)
        }
        let only = "only if you say yes here and then start it yourself."
        #expect(try await said("openai", nil, "gpt-5.4-mini")
            == "PageLamp sends the text of the materials below to OpenAI (model: gpt-5.4-mini) \(only)")
        // A server of the student's own on another computer: whose it is, the address says.
        #expect(try await said("ollama", "https://models.demo.test:11434", "qwen3.5:9b", key: nil)
            .contains("(models.demo.test:11434) (model: qwen3.5:9b)"))
        // Here, but the model isn't known to be.
        let here = try await said("ollama", nil, "qwen3.5:9b", key: nil)
        #expect(here.contains("to Ollama (model: qwen3.5:9b)") && here.hasSuffix(
            "Ollama runs on this computer, but PageLamp can't confirm that this model does too, so it counts as a cloud service."
        ))
        // Not read yet, or no model: said without a name.
        #expect(en.sharingRecipient(nil, feature: .weeklyExplanation)
            == "PageLamp sends the text of the materials below to the AI service you chose in Settings \(only)")
        #expect(!zh.sharingRecipient(nil, feature: .weeklyExplanation).isEmpty)
    }

    @Test("beside the button: why it asks first, or why it can't start")
    func blocks() {
        #expect(en.estimateBlock(.materialSharingUnanswered).hasPrefix("PageLamp first asks you whether"))
        #expect(en.estimateBlock(.materialSharingNotSure).hasPrefix("You answered “Not sure”, so PageLamp sends none of the text"))
        #expect(en.estimateBlock(.materialSharingNotAllowed) == en("ai.blocked.material_sharing_not_allowed"))
        #expect(en.estimateBlock(.courseHidden) == en("ai.blocked.course_hidden"))
        for answer in [MaterialSharing.allowed, .notSure, .notAllowed] {
            for key in ["ai.sharing.option", "ai.sharing.optionHint", "ai.sharing.ask.hint"] {
                #expect(en.has("\(key).\(AiCodes.name(answer))") && zh.has("\(key).\(AiCodes.name(answer))"))
            }
        }
    }
}
