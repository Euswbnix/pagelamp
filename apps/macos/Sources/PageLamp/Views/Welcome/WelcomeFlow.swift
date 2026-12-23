// The welcome window (spec §3.6; 680 × 700 pt, hidden title bar, 520 pt column): Welcome (what
// PageLamp does, the full AI disclosure and "I understand"), Add a source (the Add Source sheet's
// tiles and forms), First sync (per-source progress, then what was found). The step bar's glass
// buttons are Chrome's (`welcomeButtonBar`); everything else is content.
//
// Secrets (rule 3): the token and the feed address live only in this view's field state, like the
// Add Source sheet's: cleared once added, when rejected (auth), on Back and when the window closes.

import SwiftUI
import PageLampKit
import PageLampModel

/// The welcome window's content: makes the flow, starts the model, and closes itself at launch
/// when the hint was stale (sources exist, the student didn't ask for it).
package struct WelcomeWindow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var welcome: WelcomeModel?
    /// Left through a button: closing doesn't count as Skip for Now then.
    @State private var finished = false

    package init() {}

    package var body: some View {
        Group {
            if let welcome {
                // A new flow gets a new page (no field state carried over).
                WelcomePage(welcome: welcome, finish: finish)
                    .id(ObjectIdentifier(welcome))
            } else {
                Color.clear
            }
        }
        .frame(width: Self.size.width, height: Self.size.height)
        .onAppear { PageLampAppDelegate.welcomeOpened() }
        .task {
            // Each opening starts at step 1 (Window ▸ Set Up PageLamp… after a finished setup too).
            welcome = WelcomeModel(model: model)
            finished = false
            await model.start()
            guard !Task.isCancelled else { return }
            if PerfProbe.opensWelcome == true { model.requestWelcome() }
            // A stale launch hint (sources were added elsewhere): straight to the main window.
            if !model.welcomeAsked, !model.sources.isEmpty, welcome?.step == .welcome {
                finish(nil)
            }
            if let welcome { PerfProbe.runWelcomeIfRequested(welcome: welcome, model: model) }
        }
        .onDisappear {
            // Closing the window is Skip for Now (spec §2.2): the main window from now on.
            guard !finished else { return PageLampAppDelegate.welcomeClosed() }
            welcome?.skip()
            openWindow(id: PageLampScenes.mainWindowID)
            PageLampAppDelegate.welcomeClosed()
        }
    }

    /// Tall enough for the first step without scrolling, in both languages: the student can't go
    /// on without its "I understand".
    package static let size = CGSize(width: PLSize.windowWelcomeWidth, height: PLSize.windowWelcomeHeight)

    /// To the main window (at `destination` when given), and this one closes.
    private func finish(_ destination: Destination?) {
        finished = true
        if let destination { model.destination = destination }
        if welcome?.step == .welcome { welcome?.skip() }
        openWindow(id: PageLampScenes.mainWindowID)
        dismissWindow(id: PageLampScenes.welcomeWindowID)
    }
}

/// The three steps and the step bar; the snapshot harness renders it with a flow of its own.
package struct WelcomePage: View {
    let welcome: WelcomeModel
    /// Leaves for the main window (nil: where it was).
    let finish: (Destination?) -> Void

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var understood = false
    @State private var feed = ""
    @State private var token = ""
    @FocusState private var feedFocused: Bool
    @FocusState private var tokenFocused: Bool
    @FocusState private var addressFocused: Bool
    @AccessibilityFocusState private var headingFocused: Bool

    package init(welcome: WelcomeModel, finish: @escaping (Destination?) -> Void) {
        self.welcome = welcome
        self.finish = finish
    }

    package var body: some View {
        Group {
            if standIns {
                // Offscreen a scroll view draws nothing, nor does glass: the column, then the bar.
                VStack(spacing: 0) {
                    column
                    StandInBar(secondary: secondary, primary: primary)
                }
            } else {
                // The header stays above the scroll view, which holds only the step. With the
                // header inside it, each frame of a step's push redrew the step's AppKit controls
                // (the date picker, the fields): about 20 main-thread stalls per push. Each step
                // has a scroll view of its own: it starts at its top, however far the one before
                // was scrolled.
                VStack(spacing: PLSpace.s6) {
                    header
                        .frame(width: Self.column)
                        .padding(.top, PLSpace.s10)
                    ScrollView {
                        step
                            .frame(width: Self.column)
                            .padding(.bottom, PLSpace.s6)
                            .frame(maxWidth: .infinity)
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .revealsProblems(of: welcome.form)
                    .id(welcome.step)
                    .transition(reduceMotion ? .opacity : .push(from: .trailing))
                }
                .welcomeButtonBar(secondary: secondary, primary: primary)
            }
        }
        .overlay(alignment: .topTrailing) {
            LanguageMenu()
                .padding(.top, PLSpace.s3)
                .padding(.trailing, PLSpace.s4)
        }
        .animation(reduceMotion ? PLMotion.reduced : .smooth(duration: 0.4), value: welcome.step)
        .onChange(of: welcome.step) {
            headingFocused = true
            // Added (or Back): the fields' secrets go now, not after the first sync.
            if welcome.step != .source {
                feed = ""
                token = ""
            }
        }
        .onDisappear {
            feed = ""
            token = ""
        }
    }

    /// The header and the step in one column (snapshots: offscreen a scroll view draws nothing).
    private var column: some View {
        VStack(spacing: PLSpace.s6) {
            header
            step
        }
        .frame(width: Self.column)
        .padding(.top, PLSpace.s10)
        .padding(.bottom, PLSpace.s6)
        .frame(maxWidth: .infinity)
    }

    private static let column: CGFloat = 520

    /// The current step (on screen a new one pushes in from the trailing side).
    @ViewBuilder private var step: some View {
        switch welcome.step {
        case .welcome: welcomeStep
        case .source: sourceStep
        case .sync: syncStep
        }
    }

    // MARK: - Header

    private var header: some View {
        VStack(spacing: PLSpace.s3) {
            Image(systemName: "lamp.desk")
                .font(.system(size: PLSize.glyphLamp))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(.tertiary)
                .accessibilityHidden(true)
            VStack(spacing: PLSpace.s1) {
                Text(l10n("onboarding.welcome.title"))
                    .font(PLType.largeTitle.font)
                    .multilineTextAlignment(.center)
                Text(l10n("mac.about.tagline"))
                    .font(PLType.title3.font)
                    .foregroundStyle(.secondary)
            }
            StepLine(current: welcome.step)
        }
    }

    // MARK: - Step 1: Welcome

    private var welcomeStep: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            Text(l10n("onboarding.welcome.body"))
                .paragraphLineSpacing()
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityFocused($headingFocused)
            if welcome.acknowledged {
                Callout(tone: .privacy, title: l10n("mac.settings.privacy.disclosureTitle"), message: l10n("common.disclosure.full")) {
                    DisclosureAcknowledgement()
                }
            } else {
                DisclosureGate(understood: $understood)
                if !understood {
                    Text(l10n("onboarding.welcome.acknowledgeFirst"))
                        .font(PLType.callout.font)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    // MARK: - Step 2: Add a source

    private var sourceStep: some View {
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            StepHeading(title: l10n("onboarding.source.title"), description: l10n("onboarding.source.description"))
                .accessibilityFocused($headingFocused)
            SourceKindTiles(form: welcome.form)
            switch welcome.form.kind {
            case .folderFeed:
                FolderFeedFields(form: welcome.form, feed: $feed, feedFocused: $feedFocused)
            case .canvas:
                CanvasFields(form: welcome.form, token: $token, tokenFocused: $tokenFocused, addressFocused: $addressFocused)
            }
            if welcome.form.submitting {
                HStack(spacing: PLSpace.s2) {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityHidden(true)
                    Text(welcome.form.kind == .canvas ? l10n("sources.canvasForm.submitting") : l10n("sources.folderFeed.submitting"))
                        .font(PLType.callout.font)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private func addAndContinue() async {
        guard !welcome.adding else { return }
        await welcome.addAndContinue(feedAddress: feed, token: token)
        guard welcome.step == .source else {
            feed = ""
            token = ""
            return
        }
        let form = welcome.form
        if form.feedAdded != nil || form.failures[.feed]?.kind == .auth { feed = "" }
        if form.failures[.canvas]?.kind == .auth { token = "" }
        if welcome.form.kind == .canvas {
            if welcome.form.missing.contains(.token) || welcome.form.failures[.canvas]?.kind == .auth {
                tokenFocused = true
            } else {
                addressFocused = true
            }
        } else if welcome.form.failures[.feed] != nil || welcome.form.missing.contains(.feed) {
            feedFocused = true
        }
    }

    // MARK: - Step 3: First sync

    private var syncStep: some View {
        VStack(alignment: .leading, spacing: PLSpace.s5) {
            StepHeading(title: l10n(syncCopy.title), description: syncDescription)
                .accessibilityFocused($headingFocused)
            if case .failed(let failure?) = welcome.syncState {
                Text(failure.localizedDescription(in: l10n))
                    .font(PLType.callout.font)
                    .foregroundStyle(PLColor.warning)
                    .fixedSize(horizontal: false, vertical: true)
            }
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(model.sourceRows.enumerated()), id: \.element.id) { index, row in
                    if index > 0 { Divider() }
                    FirstSyncRow(row: row)
                        .padding(.vertical, PLSpace.s3)
                }
            }
            if welcome.syncState == .running {
                Hint(l10n("mac.onboarding.backgroundHint"))
            }
            if welcome.syncState == .done || welcome.syncState == .doneWithErrors {
                SummaryStats(welcome: welcome)
                if welcome.canvasSynced {
                    Label {
                        // The desktop's note without "Download files…": the Mac has no downloads yet.
                        Text(l10n("mac.onboarding.canvasFilesNote"))
                            .paragraphLineSpacing()
                            .fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: "arrow.down.circle")
                    }
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                }
            }
        }
    }

    private var syncCopy: (title: String, description: String) {
        switch welcome.syncState {
        case .running: ("onboarding.sync.title", "onboarding.sync.description")
        case .done: ("onboarding.sync.doneTitle", "onboarding.sync.doneDescription")
        case .doneWithErrors: ("onboarding.sync.problemsTitle", "onboarding.sync.problemsDescription")
        case .failed: ("onboarding.sync.failedTitle", "onboarding.sync.failedDescription")
        }
    }

    private var syncDescription: String {
        welcome.syncState == .done && welcome.canvasSynced
            ? l10n("onboarding.sync.doneDescriptionCanvas")
            : l10n(syncCopy.description)
    }

    // MARK: - The step bar

    private var secondary: WelcomeBarButton? {
        switch welcome.step {
        case .welcome:
            WelcomeBarButton(title: l10n("mac.actions.skipForNow")) { finish(nil) }
        case .source:
            WelcomeBarButton(title: l10n("common.actions.back"), disabled: welcome.adding) {
                feed = ""
                token = ""
                welcome.back()
            }
        case .sync:
            welcome.syncState == .running
                ? WelcomeBarButton(title: l10n("mac.actions.continueInBackground"), hint: l10n("mac.onboarding.backgroundHint")) {
                    finish(.thisWeek)
                }
                : WelcomeBarButton(title: l10n("mac.actions.goToMyCourses")) { finish(.thisWeek) }
        }
    }

    private var primary: WelcomeBarButton? {
        switch welcome.step {
        case .welcome:
            let ready = welcome.acknowledged || understood
            return WelcomeBarButton(
                title: l10n("mac.actions.getStarted"),
                disabled: !ready,
                hint: ready ? nil : l10n("onboarding.welcome.acknowledgeFirst")
            ) {
                welcome.start(understood: understood)
            }
        case .source:
            return WelcomeBarButton(title: l10n("mac.actions.addAndContinue"), disabled: welcome.adding) {
                Task { await addAndContinue() }
            }
        case .sync:
            switch welcome.syncState {
            case .running:
                return nil
            case .done, .doneWithErrors:
                return WelcomeBarButton(title: l10n("mac.actions.connectYourAiApp")) { finish(.connect) }
            case .failed:
                return WelcomeBarButton(title: l10n("mac.actions.tryAgain")) {
                    Task { await welcome.runFirstSync() }
                }
            }
        }
    }
}

// MARK: - Parts

/// "Welcome · Add a source · First sync": the current step Semibold, done ones with ✓.
private struct StepLine: View {
    let current: WelcomeModel.Step
    @Environment(\.l10n) private var l10n

    var body: some View {
        HStack(spacing: PLSpace.s2) {
            ForEach(WelcomeModel.Step.allCases, id: \.self) { step in
                if step != .welcome {
                    Text(verbatim: "·").foregroundStyle(.tertiary)
                }
                HStack(spacing: PLSpace.s1) {
                    if step.rawValue < current.rawValue {
                        Image(systemName: "checkmark")
                            .foregroundStyle(PLColor.success)
                    }
                    Text(name(step))
                        .fontWeight(step == current ? .semibold : .regular)
                        .foregroundStyle(step == current ? .primary : .secondary)
                }
            }
        }
        .font(PLType.callout.font)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityText)
    }

    private func name(_ step: WelcomeModel.Step) -> String {
        switch step {
        case .welcome: l10n("onboarding.steps.welcome")
        case .source: l10n("onboarding.steps.source")
        case .sync: l10n("onboarding.steps.sync")
        }
    }

    /// "Step 2 of 3: Welcome (done), Add a source, First sync".
    private var accessibilityText: String {
        let steps = WelcomeModel.Step.allCases.map { step in
            step.rawValue < current.rawValue ? name(step) + " " + l10n("onboarding.steps.done") : name(step)
        }
        let progress = l10n("onboarding.steps.progress", [
            "step": l10n.number(current.rawValue + 1),
            "total": l10n.number(WelcomeModel.Step.allCases.count),
        ])
        return l10n.labelled(progress, steps.joined(separator: ", "))
    }
}

private struct StepHeading: View {
    let title: String
    let description: String

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            Text(title)
                .font(PLType.title2.font.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
            Text(description)
                .foregroundStyle(.secondary)
                .paragraphLineSpacing()
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// One source of the first sync: its name, status, and the bar while it syncs.
private struct FirstSyncRow: View {
    let row: SourceRow
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s2) {
            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
                Image(systemName: row.source.kind.symbol)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(verbatim: row.source.label)
                Spacer(minLength: PLSpace.s4)
                SourceStatusLabel(status: row.status)
            }
            if let fraction = row.progress?.fraction {
                if standIns {
                    BarStandIn(fraction: fraction)
                } else {
                    ProgressView(value: fraction)
                }
            } else if row.progress != nil {
                ProgressView().progressViewStyle(.linear)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// Courses · Materials · Deadlines and events, and a nudge when no course turned up.
private struct SummaryStats: View {
    let welcome: WelcomeModel
    @Environment(\.l10n) private var l10n

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            Text(l10n("onboarding.sync.summaryLabel"))
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
            HStack(spacing: PLSpace.s4) {
                stat(welcome.courses, "onboarding.sync.courses")
                stat(welcome.materials, "onboarding.sync.materials")
                stat(welcome.events, "onboarding.sync.events")
            }
            if welcome.courses == 0 {
                Hint(l10n("onboarding.sync.noCourses"))
            }
        }
    }

    private func stat(_ value: Int, _ key: String) -> some View {
        VStack(spacing: PLSpace.s1) {
            Text(l10n.number(value))
                .font(PLType.title1.font)
                .monospacedDigit()
            Text(l10n(key))
                .font(PLType.callout.font)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(PLSpace.s3)
        .calloutSurface(.quaternary)
        .accessibilityElement(children: .combine)
    }
}

/// The language menu, live (spec §3.6).
private struct LanguageMenu: View {
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        @Bindable var model = model
        if standIns {
            FieldStandIn(text: model.language.title(l10n: l10n, preferredLanguages: SystemLanguages.preferred))
                .fixedSize()
        } else {
            Picker(l10n("settings.appearance.language"), selection: $model.language) {
                ForEach(AppLanguage.allCases, id: \.self) { language in
                    Text(language.title(l10n: l10n, preferredLanguages: SystemLanguages.preferred))
                        .tag(language)
                }
            }
            .pickerStyle(.menu)
            .labelsHidden()
            .fixedSize()
        }
    }
}

/// The step bar offscreen: glass draws nothing there, so plain bordered buttons in its place.
private struct StandInBar: View {
    let secondary: WelcomeBarButton?
    let primary: WelcomeBarButton?

    var body: some View {
        HStack(spacing: PLSpace.s3) {
            if let secondary {
                Button(secondary.title, action: secondary.action)
                    .buttonStyle(.bordered)
                    .disabled(secondary.disabled)
            }
            Spacer(minLength: 0)
            if let primary {
                Button(primary.title, action: primary.action)
                    .buttonStyle(.borderedProminent)
                    .disabled(primary.disabled)
            }
        }
        .controlSize(.large)
        .padding(.horizontal, PLSpace.s5)
        .padding(.bottom, PLSpace.s4)
    }
}
