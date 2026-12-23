// The Add Source form's parts (spec §3.3 W6a/W6b), shared by the sheet and the welcome window's
// second step: the two kind tiles, Course folder + calendar feed, and Canvas with its personal-use
// notice above the fields (rule 2). Content layer: fills and hairlines, never glass.
//
// Secrets (rule 3): the token and the feed address live only in the caller's field state, are
// handed to the form's submit and cleared at once; renders (`drawsControlStandIns`) never show
// them.

import SwiftUI
import UniformTypeIdentifiers
import PageLampKit
import PageLampModel

/// A secret's field: hidden (`SecureField`) or shown (`TextField`), with Show / Hide.
struct SecretField: View {
    let label: String
    @Binding var text: String
    var prompt = ""
    /// "Show token" / "Show address" (VoiceOver), and their Hide twins.
    var showLabel: String
    var hideLabel: String
    var focused: FocusState<Bool>.Binding
    /// What VoiceOver reads after the field (the desktop's `aria-describedby`).
    var hint = ""

    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @State private var visible = false

    var body: some View {
        HStack(spacing: PLSpace.s2) {
            if standIns {
                // Always empty: a render never shows a secret.
                FieldStandIn(text: "", prompt: prompt)
            } else if visible {
                TextField(label, text: $text, prompt: Text(verbatim: prompt))
                    .labelsHidden()
                    .autocorrectionDisabled()
                    .focused(focused)
                    .accessibilityHint(hint)
            } else {
                SecureField(label, text: $text, prompt: Text(verbatim: prompt))
                    .labelsHidden()
                    .focused(focused)
                    .accessibilityHint(hint)
            }
            Button(visible ? l10n("common.actions.hide") : l10n("common.actions.show")) {
                visible.toggle()
            }
            .accessibilityLabel(visible ? hideLabel : showLabel)
        }
    }
}

/// "Course folder + calendar feed · Recommended" | "Canvas access token · Personal use": radio
/// tiles (the selected one has the accent stroke and a filled dot).
struct SourceKindTiles: View {
    let form: AddSourceForm
    @Environment(\.l10n) private var l10n

    var body: some View {
        HStack(alignment: .top, spacing: PLSpace.s3) {
            tile(.folderFeed, title: "sources.chooser.folderFeed.title", badge: "sources.chooser.folderFeed.badge",
                 description: "sources.chooser.folderFeed.description")
            tile(.canvas, title: "sources.chooser.canvas.title", badge: "sources.chooser.canvas.badge",
                 description: "sources.chooser.canvas.description")
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(l10n("sources.chooser.label"))
        .disabled(form.submitting || form.folderAdded != nil || form.feedAdded != nil)
    }

    private func tile(_ kind: AddSourceForm.Kind, title: String, badge: String, description: String) -> some View {
        let selected = form.kind == kind
        return Button {
            form.choose(kind)
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                    .foregroundStyle(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: PLSpace.s1) {
                    Text(l10n(title))
                        .font(PLType.headline.font)
                    Text(l10n(badge))
                        .font(PLType.callout.font)
                        .foregroundStyle(.secondary)
                    Text(l10n(description))
                        .font(PLType.callout.font)
                        .foregroundStyle(.secondary)
                        .paragraphLineSpacing()
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .padding(PLSpace.s3)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .contentShape(.rect)
            .calloutSurface(.quaternary)
            .overlay {
                RoundedRectangle(cornerRadius: PLRadius.callout)
                    .strokeBorder(selected ? Color.accentColor : Color.clear, lineWidth: 1.5)
            }
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

/// Course folder (path, Choose Folder…, term start, name) and calendar feed (secret). A part
/// already added shows "Folder added ✓" instead of its fields.
struct FolderFeedFields: View {
    let form: AddSourceForm
    @Binding var feed: String
    var feedFocused: FocusState<Bool>.Binding

    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @State private var choosingFolder = false

    var body: some View {
        @Bindable var form = form
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            SectionTitle(title: l10n("sources.folderFeed.folderLegend"), hint: l10n("sources.folderFeed.folderHint"))
            if let added = form.folderAdded {
                AddedLine(text: l10n("sources.folderFeed.folderAdded"), detail: SourceConfig(json: added.config).path)
            } else {
                FieldRow(l10n("sources.folderFeed.pathLabel")) {
                    HStack(spacing: PLSpace.s2) {
                        if standIns {
                            FieldStandIn(text: form.folderPath, prompt: l10n("sources.folderFeed.pathPlaceholder"))
                        } else {
                            TextField(
                                l10n("sources.folderFeed.pathLabel"),
                                text: $form.folderPath,
                                prompt: Text(l10n("sources.folderFeed.pathPlaceholder"))
                            )
                            .labelsHidden()
                            .autocorrectionDisabled()
                            .accessibilityHint(describedBy(l10n("sources.folderFeed.folderHint"), failureText(form, .folder, l10n)))
                        }
                        Button(l10n("mac.actions.chooseFolder")) { choosingFolder = true }
                    }
                }
                FieldRow(l10n("sources.folderFeed.termStartLabel")) {
                    HStack(spacing: PLSpace.s2) {
                        Toggle(l10n("sources.folderFeed.termStartLabel"), isOn: $form.usesTermStart)
                            .toggleStyle(.checkbox)
                            .labelsHidden()
                            .accessibilityHint(l10n("sources.folderFeed.termStartHint"))
                        if standIns {
                            FieldStandIn(text: form.termStart.formatted(.dateTime.year().month(.abbreviated).day().locale(l10n.locale)))
                                .fixedSize()
                                .opacity(form.usesTermStart ? 1 : 0.5)
                        } else {
                            DatePicker(
                                l10n("sources.folderFeed.termStartLabel"),
                                selection: $form.termStart,
                                displayedComponents: .date
                            )
                            .datePickerStyle(.field)
                            .labelsHidden()
                            .disabled(!form.usesTermStart)
                            .accessibilityHint(l10n("sources.folderFeed.termStartHint"))
                        }
                    }
                    Hint(l10n("sources.folderFeed.termStartHint"))
                }
                FieldRow(l10n("sources.folderFeed.nameLabel")) {
                    if standIns {
                        FieldStandIn(text: form.folderName, prompt: l10n("sources.folderFeed.namePlaceholder"))
                    } else {
                        TextField(
                            l10n("sources.folderFeed.nameLabel"),
                            text: $form.folderName,
                            prompt: Text(l10n("sources.folderFeed.namePlaceholder"))
                        )
                        .labelsHidden()
                        .accessibilityHint(l10n("sources.folderFeed.nameHint"))
                    }
                    Hint(l10n("sources.folderFeed.nameHint"))
                }
                if form.failures[.folder] != nil {
                    FieldRow(nil) { FailureLine(form: form, part: .folder) }
                }
            }
        }
        .fileImporter(isPresented: $choosingFolder, allowedContentTypes: [.folder]) { result in
            if case .success(let url) = result {
                form.setFolder(url.path(percentEncoded: false))
            }
        }

        VStack(alignment: .leading, spacing: PLSpace.s3) {
            SectionTitle(title: l10n("sources.folderFeed.feedLegend"), hint: l10n("sources.folderFeed.feedHint"))
            if form.feedAdded != nil {
                AddedLine(text: l10n("sources.folderFeed.feedAdded"), detail: nil)
            } else {
                FieldRow(l10n("sources.folderFeed.feedLabel")) {
                    SecretField(
                        label: l10n("sources.folderFeed.feedLabel"),
                        text: $feed,
                        prompt: l10n("sources.folderFeed.feedPlaceholder"),
                        showLabel: l10n("mac.sources.secret.showAddress"),
                        hideLabel: l10n("mac.sources.secret.hideAddress"),
                        focused: feedFocused,
                        hint: describedBy(
                            l10n("sources.folderFeed.feedWhere"), l10n("sources.folderFeed.feedPrivate"),
                            form.missing.contains(.feed) ? l10n("sources.replace.requiredFeed") : nil,
                            failureText(form, .feed, l10n)
                        )
                    )
                    Hint(l10n("sources.folderFeed.feedWhere"))
                    PrivateLine(text: l10n("sources.folderFeed.feedPrivate"))
                    if form.missing.contains(.feed) {
                        MissingLine(text: l10n("sources.replace.requiredFeed"))
                            .id(AddSourceForm.Problem.missing(.feed))
                    }
                    FailureLine(form: form, part: .feed)
                }
            }
        }

        if form.missing.contains(.folderOrFeed) {
            MissingLine(text: l10n("sources.folderFeed.missing"))
                .id(AddSourceForm.Problem.missing(.folderOrFeed))
        }
    }
}

/// Canvas: the personal-use notice above the fields (rule 2), the address, the token and how to
/// create one (open the first time).
struct CanvasFields: View {
    let form: AddSourceForm
    @Binding var token: String
    var tokenFocused: FocusState<Bool>.Binding
    var addressFocused: FocusState<Bool>.Binding

    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @State private var showsHowTo = true

    var body: some View {
        @Bindable var form = form
        Callout(
            tone: .privacy,
            symbol: "person.crop.circle.badge.checkmark",
            title: l10n("sources.canvasForm.noticeTitle"),
            message: l10n("common.canvasNotice") + "\n" + l10n("sources.canvasForm.shareHint")
        )
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            FieldRow(l10n("sources.canvasForm.urlLabel")) {
                if standIns {
                    FieldStandIn(text: form.canvasAddress, prompt: l10n("sources.canvasForm.urlPlaceholder"))
                } else {
                    TextField(
                        l10n("sources.canvasForm.urlLabel"),
                        text: $form.canvasAddress,
                        prompt: Text(verbatim: l10n("sources.canvasForm.urlPlaceholder"))
                    )
                    .labelsHidden()
                    .autocorrectionDisabled()
                    .focused(addressFocused)
                    .accessibilityHint(describedBy(
                        l10n("sources.canvasForm.urlHint"),
                        form.isPlainHttp ? l10n("sources.canvasForm.httpWarning") : nil,
                        form.missing.contains(.canvasAddress) ? l10n("sources.canvasForm.missingUrl") : nil,
                        failureText(form, .canvas, l10n)
                    ))
                }
                Hint(l10n("sources.canvasForm.urlHint"))
                if form.isPlainHttp {
                    WarningLine(text: l10n("sources.canvasForm.httpWarning"))
                }
                if form.missing.contains(.canvasAddress) {
                    MissingLine(text: l10n("sources.canvasForm.missingUrl"))
                        .id(AddSourceForm.Problem.missing(.canvasAddress))
                }
            }
            FieldRow(l10n("sources.canvasForm.tokenLabel")) {
                SecretField(
                    label: l10n("sources.canvasForm.tokenLabel"),
                    text: $token,
                    showLabel: l10n("mac.sources.secret.showToken"),
                    hideLabel: l10n("mac.sources.secret.hideToken"),
                    focused: tokenFocused,
                    hint: describedBy(
                        l10n("sources.canvasForm.tokenHowTo"), l10n("sources.canvasForm.noTokenButton"),
                        l10n("sources.canvasForm.tokenPrivate"),
                        form.missing.contains(.token) ? l10n("sources.canvasForm.missingToken") : nil,
                        failureText(form, .canvas, l10n)
                    )
                )
                if form.missing.contains(.token) {
                    MissingLine(text: l10n("sources.canvasForm.missingToken"))
                        .id(AddSourceForm.Problem.missing(.token))
                }
                DisclosureGroup(l10n("mac.sources.add.howTo"), isExpanded: $showsHowTo) {
                    VStack(alignment: .leading, spacing: PLSpace.s2) {
                        Text(l10n("sources.canvasForm.tokenHowTo"))
                        Text(l10n("sources.canvasForm.noTokenButton"))
                            .foregroundStyle(.secondary)
                    }
                    .font(PLType.callout.font)
                    .paragraphLineSpacing()
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.top, PLSpace.s1)
                }
                PrivateLine(text: l10n("sources.canvasForm.tokenPrivate"))
                FailureLine(form: form, part: .canvas)
            }
        }
    }
}

// MARK: - Lines

/// A field's VoiceOver hint: its notes in reading order (the desktop's `aria-describedby`).
func describedBy(_ parts: String?...) -> String {
    parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " ")
}

/// The words for a part's last failure, if it failed.
@MainActor func failureText(_ form: AddSourceForm, _ part: AddSourceForm.Part, _ l10n: L10n) -> String? {
    form.failures[part].map { l10n(AddSourceForm.errorKey($0, part: part)) }
}

/// A form row: the label in a fixed column (trailing, wrapping), the field and its notes beside
/// it, wrapping in what is left. A `Form` in columns sized its columns by the notes' unwrapped
/// width and ran past the sheet.
struct FieldRow<Content: View>: View {
    let label: String?
    @ViewBuilder var content: Content

    init(_ label: String?, @ViewBuilder content: () -> Content) {
        self.label = label
        self.content = content()
    }

    static var labelWidth: CGFloat { 150 }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
            Text(label ?? "")
                .multilineTextAlignment(.trailing)
                .fixedSize(horizontal: false, vertical: true)
                .frame(width: Self.labelWidth, alignment: .trailing)
                .accessibilityHidden(label == nil)
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                content
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// A section's title and what it is for.
private struct SectionTitle: View {
    let title: String
    let hint: String

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            Text(title)
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
            Text(hint)
                .font(PLType.callout.font)
                .foregroundStyle(.secondary)
                .paragraphLineSpacing()
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Secondary words under a field.
struct Hint: View {
    let text: String

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        Text(text)
            .font(PLType.callout.font)
            .foregroundStyle(.secondary)
            .paragraphLineSpacing()
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// "This address is private — PageLamp stores it in your system keychain." (lock + words)
private struct PrivateLine: View {
    let text: String

    var body: some View {
        Label {
            Text(text).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "lock")
        }
        .font(PLType.callout.font)
        .foregroundStyle(.secondary)
    }
}

/// "Folder added ✓" (and its path) in place of fields that no longer need editing.
private struct AddedLine: View {
    let text: String
    let detail: String?

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(text)
                if let detail {
                    Text(verbatim: detail)
                        .font(PLType.callout.font.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }
            }
        } icon: {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(PLColor.success)
        }
    }
}

/// A field the submit found empty.
struct MissingLine: View {
    let text: String

    var body: some View {
        Text(text)
            .font(PLType.callout.font)
            .foregroundStyle(PLColor.danger)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// The http warning.
private struct WarningLine: View {
    let text: String

    var body: some View {
        Label {
            Text(text).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: "exclamationmark.triangle")
                .foregroundStyle(PLColor.warning)
        }
        .font(PLType.callout.font)
    }
}

/// What the last submit's call for a part answered: our words for it, the core's message
/// (never a secret) as detail.
struct FailureLine: View {
    let form: AddSourceForm
    let part: AddSourceForm.Part

    var body: some View {
        if let failure = form.failures[part] {
            SourceFailureNote(failure: failure, part: part)
                .id(AddSourceForm.Problem.failure(part))
        }
    }
}

extension View {
    /// On the scroll view that holds `form`'s fields: a submit that didn't add everything scrolls
    /// to the first line that says why, which may be below what shows (the student would only see
    /// the emptied field). At once, not animated: the fields are AppKit's, redrawn at each frame of
    /// a scroll.
    func revealsProblems(of form: AddSourceForm) -> some View {
        modifier(RevealedProblem(form: form))
    }
}

private struct RevealedProblem: ViewModifier {
    let form: AddSourceForm

    func body(content: Content) -> some View {
        ScrollViewReader { proxy in
            content.onChange(of: form.failedAttempts) {
                if let problem = form.firstProblem { proxy.scrollTo(problem) }
            }
        }
    }
}

struct SourceFailureNote: View {
    let failure: PageLampFailure
    let part: AddSourceForm.Part
    @Environment(\.l10n) private var l10n

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            Label {
                Text(l10n(AddSourceForm.errorKey(failure, part: part)))
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "exclamationmark.triangle")
                    .accessibilityHidden(true)
            }
            .foregroundStyle(PLColor.danger)
            let message = failure.message.trimmingCharacters(in: .whitespacesAndNewlines)
            if !message.isEmpty {
                // The core's own words, in English.
                Text.english(message)
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
