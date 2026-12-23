// Add Source (spec §3.3 W6a/W6b): a form sheet over Sources & Sync. While the AI disclosure is
// unconfirmed it starts with the full disclosure and an unticked "I understand", and Add Source
// stays disabled with the reason in view (rule 8). Each part of folder + feed is added on its
// own; once everything asked for is in, the sheet closes and the new sources sync (now, or after
// the sync that is running).
//
// The token and the feed address live only in this sheet's field state, like the desktop's: each
// is cleared once added, when Canvas or the feed rejects it (auth), and when the sheet closes
// (rule 3). A wrong address, no network or a busy app keep it, to try again.

import SwiftUI
import PageLampKit
import PageLampModel

package struct AddSourceSheet: View {
    let model: AppModel
    let done: () -> Void

    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @State private var form: AddSourceForm
    @State private var feed = ""
    @State private var token = ""
    @State private var understood = false
    @FocusState private var feedFocused: Bool
    @FocusState private var tokenFocused: Bool
    @FocusState private var addressFocused: Bool
    @AccessibilityFocusState private var titleFocused: Bool

    package init(model: AppModel, folder: String?, done: @escaping () -> Void) {
        self.init(model: model, form: model.makeAddSourceForm(folder: folder), done: done)
    }

    /// Over a form that already holds answers (the snapshot harness).
    package init(model: AppModel, form: AddSourceForm, done: @escaping () -> Void) {
        self.model = model
        self.done = done
        _form = State(initialValue: form)
    }

    package var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(l10n("mac.sources.add.title"))
                    .font(PLType.title2.font.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityFocused($titleFocused)
                Text(l10n("sources.addDialog.description"))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
            }
            if standIns {
                content
            } else {
                ScrollView {
                    content.padding(.trailing, PLSpace.s3)
                }
                .scrollBounceBehavior(.basedOnSize)
                .revealsProblems(of: form)
                .frame(maxHeight: Self.contentMaxHeight)
            }
            footer
        }
        .padding(PLLayout.sheetInset)
        .frame(width: Self.width)
        .onAppear { titleFocused = true }
        .onDisappear(perform: clearSecrets)
        .onExitCommand(perform: cancel)
        .interactiveDismissDisabled(form.submitting)
    }

    package static let width: CGFloat = 600
    private static let contentMaxHeight: CGFloat = 560

    private var needsAcknowledgement: Bool { model.disclosureAcknowledgedAt == nil }

    @ViewBuilder
    private var content: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            if needsAcknowledgement {
                DisclosureGate(understood: $understood)
            }
            SourceKindTiles(form: form)
            switch form.kind {
            case .folderFeed:
                FolderFeedFields(form: form, feed: $feed, feedFocused: $feedFocused)
            case .canvas:
                CanvasFields(form: form, token: $token, tokenFocused: $tokenFocused, addressFocused: $addressFocused)
            }
        }
    }

    private var footer: some View {
        HStack(spacing: PLSpace.s2) {
            if form.submitting {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityHidden(true)
                Text(form.kind == .canvas ? l10n("sources.canvasForm.submitting") : l10n("sources.folderFeed.submitting"))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
            } else if needsAcknowledgement, !understood {
                Text(l10n("onboarding.welcome.acknowledgeFirst"))
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button(l10n("common.actions.cancel"), action: cancel)
                .keyboardShortcut(.cancelAction)
                .disabled(form.submitting)
            Button(l10n("mac.sources.add.submit")) { Task { await submit() } }
                .keyboardShortcut(.defaultAction)
                .disabled(form.submitting || (needsAcknowledgement && !understood))
                .accessibilityHint(needsAcknowledgement && !understood ? l10n("onboarding.welcome.acknowledgeFirst") : "")
        }
    }

    private func submit() async {
        guard !form.submitting else { return }
        if needsAcknowledgement {
            guard understood else { return }
            model.setDisclosureAcknowledged(true)
        }
        switch form.kind {
        case .folderFeed:
            guard let records = await form.submitFolderFeed(feedAddress: feed) else {
                if form.feedAdded != nil { feed = "" }
                if form.failures[.feed]?.kind == .auth { feed = "" }
                if form.failures[.feed] != nil || form.missing.contains(.feed) { feedFocused = true }
                return
            }
            finish(records)
        case .canvas:
            guard let record = await form.submitCanvas(token: token) else {
                if form.failures[.canvas]?.kind == .auth { token = "" }
                // A rejected token → the token; anything else (address, network) → the address.
                if form.missing.contains(.token) || form.failures[.canvas]?.kind == .auth {
                    tokenFocused = true
                } else {
                    addressFocused = true
                }
                return
            }
            finish([record])
        }
    }

    private func finish(_ records: [SourceRecord]) {
        clearSecrets()
        done()
        Task { await model.sourcesAdded(records) }
    }

    /// Cancel: a part already added stays (the shell shows it), unsynced.
    private func cancel() {
        guard !form.submitting else { return }
        clearSecrets()
        let added = [form.folderAdded, form.feedAdded].compactMap(\.self)
        done()
        if !added.isEmpty {
            Task { await model.sourcesAdded(added, sync: false) }
        }
    }

    private func clearSecrets() {
        feed = ""
        token = ""
    }
}

/// Rule 8 before the first source: the full disclosure, never collapsed, and "I understand".
struct DisclosureGate: View {
    @Binding var understood: Bool
    @Environment(\.l10n) private var l10n

    var body: some View {
        Callout(tone: .privacy, title: l10n("mac.settings.privacy.disclosureTitle"), message: l10n("common.disclosure.full")) {
            Toggle(l10n("common.disclosure.acknowledge"), isOn: $understood)
                .toggleStyle(.checkbox)
        }
    }
}
