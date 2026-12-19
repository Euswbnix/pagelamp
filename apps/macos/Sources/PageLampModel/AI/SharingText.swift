// The words of the question whether a course's materials may be shared with an AI service
// (question (b), design D37; the shared `ai.sharing.*` strings, the Tauri app's SharingQuestion):
// why a run waits for it, who would get the text, and the student's answer. Swift maps codes; the
// facade decides what may be sent.

import Foundation
import PageLampKit

extension BlockReason {
    /// A run waits only for the student's answer: the button that would start it asks.
    public var awaitsSharingAnswer: Bool { heldFor != nil }

    /// The answer a run was held for, when another one may let it go.
    var heldFor: MaterialSharing? {
        switch self {
        case .materialSharingUnanswered: .unanswered
        case .materialSharingNotSure: .notSure
        default: nil
        }
    }

    /// The answer a start was refused for: one of those two, or a "no", which no button asks about
    /// but the student can change where it is kept.
    var refusedFor: MaterialSharing? {
        self == .materialSharingNotAllowed ? .notAllowed : heldFor
    }
}

extension AiCodes {
    public static func name(_ answer: MaterialSharing) -> String {
        switch answer {
        case .unanswered: "unanswered"
        case .allowed: "allowed"
        case .notSure: "not_sure"
        case .notAllowed: "not_allowed"
        }
    }
}

extension L10n {
    /// Why a run can't start now, beside its button. One that waits for an answer says that the
    /// button asks.
    public func estimateBlock(_ block: BlockReason) -> String {
        self("ai.\(block.awaitsSharingAnswer ? "sharing.ask.first" : "blocked").\(AiCodes.name(block))")
    }

    /// "PageLamp sends the text of the materials below to OpenAI (model: …) only if you say yes
    /// here and then start it yourself.": who would get it, as chosen for `feature` in `status`
    /// (not read yet, or it failed: said without a name).
    public func sharingRecipient(_ status: AiStatus?, feature: AiFeature) -> String {
        guard let status,
              let choice = status.features.first(where: { $0.feature == feature })?.choice,
              let backend = status.backends.first(where: { $0.backend == choice.backend })
        else { return self("ai.sharing.ask.sendUnnamed") }
        if backend.kind == .codex {
            return self("ai.sharing.ask.sendCodex", ["service": backend.disclosure.recipient.name, "model": choice.model])
        }
        let provider = status.providers.first { .provider(providerId: $0.providerId) == choice.backend }
        let sends = self("ai.sharing.ask.send", ["service": Self.serviceName(backend, provider), "model": choice.model])
        guard backend.kind == .local else { return sends }
        return sentences(sends, self("ai.sharing.ask.viaLocal", ["service": backend.label]))
    }

    /// The provider's name, with the address it is reached at where the name doesn't say whose
    /// server that is: one the student typed in, or Ollama or LM Studio on another computer.
    private static func serviceName(_ backend: AiBackendStatus, _ provider: ModelProviderRecord?) -> String {
        guard let provider else { return backend.label }
        let elsewhere = ["ollama", "lm_studio"].contains(provider.preset) && !provider.onDevice
        guard provider.preset == "custom" || elsewhere, let url = URL(string: provider.baseUrl), let host = url.host()
        else { return backend.label }
        return "\(backend.label) (\(host)\(url.port.map { ":\($0)" } ?? ""))"
    }
}
