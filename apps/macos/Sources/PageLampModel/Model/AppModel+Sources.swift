// Adding, fixing and removing sources (spec §3.3) and the welcome window's part of the shell
// (§3.6): the calls the sheets make, the sync that follows an addition, the AI disclosure's
// acknowledgement and the launch hint.
//
// A secret (a Canvas token, a feed address) is handed through as an argument and never stored:
// the sheet's field holds it until it is added or rejected, and nothing here keeps it.

import Foundation
import PageLampKit

/// What the sheet over the main window shows.
public enum SourceSheet: Identifiable, Equatable, Sendable {
    /// Add Source; `folder` when a folder was dropped on Sources & Sync.
    case add(folder: String?)
    /// Replace Token… / Replace Feed Address….
    case replace(SourceRecord)
    /// What removing the source did: folders that went to the Trash or stayed, a secret or
    /// backup left behind.
    case removed(SourceRecord, SourceRemoval)
    /// Removing failed: why.
    case removeFailed(SourceRecord, PageLampFailure)

    public var id: String {
        switch self {
        case .add: "add"
        case .replace(let source): "replace:\(source.id)"
        case .removed(let source, _): "removed:\(source.id)"
        case .removeFailed(let source, _): "removeFailed:\(source.id)"
        }
    }
}

/// Remove…'s question: the source, and (Canvas) what its download folders hold, when the core
/// could count it.
public struct RemovalQuestion: Equatable, Sendable, Identifiable {
    public var source: SourceRecord
    public var preview: SourceRemovalPreview?

    public init(source: SourceRecord, preview: SourceRemovalPreview?) {
        self.source = source
        self.preview = preview
    }

    public var id: String { source.id }
}

/// How a sync the app was asked to start went.
public enum SyncAttempt: Equatable, Sendable {
    /// Not started: the data isn't loaded, or this app is syncing already.
    case notStarted
    case finished([SourceSyncResult])
    /// The call failed (`.busy` while the command line syncs, …).
    case failed(PageLampFailure)
}

extension AppModel {
    // MARK: - The AI disclosure (ARCHITECTURE rule 8)

    /// "I understand" ticked or cleared. Kept in the app's settings until the core shares it
    /// with the other apps (spec §13 #1).
    public func setDisclosureAcknowledged(_ acknowledged: Bool) {
        let now: Date? = acknowledged ? clock() : nil
        settings.disclosureAcknowledgedAt = now
        disclosureAcknowledgedAt = now
    }

    // MARK: - The welcome window

    /// A source exists: the next launch opens the main window.
    func noteSourcesExist() {
        guard needsWelcome else { return }
        settings.hasSourcesOrSkipped = true
        needsWelcome = false
    }

    /// Skip for Now (or closing the welcome window): the main window from now on.
    public func skipWelcome() {
        settings.hasSourcesOrSkipped = true
        needsWelcome = false
    }

    /// Window ▸ Set Up PageLamp… and the empty page's button: the welcome window again.
    public func requestWelcome() {
        welcomeAsked = true
    }

    // MARK: - Add Source

    /// A new Add Source form (the sheet's, the welcome window's).
    public func makeAddSourceForm(folder: String? = nil) -> AddSourceForm {
        AddSourceForm(service: service, calendar: calendar, today: clock(), folder: folder) { [weak self] in
            self?.l10n("common.sourceKind.ical") ?? ""
        }
    }

    /// Opens Add Source on Sources & Sync (with a dropped folder filled in); not over another
    /// source sheet or question (`canShowAddSource`).
    public func showAddSource(folder: String? = nil) {
        guard canShowAddSource else { return }
        destination = .sources
        sourceSheet = .add(folder: folder)
    }

    /// Checks the token with Canvas and adds the source. The token isn't kept.
    public func addCanvasSource(baseUrl: String, token: String) async throws(PageLampFailure) -> SourceRecord {
        try await service.addCanvasSource(baseUrl: baseUrl, token: token)
    }

    public func addFolderSource(path: String, termStart: String?, label: String?) async throws(PageLampFailure) -> SourceRecord {
        try await service.addFolderSource(path: path, termStart: termStart, label: label)
    }

    /// Checks the feed and adds it. The address isn't kept.
    public func addIcalSource(feedUrl: String, label: String?) async throws(PageLampFailure) -> SourceRecord {
        try await service.addIcalSource(feedUrl: feedUrl, label: label)
    }

    /// Sources were added: the shell shows them, and they sync (one: that one; more: all) now,
    /// or as soon as the running sync ends. `sync: false` when the caller runs the sync itself
    /// (the welcome window's first sync).
    public func sourcesAdded(_ records: [SourceRecord], sync: Bool = true) async {
        guard !records.isEmpty else { return }
        noteSourcesExist()
        await refresh()
        guard sync else { return }
        let only = records.count == 1 ? records[0].id : nil
        await syncWhenFree(sourceId: only)
    }

    /// Starts a sync once this app's running sync has ended (another process's sync still
    /// answers `.busy`).
    @discardableResult
    public func syncWhenFree(sourceId: String? = nil) async -> SyncAttempt {
        while isSyncing {
            await withCheckedContinuation { syncEndWaiters.append($0) }
        }
        return await runSync(sourceId: sourceId)
    }

    // MARK: - Replace

    /// Replaces a rejected token or feed address (checked like adding). The secret isn't kept.
    /// The capsule then says so, with Sync Now to catch up.
    public func replaceSecret(sourceId: String, secret: String) async throws(PageLampFailure) {
        let record = try await service.updateSourceSecret(sourceId: sourceId, secret: secret)
        await refresh()
        guard !isSyncing else { return }
        capsule = .replaced(.init(
            sourceId: record.id, sourceLabel: record.label, fix: record.kind == .ical ? .replaceFeed : .replaceToken
        ))
        hideCapsule(after: timing.failedCapsule)
    }

    // MARK: - Remove

    /// Whether Add Source… (File menu) can open: the data is loaded and no source sheet or
    /// question is up (it would replace a removal's result, or a replace in flight).
    public var canShowAddSource: Bool {
        phase == .ready && sourceSheet == nil && removalQuestion == nil && removingSourceId == nil
    }

    /// Remove…: asks first (`removalQuestion`). For Canvas the question waits for the download
    /// folders' count, at most `Timing.removalCount`: the system alert that asks can't change its
    /// text once shown, so a count that comes later is left out, and the question says the same
    /// without it (as when the core can't tell). Only the latest Remove… asks, and none over what
    /// came up while it waited (a sheet, another question, a sync, another data source).
    public func askToRemove(_ source: SourceRecord) async {
        guard removingSourceId == nil else { return }
        removalAsks += 1
        let ask = removalAsks
        guard source.kind == .canvas else {
            removalQuestion = RemovalQuestion(source: source, preview: nil)
            return
        }
        let generation = serviceGeneration
        let preview = await removalCount(source.id)
        guard ask == removalAsks, generation == serviceGeneration, canShowAddSource,
              !isSyncing, !externalSyncRunning else { return }
        removalQuestion = RemovalQuestion(source: source, preview: preview)
    }

    /// The source's download count, or nil when the core can't tell or takes longer than
    /// `Timing.removalCount`. The first answer wins; a slow read isn't waited for.
    private func removalCount(_ sourceId: String) async -> SourceRemovalPreview? {
        let service = self.service
        let sleep = timing.sleep
        let wait = timing.removalCount
        let (answers, answer) = AsyncStream.makeStream(of: SourceRemovalPreview?.self)
        Task {
            answer.yield(try? await service.sourceRemovalPreview(sourceId: sourceId))
            answer.finish()
        }
        let timer = Task {
            await sleep(wait)
            answer.yield(nil)
            answer.finish()
        }
        defer { timer.cancel() }
        for await first in answers { return first }
        return nil
    }

    /// Removes the source, one at a time. When folders were moved, or a secret or backup was
    /// left, the result sheet says where they are; a failure says why (and the list is read
    /// again: folders may have moved, or the source may be gone).
    public func removeSource(_ source: SourceRecord) async {
        guard removingSourceId == nil else { return }
        removalQuestion = nil
        removingSourceId = source.id
        defer { removingSourceId = nil }
        let removal: SourceRemoval
        do {
            removal = try await service.removeSource(sourceId: source.id)
        } catch {
            showRemovalResult(.removeFailed(source, error))
            await refresh()
            return
        }
        // The capsule's "replaced" (and its Sync Now) and the last run's lines name a source
        // that is gone. (An attention for it clears with the refresh.)
        if case .replaced(let replaced) = capsule, replaced.sourceId == source.id {
            capsule = .hidden
        }
        if let run = lastRun {
            let results = run.results.filter { $0.sourceId != source.id }
            lastRun = results.isEmpty ? nil : SyncRun(finishedAt: run.finishedAt, results: results)
        }
        await refresh()
        if !removal.folders.isEmpty || removal.secretLeft || removal.backupLeft {
            showRemovalResult(.removed(source, removal))
        }
    }

    /// A removal's result, unless one is shown already (its folder list stays until Done).
    private func showRemovalResult(_ sheet: SourceSheet) {
        switch sourceSheet {
        case .removed, .removeFailed: return
        default: sourceSheet = sheet
        }
    }
}
