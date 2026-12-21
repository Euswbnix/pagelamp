// Remove… (spec §3.3 W6d): a confirmation dialog whose default is Cancel, so Return never
// removes; then, when the answer moved folders or left a secret or backup behind, a sheet that
// says where they are until the student closes it. A failure says why in the same sheet.

import SwiftUI
import PageLampKit
import PageLampModel

extension View {
    /// The Remove… question for `model.removalQuestion`.
    func sourceRemovalDialog(_ model: AppModel) -> some View {
        modifier(SourceRemovalDialog(model: model))
    }
}

private struct SourceRemovalDialog: ViewModifier {
    let model: AppModel
    @Environment(\.l10n) private var l10n

    func body(content: Content) -> some View {
        let question = model.removalQuestion
        content.confirmationDialog(
            question.map { l10n("sources.remove.title", ["label": $0.source.label]) } ?? "",
            isPresented: Binding(
                get: { model.removalQuestion != nil },
                set: { if !$0 { model.removalQuestion = nil } }
            ),
            presenting: question
        ) { question in
            Button(l10n("mac.sources.remove.confirm"), role: .destructive) {
                Task { await model.removeSource(question.source) }
            }
            Button(l10n("common.actions.cancel"), role: .cancel) {
                model.removalQuestion = nil
            }
            .keyboardShortcut(.defaultAction)
        } message: { question in
            Text(SourceRemovalText.question(source: question.source, preview: question.preview, l10n: l10n).joined(separator: "\n\n"))
        }
        .dialogIcon(Image(systemName: "trash"))
    }
}

/// What removing the source did (or why it failed).
package struct SourceRemovalResultSheet: View {
    let source: SourceRecord
    let outcome: Result<SourceRemoval, PageLampFailure>
    let done: () -> Void

    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @AccessibilityFocusState private var titleFocused: Bool

    package init(source: SourceRecord, outcome: Result<SourceRemoval, PageLampFailure>, done: @escaping () -> Void) {
        self.source = source
        self.outcome = outcome
        self.done = done
    }

    package var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            Text(title)
                .font(PLType.title2.font.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
                .accessibilityFocused($titleFocused)
                .fixedSize(horizontal: false, vertical: true)
            if standIns {
                content
            } else {
                // Many moved folders scroll; Done stays in view.
                ScrollView {
                    content.padding(.trailing, PLSpace.s3)
                }
                .frame(maxHeight: Self.contentMaxHeight)
                .scrollBounceBehavior(.basedOnSize)
            }
            HStack {
                Spacer()
                Button(l10n("mac.actions.done"), action: done)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(PLLayout.sheetInset)
        .frame(width: Self.width)
        .onAppear { titleFocused = true }
        .onExitCommand(perform: done)
    }

    package static let width: CGFloat = 480
    private static let contentMaxHeight: CGFloat = 420

    /// The notes and the folders (or why it failed), scrolled in the sheet.
    private var content: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            switch outcome {
            case .success(let removal):
                ForEach(SourceRemovalText.leftBehind(source: source, removal: removal, l10n: l10n), id: \.self) { note in
                    Text(note)
                        .paragraphLineSpacing()
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                FoldersNow(folders: removal.folders)
            case .failure(let failure):
                Label {
                    Text(failure.localizedDescription(in: l10n))
                        .fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(PLColor.danger)
                }
                let message = failure.message.trimmingCharacters(in: .whitespacesAndNewlines)
                if !message.isEmpty {
                    Text.english(message)
                        .font(PLType.callout.font)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                // What was moved before it failed (the source stays; removing can be tried again).
                FoldersNow(folders: failure.folders)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var title: String {
        switch outcome {
        case .success: l10n("sources.remove.resultTitle", ["label": source.label])
        case .failure: l10n("mac.sources.remove.failedTitle", ["label": source.label])
        }
    }
}

/// "Where its download folders are now" and one line per folder (the desktop's `FolderList`).
private struct FoldersNow: View {
    let folders: [SourceFolder]
    @Environment(\.l10n) private var l10n

    var body: some View {
        if !folders.isEmpty {
            Text(l10n("sources.remove.foldersNow"))
                .font(PLType.headline.font)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(folders.enumerated()), id: \.offset) { index, folder in
                    if index > 0 { Divider() }
                    VStack(alignment: .leading, spacing: PLSpace.s1) {
                        Text(verbatim: folder.name)
                            .font(PLType.body.font.weight(.medium))
                        Text(SourceRemovalText.outcome(folder, l10n: l10n))
                            .font(PLType.callout.font)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                    .padding(.vertical, PLSpace.s2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }
}
