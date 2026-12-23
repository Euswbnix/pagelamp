// Add Source, Replace and Remove (spec §3.3 W6a–W6d) and the welcome window (§3.6) for the
// snapshot catalogue: each sheet and step in the states the student can meet. The Remove
// question is a system dialog (it doesn't render offscreen): its words render in a stand-in.

import SwiftUI
import PageLamp
import PageLampKit
import PageLampModel

enum SourceSheetSnapshots {
    static let pages: [SnapshotPage] = sheetPages + welcomePages

    private static let ignore: () -> Void = {}
    private static let canvasId = "canvas:canvas.demo.test"

    // MARK: Sheets

    static let sheetPages: [SnapshotPage] = [
        // Before the first source: the disclosure gate, a dropped folder filled in.
        SnapshotPage(name: "sources-add-folder", width: AddSourceSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .empty)) { model in
            AnyView(AddSourceSheet(model: model, folder: "/Users/demo/Documents/Courses", done: ignore))
        },
        // The folder was added, the feed address was refused: the folder stays added.
        SnapshotPage(name: "sources-add-feed-error", width: AddSourceSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .empty)) { model in
            model.setDisclosureAcknowledged(true)
            let form = model.makeAddSourceForm(folder: "/Users/demo/Documents/Courses")
            form.usesTermStart = true
            _ = await form.submitFolderFeed(feedAddress: "https://lms.example.edu/404.ics")
            return AnyView(AddSourceSheet(model: model, form: form, done: ignore))
        },
        // Canvas: the notice above the fields, an http address, a refused token.
        SnapshotPage(name: "sources-add-canvas-error", width: AddSourceSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .demo)) { model in
            model.setDisclosureAcknowledged(true)
            let form = model.makeAddSourceForm()
            form.choose(.canvas)
            form.canvasAddress = "http://lms.example.edu"
            _ = await form.submitCanvas(token: "expired-0000")
            return AnyView(AddSourceSheet(model: model, form: form, done: ignore))
        },
        SnapshotPage(name: "sources-replace-token", width: ReplaceSecretSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .expired)) { model in
            let source = model.sources.first { $0.id == canvasId }!
            let failure = PageLampFailure(kind: .auth, message: "Canvas rejected this token. It may have expired or been revoked.")
            return AnyView(ReplaceSecretSheet(model: model, source: source, failure: failure, done: ignore))
        },
        SnapshotPage(name: "sources-replace-feed", width: ReplaceSecretSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .demo)) { model in
            let source = model.sources.first { $0.kind == .ical }!
            return AnyView(ReplaceSecretSheet(model: model, source: source, done: ignore))
        },
        SnapshotPage(name: "sources-remove-question", width: 420, minHeight: 0, setup: SnapshotSetup(scenario: .demo)) { model in
            let source = model.sources.first { $0.id == canvasId }!
            let preview = SourceRemovalPreview(
                downloadedFiles: 12, downloadedBytes: 34_000_000, uncountedFolders: [],
                sharedFolders: ["DEMO205-205"], linkedFolders: []
            )
            return AnyView(RemovalQuestionStandIn(source: source, preview: preview, l10n: model.l10n))
        },
        SnapshotPage(name: "sources-remove-result", width: SourceRemovalResultSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .demo)) { model in
            let source = model.sources.first { $0.id == canvasId }!
            let removal = SourceRemoval(
                folders: [
                    SourceFolder(name: "DEMO205-205", outcome: .inTrash, path: nil),
                    SourceFolder(name: "DEMO099-99", outcome: .notMoved, path: "/Users/demo/Library/Application Support/PageLamp/downloads/DEMO099-99"),
                ],
                secretLeft: true, backupLeft: false
            )
            return AnyView(SourceRemovalResultSheet(source: source, outcome: .success(removal), done: ignore))
        },
        SnapshotPage(name: "sources-remove-failed", width: SourceRemovalResultSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .demo)) { model in
            let source = model.sources.first { $0.id == canvasId }!
            let failure = PageLampFailure(kind: .busy, message: "A sync is running. Try again when it has finished.")
            return AnyView(SourceRemovalResultSheet(source: source, outcome: .failure(failure), done: ignore))
        },
        // It failed after moving folders (the source stays): where they are now.
        SnapshotPage(name: "sources-remove-failed-folders", width: SourceRemovalResultSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .demo)) { model in
            let source = model.sources.first { $0.id == canvasId }!
            let failure = PageLampFailure(
                kind: .internal, message: "The database is locked.",
                folders: [SourceFolder(name: "DEMO205-205", outcome: .inTrash, path: nil)]
            )
            return AnyView(SourceRemovalResultSheet(source: source, outcome: .failure(failure), done: ignore))
        },
    ]

    // MARK: Welcome window

    private static let welcomeWidth = WelcomeWindow.size.width
    private static let welcomeHeight = WelcomeWindow.size.height

    static let welcomePages: [SnapshotPage] = [
        SnapshotPage(name: "welcome-1", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .empty)) { model in
            AnyView(WelcomePage(welcome: WelcomeModel(model: model)) { _ in })
        },
        SnapshotPage(name: "welcome-2-folder", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .empty)) { model in
            let welcome = WelcomeModel(model: model)
            welcome.start(understood: true)
            welcome.form.setFolder("/Users/demo/Documents/Courses")
            return AnyView(WelcomePage(welcome: welcome) { _ in })
        },
        SnapshotPage(name: "welcome-2-canvas", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .empty)) { model in
            let welcome = WelcomeModel(model: model)
            welcome.start(understood: true)
            welcome.form.choose(.canvas)
            welcome.form.canvasAddress = "https://lms.example.edu"
            return AnyView(WelcomePage(welcome: welcome) { _ in })
        },
        // Mid-run: per-source progress and Continue in the Background.
        SnapshotPage(name: "welcome-3-syncing", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .empty, syncStep: .milliseconds(40))) { model in
            let welcome = WelcomeModel(model: model)
            welcome.start(understood: true)
            welcome.form.setFolder("/Users/demo/Documents/Courses")
            Task { await welcome.addAndContinue(feedAddress: "https://lms.example.edu/feed.ics", token: "") }
            _ = await SetupSnapshots.waitUntil {
                welcome.step == .sync && (model.syncProgress?.current ?? 0) >= 2
            }
            return AnyView(WelcomePage(welcome: welcome) { _ in })
        },
        SnapshotPage(name: "welcome-3-done", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .empty)) { model in
            let welcome = WelcomeModel(model: model)
            welcome.start(understood: true)
            welcome.form.choose(.canvas)
            welcome.form.canvasAddress = "https://lms.example.edu"
            await welcome.addAndContinue(feedAddress: "", token: "demo-token-0000")
            return AnyView(WelcomePage(welcome: welcome) { _ in })
        },
        // The folder source can't be read: "Almost there".
        SnapshotPage(name: "welcome-3-problems", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .error)) { model in
            let welcome = WelcomeModel(model: model)
            welcome.start(understood: true)
            await welcome.addAndContinue(feedAddress: "https://lms.example.edu/other.ics", token: "")
            return AnyView(WelcomePage(welcome: welcome) { _ in })
        },
        // The command line holds the sync: "The sync didn't run" and Try Again.
        SnapshotPage(name: "welcome-3-failed", width: welcomeWidth, minHeight: welcomeHeight, setup: SnapshotSetup(scenario: .busy)) { model in
            let welcome = WelcomeModel(model: model)
            welcome.start(understood: true)
            await welcome.addAndContinue(feedAddress: "https://lms.example.edu/other.ics", token: "")
            return AnyView(WelcomePage(welcome: welcome) { _ in })
        },
    ]
}

/// The Remove question's words as the system dialog shows them (icon, title, message, buttons).
private struct RemovalQuestionStandIn: View {
    let source: SourceRecord
    let preview: SourceRemovalPreview?
    let l10n: L10n

    var body: some View {
        VStack(spacing: PLSnapshotSpace.gap) {
            Image(systemName: "trash")
                .font(.system(size: 40))
                .foregroundStyle(.secondary)
            Text(l10n("sources.remove.title", ["label": source.label]))
                .font(.headline)
                .multilineTextAlignment(.center)
            Text(SourceRemovalText.question(source: source, preview: preview, l10n: l10n).joined(separator: "\n\n"))
                .font(.callout)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            VStack(spacing: 8) {
                Button(l10n("common.actions.cancel")) {}
                    .buttonStyle(.borderedProminent)
                    .frame(maxWidth: .infinity)
                Button(l10n("mac.sources.remove.confirm"), role: .destructive) {}
                    .buttonStyle(.bordered)
                    .frame(maxWidth: .infinity)
            }
            .controlSize(.large)
        }
        .padding(20)
    }
}

private enum PLSnapshotSpace {
    static let gap: CGFloat = 12
}
