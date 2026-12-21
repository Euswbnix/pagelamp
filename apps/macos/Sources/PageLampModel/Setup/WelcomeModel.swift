// The welcome window's flow (spec §3.6): Welcome (the full AI disclosure and "I understand"),
// Add a source (the Add Source form), First sync (per-source progress, then what was found).
// The Tauri app's onboarding steps, in Swift.

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class WelcomeModel {
    public enum Step: Int, CaseIterable, Sendable {
        case welcome
        case source
        case sync
    }

    /// Step 3's state.
    public enum SyncState: Equatable, Sendable {
        case running
        case done
        /// Some sources didn't sync ("Almost there").
        case doneWithErrors
        /// The sync didn't run (busy, …): Try Again.
        case failed(PageLampFailure?)
    }

    /// Set from outside only by the performance probe (which steps without acknowledging).
    public package(set) var step: Step = .welcome
    public private(set) var syncState: SyncState = .running
    /// The first sync's results (step 3's counts).
    public private(set) var results: [SourceSyncResult] = []
    public let form: AddSourceForm
    /// Add and Continue is running (the parts, then the hand-over): it and Back wait.
    public private(set) var adding = false

    @ObservationIgnored private let model: AppModel
    /// The parts added here reached the shell (Add and Continue, or a skip handed them over).
    @ObservationIgnored private var handedOver = false

    public init(model: AppModel) {
        self.model = model
        form = model.makeAddSourceForm()
    }

    /// The disclosure is confirmed (now, or before): Get Started is enabled.
    public var acknowledged: Bool { model.disclosureAcknowledgedAt != nil }

    /// Get Started: confirms the disclosure, then the source step.
    public func start(understood: Bool) {
        guard understood || acknowledged else { return }
        if !acknowledged { model.setDisclosureAcknowledged(true) }
        step = .source
    }

    public func back() {
        guard step == .source, !adding else { return }
        step = .welcome
    }

    /// Add and Continue: adds the source(s), then syncs everything once. The feed address and
    /// the token come from their fields, which keep them until added or rejected. Once at a time:
    /// a second press while it runs does nothing.
    public func addAndContinue(feedAddress: String, token: String) async {
        guard !adding, step == .source else { return }
        adding = true
        defer { adding = false }
        let records: [SourceRecord]?
        switch form.kind {
        case .folderFeed: records = await form.submitFolderFeed(feedAddress: feedAddress)
        case .canvas: records = await form.submitCanvas(token: token).map { [$0] }
        }
        guard let records else { return }
        handedOver = true
        await model.sourcesAdded(records, sync: false)
        step = .sync
        await runFirstSync()
    }

    /// Syncs every source once (after a sync that is running ends). Try Again runs it again.
    public func runFirstSync() async {
        syncState = .running
        switch await model.syncWhenFree() {
        case .finished(let results):
            self.results = results
            syncState = results.allSatisfy(\.ok) ? .done : .doneWithErrors
        case .failed(let failure):
            syncState = .failed(failure)
        case .notStarted:
            syncState = .failed(nil)
        }
    }

    /// What the run found.
    public var courses: Int { results.reduce(0) { $0 + Int($1.courses) } }
    public var materials: Int { results.reduce(0) { $0 + Int($1.materials) } }
    public var events: Int { results.reduce(0) { $0 + Int($1.events) } }

    /// A Canvas source synced: its files aren't downloaded by a sync (a download can count as
    /// viewing them), so "everything is on this computer" would be wrong.
    public var canvasSynced: Bool { results.contains { $0.kind == .canvas && $0.ok } }

    /// Skip for Now, or the window closed before the end: the main window from now on. A part
    /// already added (the folder of a folder + feed whose feed failed) reaches the shell, unsynced,
    /// as when Add Source is cancelled.
    public func skip() {
        model.skipWelcome()
        let added = [form.folderAdded, form.feedAdded].compactMap(\.self)
        guard !handedOver, !added.isEmpty else { return }
        handedOver = true
        Task { await model.sourcesAdded(added, sync: false) }
    }
}
