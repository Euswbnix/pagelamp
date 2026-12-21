// The one error type the UI handles (spec §7.3: Swift maps codes, never English).

import Foundation
import PageLampKit

/// A failed PageLamp call: what kind of failure, the backend's English message and, for AI
/// runs, the facade's codes (why a run was blocked, what the model's service said), so the UI
/// words each one and offers what it allows (e.g. "Generate anyway" past the budget).
///
/// Show `localizedDescription(in:)` (or `errorDescription`) to the student. `message` is the
/// backend's own English text: show it verbatim only where the Tauri app does (tagged English),
/// e.g. a source's last error; never as the headline.
public struct PageLampFailure: Error, Equatable, Hashable, Sendable {
    public enum Kind: String, CaseIterable, Sendable {
        /// Token or feed address rejected (expired, revoked, wrong).
        case auth
        /// Could not reach the server.
        case network
        /// Bad input.
        case invalid
        /// The course, source or material does not exist.
        case notFound = "not_found"
        /// A course reference matched several courses.
        case ambiguous
        /// Another window or command is syncing.
        case busy
        /// The database was written by a newer PageLamp, or is older and not migrated.
        case schema
        /// PageLamp didn't send it to a model (the course's AI settings, no model chosen, the
        /// budget, …); the facade's `BlockReason` says which.
        case blocked
        /// The model or its service failed (key rejected, quota, timeout, …).
        case model
        /// Stopped on request (e.g. a sync the student cancelled).
        case cancelled
        /// Anything else (database, keychain, I/O).
        case `internal`
        /// The core hit a bug (a Rust panic).
        case panic
    }

    public let kind: Kind
    public let message: String
    /// `.blocked`: why the facade refused the run (nil for a refusal it didn't name).
    public let blocked: BlockReason?
    /// `.model`: what went wrong with the model or its service.
    public let modelError: ModelErrorKind?
    /// `.model`: how long the service asked to wait before trying again.
    public let retryAfterSecs: UInt32?
    /// `removeSource` that failed after moving download folders: where each one is now (the
    /// facade's `AppError.folders`, on every case of the FFI error; the result sheet lists them as
    /// the desktop does). Empty otherwise.
    public let folders: [SourceFolder]

    public init(
        kind: Kind,
        message: String,
        blocked: BlockReason? = nil,
        modelError: ModelErrorKind? = nil,
        retryAfterSecs: UInt32? = nil,
        folders: [SourceFolder] = []
    ) {
        self.kind = kind
        self.message = message
        self.blocked = blocked
        self.modelError = modelError
        self.retryAfterSecs = retryAfterSecs
        self.folders = folders
    }

    /// Maps the facade's error (every case, exhaustively), with the folders a failed removal
    /// had moved.
    public init(_ error: PageLampError) {
        switch error {
        case .Auth(let message, let folders): self.init(kind: .auth, message: message, folders: folders)
        case .Network(let message, let folders): self.init(kind: .network, message: message, folders: folders)
        case .Invalid(let message, let folders): self.init(kind: .invalid, message: message, folders: folders)
        case .NotFound(let message, let folders): self.init(kind: .notFound, message: message, folders: folders)
        case .Ambiguous(let message, let folders): self.init(kind: .ambiguous, message: message, folders: folders)
        case .Busy(let message, let folders): self.init(kind: .busy, message: message, folders: folders)
        case .Schema(let message, let folders): self.init(kind: .schema, message: message, folders: folders)
        case .Blocked(let message, let reason, let folders):
            self.init(kind: .blocked, message: message, blocked: reason, folders: folders)
        case .Model(let message, let kind, let retryAfterSecs, let folders):
            self.init(
                kind: .model, message: message, modelError: kind, retryAfterSecs: retryAfterSecs,
                folders: folders
            )
        case .Cancelled(let message, let folders): self.init(kind: .cancelled, message: message, folders: folders)
        case .Internal(let message, let folders): self.init(kind: .internal, message: message, folders: folders)
        case .Panic(let message): self.init(kind: .panic, message: message)
        }
    }

    /// Any error from a PageLamp call, as a `PageLampFailure` (unknown errors are `.internal`).
    public static func from(_ error: any Error) -> PageLampFailure {
        switch error {
        case let failure as PageLampFailure: failure
        case let error as PageLampError: PageLampFailure(error)
        default: PageLampFailure(kind: .internal, message: String(describing: error))
        }
    }

    /// The string key that explains this failure to the student.
    public var descriptionKey: String {
        switch kind {
        case .auth: "common.errors.auth"
        case .network: "common.errors.network"
        case .invalid: "common.errors.invalid"
        case .notFound: "common.errors.not_found"
        case .ambiguous: "common.errors.ambiguous"
        case .busy: "common.errors.busy"
        case .schema: "mac.errors.schema"
        case .blocked: "common.errors.blocked"
        case .model: "common.errors.model"
        case .cancelled: "common.errors.cancelled"
        case .internal: "common.errors.internal"
        case .panic: "mac.errors.panic"
        }
    }

    /// The explanation in the given language.
    public func localizedDescription(in l10n: L10n) -> String {
        l10n(descriptionKey)
    }
}

extension PageLampFailure: LocalizedError {
    /// In the app's current language (`L10n.current`); the backend message before the app has
    /// set a language (only in tests and tools).
    public var errorDescription: String? {
        L10n.current.map(localizedDescription(in:)) ?? message
    }
}
