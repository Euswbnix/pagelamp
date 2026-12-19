// The question whether a course's materials may be shared with an AI service, asked before an
// explanation by a model in the cloud (question (b), design D37; the Tauri app's
// SharingQuestion and SharingNotAllowedNotice): which course, who would get the text, the
// materials that run would send, and the three answers. An answer is saved for the course and
// starts nothing; closing the sheet saves nothing. The answers look alike and none is the
// default: PageLamp doesn't know the course's rules, so it doesn't lean.

import SwiftUI
import PageLampKit
import PageLampModel

package struct ExplainSharingQuestion: View {
    let explain: ExplainModel
    let question: ExplainModel.SharingQuestion
    let course: Course

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.openURL) private var openURL
    @Environment(\.drawsControlStandIns) private var standIns
    @AccessibilityFocusState private var titleFocused: Bool

    package init(explain: ExplainModel, question: ExplainModel.SharingQuestion, course: Course) {
        self.explain = explain
        self.question = question
        self.course = course
    }

    package var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(l10n("ai.sharing.ask.title", ["course": name]))
                    .font(PLType.title2.font.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityFocused($titleFocused)
                Text(l10n.sharingRecipient(explain.estimate.status, feature: .weeklyExplanation))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            // Only this scrolls: the three answers stay in view together. Offscreen (snapshots) a
            // scroll view draws nothing: at full height.
            if standIns {
                facts
            } else {
                ScrollView {
                    facts.padding(.trailing, PLSpace.s3)
                }
                .frame(maxHeight: Self.factsMaxHeight)
                .scrollBounceBehavior(.basedOnSize)
            }
            Divider()
            answers
            footer
        }
        .padding(PLLayout.sheetInset)
        .frame(width: Self.width)
        .onAppear { titleFocused = true }
        .onExitCommand { explain.closeQuestion() }
    }

    // MARK: - What it's about

    private var facts: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            Text(l10n("ai.sharing.ask.rules"))
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(l10n("explain.question.title"))
                    .font(PLType.headline.font)
                    .accessibilityAddTraits(.isHeader)
                Text(l10n(question.include.isEmpty ? "explain.question.hint" : "explain.question.hintIncluded"))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                materials
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var materials: some View {
        switch explain.questionMaterials {
        case .loading:
            if standIns {
                Image(systemName: "ellipsis.circle").foregroundStyle(.secondary)
            } else {
                ProgressView().controlSize(.small)
            }
        case .failed(let failure):
            Text(l10n.aiError(failure))
                .foregroundStyle(PLColor.danger)
                .fixedSize(horizontal: false, vertical: true)
        case .loaded(let list):
            VStack(alignment: .leading, spacing: 0) {
                ForEach(list, id: \.materialId) { material in
                    Divider()
                    HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(material.title)
                                .fixedSize(horizontal: false, vertical: true)
                            if material.inPart {
                                Text(l10n("explain.question.inPart"))
                                    .font(PLType.callout.font)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Spacer(minLength: PLSpace.s3)
                        Button(l10n("proposals.sources.question.open")) {
                            Task { await openMaterial(material.materialId, title: material.title, url: material.url, in: model, openURL: openURL, l10n: l10n) }
                        }
                        .controlSize(.small)
                        .accessibilityLabel(l10n("proposals.card.openFileLabel", ["title": material.title]))
                    }
                    .padding(.vertical, PLSpace.s2)
                }
            }
        }
    }

    // MARK: - The answers

    private var answers: some View {
        VStack(alignment: .leading, spacing: PLSpace.s2) {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(answerTitle)
                    .font(PLType.headline.font)
                    .accessibilityAddTraits(.isHeader)
                Text(l10n("mac.ai.sharingScope"))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            VStack(spacing: PLSpace.s2) {
                answer(.allowed, "mac.ai.sharingAllowed")
                answer(.notSure, "mac.ai.sharingNotSure")
                answer(.notAllowed, "mac.ai.sharingNotAllowed")
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(answerTitle)
            if let failure = explain.sharingFailure {
                Text(l10n.aiError(failure))
                    .foregroundStyle(PLColor.danger)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func answer(_ answer: MaterialSharing, _ title: String) -> some View {
        let hint = l10n("ai.sharing.ask.hint.\(AiCodes.name(answer))")
        return Button {
            Task { await save(answer) }
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(l10n(title))
                Text(hint)
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.leading)
                    // A bordered button keeps its label to one line unless told otherwise.
                    .lineLimit(nil)
                    .fixedSize(horizontal: false, vertical: true)
            }
            // An ideal width of 0: the style would give a long label less padding than the others.
            .frame(idealWidth: 0, maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, PLSpace.s1)
        }
        .buttonStyle(.bordered)
        .disabled(explain.savingSharing)
        .accessibilityLabel(l10n(title))
        .accessibilityHint(hint)
    }

    private func save(_ answer: MaterialSharing) async {
        if await explain.answerSharing(answer) {
            announce(l10n(answer == .allowed ? "ai.sharing.ask.savedAllowed" : "ai.sharing.saved"))
            await model.refresh()
        } else if let failure = explain.sharingFailure {
            announce(l10n("ai.sharing.ask.notSaved", ["course": name]) + "\n" + l10n.aiError(failure))
        }
    }

    private var footer: some View {
        HStack(spacing: PLSpace.s2) {
            if explain.savingSharing {
                Text(l10n("ai.sharing.ask.saving"))
                    .foregroundStyle(.secondary)
            }
            Spacer()
            // An answer picked is saved all the same once it is on its way.
            Button(explain.savingSharing ? l10n("common.actions.close") : l10n("mac.ai.sharingLater")) {
                explain.closeQuestion()
            }
            .keyboardShortcut(.cancelAction)
        }
    }

    // MARK: - Words

    private var name: String { course.code ?? course.name }

    /// "Your answer", with the one given so far when it still holds the run.
    private var answerTitle: String {
        guard course.materialSharing == .notSure else { return l10n("ai.sharing.ask.answer") }
        return l10n("ai.sharing.ask.answerSoFar", ["answer": l10n("ai.sharing.option.not_sure")])
    }

    private func announce(_ text: String) {
        AccessibilityNotification.Announcement(text).post()
    }

    package static let width: CGFloat = 520
    private static let factsMaxHeight: CGFloat = 280
}

/// The student answered that the course's materials may not be shared, so no model in the cloud
/// explains it: what still works, and the way to the answer. Not an error: an info callout.
struct ExplainNotShared: View {
    let course: Course
    let changeAnswer: () -> Void

    @Environment(\.l10n) private var l10n

    var body: some View {
        Callout(
            tone: .info,
            title: l10n("ai.sharing.notAllowed.title"),
            message: l10n("ai.sharing.notAllowed.body", ["course": course.code ?? course.name])
        ) {
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(l10n("explain.withoutCloud.title"))
                ForEach(["explain.withoutCloud.local", "explain.withoutCloud.structure"], id: \.self) { key in
                    HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
                        Text(verbatim: "•").accessibilityHidden(true)
                        Text(l10n(key)).fixedSize(horizontal: false, vertical: true)
                    }
                }
                HStack(spacing: PLSpace.s3) {
                    Button(l10n("mac.ai.sharingChange"), action: changeAnswer)
                        .buttonStyle(.bordered)
                    // Settings ▸ AI ("AI models"), for a model on this computer.
                    SettingsLink {
                        Text(l10n("ai.settings.title"))
                    }
                    .linkButtonStyle()
                }
                .padding(.top, PLSpace.s1)
            }
        }
    }
}
