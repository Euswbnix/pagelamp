// Sources & Sync (spec §3.3, M1): each source's status, problem and live progress, derived from
// the shell data (`AppModel.sources`, `status`) and the running sync (`syncProgress`, `lastRun`).
// Views only render a `SourceRow`.

import Foundation
import PageLampKit

/// The non-secret settings of a source (`SourceRecord.config`, untyped JSON from the core).
/// The one Swift adapter until the facade types it (spec §13 #6). Never holds a secret.
public struct SourceConfig: Equatable, Sendable {
    /// Canvas: the address the student opens Canvas at.
    public var baseURL: URL?
    /// Folder: the course folder.
    public var path: String?
    /// Folder: the term start the student entered ("YYYY-MM-DD").
    public var termStart: String?
    /// Canvas: the account's display name from when the token was checked (never an email or id).
    public var accountName: String?

    public init(baseURL: URL? = nil, path: String? = nil, termStart: String? = nil, accountName: String? = nil) {
        self.baseURL = baseURL
        self.path = path
        self.termStart = termStart
        self.accountName = accountName
    }

    /// Reads the known string fields; anything missing, empty or malformed is nil.
    public init(json: String) {
        let object = OrderedJSON(parsing: json)
        func string(_ key: String) -> String? {
            guard case .string(let value)? = object?[key] else { return nil }
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        self.init(
            baseURL: string("base_url").flatMap { text in
                // Only web addresses become links.
                URL(string: text).flatMap { ["http", "https"].contains($0.scheme?.lowercased() ?? "") ? $0 : nil }
            },
            path: string("path"),
            termStart: string("term_start"),
            accountName: string("account_name")
        )
    }
}

/// A source's state in its header: glyph + words, never colour alone.
public enum SourceStatus: Equatable, Sendable {
    case ok
    /// Added but never synced.
    case neverSynced
    /// Part of the running sync, not started yet.
    case waiting
    /// Being synced now ("Syncing · 12 of 40").
    case syncing(current: UInt32?, total: UInt32?)
    /// The keychain asks the student before it gives out the source's token or address, so an
    /// automatic sync left it out (`AppModel.waitsForKeychain`).
    case waitsForKeychain
    /// The last sync of this source failed.
    case failed(SourceErrorKind)
}

/// Why a source needs the student (S7): in its problem callout on Sources & Sync, in This
/// Week's callouts and in a course's header. One reading of `last_error_kind` for every screen.
public enum SourceProblem: Equatable, Sendable {
    /// Its token or feed address was rejected: the fix is to replace it (the arbiter's (2)).
    case expired(CapsuleState.Attention.Fix)
    /// Anything else (folder missing, can't connect, …); the core's English message says more.
    case failed(SourceErrorKind)

    /// The problem of a source whose last sync failed; nil when it is fine.
    public init?(source: SourceRecord?) {
        guard let source, let kind = source.lastErrorKind else { return nil }
        if kind == .authExpiredOrRevoked, source.kind != .folder {
            self = .expired(source.kind == .ical ? .replaceFeed : .replaceToken)
        } else {
            self = .failed(kind)
        }
    }

    /// Replace Token… / Replace Feed Address…, when the student must replace a secret.
    public var fix: CapsuleState.Attention.Fix? {
        if case .expired(let fix) = self { return fix }
        return nil
    }
}

/// The running source's progress line.
public struct SourceLiveProgress: Equatable, Sendable {
    /// The core's latest progress message (English; shown tagged English).
    public var message: String?
    public var current: UInt32?
    public var total: UInt32?
    /// 0…1 when the core reports a total.
    public var fraction: Double?
}

/// What the last finished run did for this source (shown until Hide Results).
public struct SourceLastRun: Equatable, Sendable {
    public var ok: Bool
    public var errorKind: SourceErrorKind?
    /// The core's English error.
    public var error: String?
    /// Distinct warnings (skipped files and similar), in order.
    public var warnings: [String]
}

/// Everything the Sources page shows for one source.
public struct SourceRow: Equatable, Sendable, Identifiable {
    public var source: SourceRecord
    public var config: SourceConfig
    public var status: SourceStatus
    /// Why its last sync failed. None while the source waits for the keychain: the question comes
    /// before a sync can fail, so that error is older.
    public var problem: SourceProblem?
    /// Only while this source is being synced.
    public var progress: SourceLiveProgress?
    /// Warnings of the running sync so far.
    public var liveWarnings: [String]
    public var lastRun: SourceLastRun?

    public var id: String { source.id }

    /// Canvas and calendar feeds keep a secret (token / feed address) that can be replaced.
    public var hasSecret: Bool { source.kind == .canvas || source.kind == .ical }
}

extension AppModel {
    /// One row per source, in the core's order, with the running one's numbers.
    public var sourceRows: [SourceRow] {
        SourceRow.rows(sources: sources, waiting: sourcesWaitingForKeychain, progress: syncProgress, lastRun: isSyncing ? nil : lastRun)
    }

    /// The same rows without the running source's numbers, message and warnings: they change when
    /// a source starts or ends, not at each step. The Sources page is drawn from them; the views
    /// that show the numbers read `liveProgress(of:)`.
    public var sourceOutlineRows: [SourceRow] {
        SourceRow.rows(sources: sources, waiting: sourcesWaitingForKeychain, progress: syncOutline, lastRun: isSyncing ? nil : lastRun)
    }

    /// The numbers and the message of a source while it is being synced; nil otherwise.
    public func liveProgress(of source: SourceRecord) -> SourceLiveProgress? {
        syncProgress.flatMap { SourceRow.live(of: source, progress: $0) }
    }

    /// The running sync's warnings about a source so far, each once.
    public func liveWarnings(of source: SourceRecord) -> [String] {
        SourceRow.unique(syncProgress?.warnings[source.id] ?? [])
    }

    /// The Sources page's tint candidates (`SourceRow.primaryActionCandidates`) from the sources
    /// alone: the page and the toolbar read them without following a sync's progress.
    public var sourcesPrimaryCandidates: [PrimaryActionCandidate] {
        SourceRow.primaryActionCandidates(sources: sources, waiting: sourcesWaitingForKeychain)
    }

    /// The sources whose token or address the keychain gives out only after asking the student. An
    /// automatic sync never asks, so it left them out; Sync Now asks.
    public var sourcesWaitingForKeychain: Set<String> { Set(status?.waitsForKeychain ?? []) }

    public func waitsForKeychain(_ source: SourceRecord) -> Bool {
        status?.waitsForKeychain.contains(source.id) ?? false
    }

    /// What is wrong with a source, on every screen: nothing while it waits for the keychain (see
    /// `SourceRow.problem`).
    public func problem(of source: SourceRecord?) -> SourceProblem? {
        guard let source, !waitsForKeychain(source) else { return nil }
        return SourceProblem(source: source)
    }

    /// A course's source, when its page has something to say about it: the alert, and the fix as a
    /// candidate for the page's tint.
    public func sourceInTrouble(id: String) -> SourceRecord? {
        sources.first { $0.id == id && problem(of: $0) != nil }
    }

    /// The sources This Week says something about: those waiting for the keychain and those whose
    /// last sync failed, in list order.
    public var sourcesToMention: [SourceRecord] {
        let waiting = sourcesWaitingForKeychain
        return sources.filter { waiting.contains($0.id) || $0.lastErrorKind != nil }
    }
}

extension SourceRow {
    /// Derives the rows; `progress` is the running sync (nil when idle).
    public static func rows(
        sources: [SourceRecord], waiting: Set<String> = [], progress: SyncProgress?, lastRun: SyncRun?
    ) -> [SourceRow] {
        sources.map { source in
            let waits = waiting.contains(source.id)
            return SourceRow(
                source: source,
                config: SourceConfig(json: source.config),
                status: status(of: source, sources: sources, waits: waits, progress: progress),
                problem: waits ? nil : SourceProblem(source: source),
                progress: progress.flatMap { live(of: source, progress: $0) },
                liveWarnings: unique(progress?.warnings[source.id] ?? []),
                lastRun: lastRun?.result(for: source.id).map { result in
                    SourceLastRun(
                        ok: result.ok,
                        errorKind: result.ok ? nil : (result.errorKind ?? .other),
                        error: result.error,
                        warnings: unique(result.warnings)
                    )
                }
            )
        }
    }

    private static func status(of source: SourceRecord, sources: [SourceRecord], waits: Bool, progress: SyncProgress?) -> SourceStatus {
        if let progress {
            if let outcome = progress.outcomes[source.id] {
                return outcome.ok ? .ok : .failed(outcome.errorKind ?? .other)
            }
            if progress.sourceId == source.id {
                return .syncing(current: progress.current, total: progress.total)
            }
            // A Sync All covers every source; a single-source run only the one it started.
            if progress.sourceCount >= sources.count, sources.count > 1 {
                return .waiting
            }
        }
        if waits { return .waitsForKeychain }
        if let kind = source.lastErrorKind { return .failed(kind) }
        return source.lastSyncedAt == nil ? .neverSynced : .ok
    }

    fileprivate static func live(of source: SourceRecord, progress: SyncProgress) -> SourceLiveProgress? {
        guard progress.sourceId == source.id, progress.outcomes[source.id] == nil else { return nil }
        return SourceLiveProgress(
            message: progress.message,
            current: progress.current,
            total: progress.total,
            fraction: progress.fraction
        )
    }

    fileprivate static func unique(_ items: [String]) -> [String] {
        var seen = Set<String>()
        return items.filter { seen.insert($0).inserted }
    }
}

// MARK: - The sync details

/// What the sync details (the status capsule's popover) say of one source.
public enum SyncDetail: Equatable, Sendable {
    /// Its turn in the running sync hasn't come.
    case waiting
    case syncing(current: UInt32?, total: UInt32?)
    /// In the running sync or the last one.
    case done
    /// nil: without a kind.
    case failed(SourceErrorKind?)
    /// The keychain asks the student first (`AppModel.waitsForKeychain`): before the last run's result
    /// and any older error.
    case waitsForKeychain
    case synced(Date)
    case neverSynced
}

extension AppModel {
    public func syncDetail(of source: SourceRecord) -> SyncDetail {
        if let progress = syncProgress {
            if let outcome = progress.outcomes[source.id] { return outcome.ok ? .done : .failed(outcome.errorKind) }
            if progress.sourceId == source.id { return .syncing(current: progress.current, total: progress.total) }
            return .waiting
        }
        if waitsForKeychain(source) { return .waitsForKeychain }
        if let result = lastRun?.result(for: source.id) { return result.ok ? .done : .failed(result.errorKind) }
        if let kind = source.lastErrorKind { return .failed(kind) }
        return source.lastSyncedAt.map(SyncDetail.synced) ?? .neverSynced
    }
}

// MARK: - The page's tinted action

extension SourceRow {
    /// The Sources page's candidates for its one tinted action (spec §3.0), in page order: each
    /// rejected token's or feed address's Replace…, then Sync All.
    public static func primaryActionCandidates(_ rows: [SourceRow]) -> [PrimaryActionCandidate] {
        let fixes: [PrimaryActionCandidate] = rows.compactMap { row in
            row.problem?.fix == nil ? nil : .fixSource(row.id)
        }
        return fixes + [.pagePrimary]
    }

    /// The same candidates from the sources (a row's problem comes from its source alone).
    public static func primaryActionCandidates(sources: [SourceRecord], waiting: Set<String> = []) -> [PrimaryActionCandidate] {
        let fixes: [PrimaryActionCandidate] = sources.compactMap { source in
            waiting.contains(source.id) || SourceProblem(source: source)?.fix == nil ? nil : .fixSource(source.id)
        }
        return fixes + [.pagePrimary]
    }
}
