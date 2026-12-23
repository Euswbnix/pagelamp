// Replace Token… / Replace Feed Address… (spec §3.3 W6c, `update_source_secret`): the new secret
// is checked like adding; the source and its courses stay. Success closes the sheet and the
// capsule says so, with Sync Now to catch up.
//
// The secret lives only in this sheet's field, like the desktop's: it is cleared once replaced,
// when Canvas or the feed rejects it (auth), and when the sheet closes (rule 3). A wrong address,
// no network or a busy app keep it, to try again. A Canvas token has the Canvas notice before its
// field, read first by VoiceOver.

import SwiftUI
import PageLampKit
import PageLampModel

package struct ReplaceSecretSheet: View {
    let model: AppModel
    let source: SourceRecord
    let done: () -> Void

    @Environment(\.l10n) private var l10n
    @State private var secret = ""
    @State private var replacing = false
    @State private var missing = false
    @State private var failure: PageLampFailure?
    @FocusState private var focused: Bool
    @AccessibilityFocusState private var titleFocused: Bool

    package init(model: AppModel, source: SourceRecord, failure: PageLampFailure? = nil, done: @escaping () -> Void) {
        self.model = model
        self.source = source
        self.done = done
        _failure = State(initialValue: failure)
    }

    private var isFeed: Bool { source.kind == .ical }

    package var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(l10n(isFeed ? "mac.sources.replace.titleFeed" : "mac.sources.replace.titleToken"))
                    .font(PLType.title2.font.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityFocused($titleFocused)
                Text(l10n(isFeed ? "sources.replace.descriptionFeed" : "sources.replace.descriptionToken", ["label": source.label]))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .paragraphLineSpacing()
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !isFeed {
                Callout(
                    tone: .privacy,
                    symbol: "person.crop.circle.badge.checkmark",
                    title: l10n("sources.canvasForm.noticeTitle"),
                    message: l10n("common.canvasNotice")
                )
            }
            FieldRow(l10n(isFeed ? "sources.replace.feedLabel" : "sources.replace.tokenLabel")) {
                SecretField(
                    label: l10n(isFeed ? "sources.replace.feedLabel" : "sources.replace.tokenLabel"),
                    text: $secret,
                    showLabel: l10n(isFeed ? "mac.sources.secret.showAddress" : "mac.sources.secret.showToken"),
                    hideLabel: l10n(isFeed ? "mac.sources.secret.hideAddress" : "mac.sources.secret.hideToken"),
                    focused: $focused,
                    hint: describedBy(
                        missing ? l10n(isFeed ? "sources.replace.requiredFeed" : "sources.replace.requiredToken") : nil,
                        failure.map { l10n(AddSourceForm.errorKey($0, part: isFeed ? .feed : .token)) }
                    )
                )
            }
            if missing {
                MissingLine(text: l10n(isFeed ? "sources.replace.requiredFeed" : "sources.replace.requiredToken"))
            }
            if let failure {
                SourceFailureNote(failure: failure, part: isFeed ? .feed : .token)
            }
            HStack(spacing: PLSpace.s2) {
                if replacing {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityHidden(true)
                    Text(l10n("sources.replace.submitting"))
                        .font(PLType.callout.font)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button(l10n("common.actions.cancel"), action: cancel)
                    .keyboardShortcut(.cancelAction)
                    .disabled(replacing)
                Button(l10n("sources.replace.submit")) { Task { await submit() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(replacing)
            }
        }
        .padding(PLLayout.sheetInset)
        .frame(width: Self.width)
        .defaultFocus($focused, true)
        .onAppear { titleFocused = true }
        .onDisappear { secret = "" }
        .onExitCommand(perform: cancel)
        .interactiveDismissDisabled(replacing)
    }

    package static let width: CGFloat = 480

    private func submit() async {
        guard !replacing else { return }
        let entered = secret.trimmingCharacters(in: .whitespacesAndNewlines)
        missing = entered.isEmpty
        guard !missing else {
            focused = true
            return
        }
        replacing = true
        defer { replacing = false }
        do {
            try await model.replaceSecret(sourceId: source.id, secret: entered)
            secret = ""
            failure = nil
            done()
        } catch {
            // A rejected secret is no use again; anything else (network, busy) keeps it.
            if error.kind == .auth { secret = "" }
            failure = error
            focused = true
        }
    }

    private func cancel() {
        guard !replacing else { return }
        secret = ""
        done()
    }
}
