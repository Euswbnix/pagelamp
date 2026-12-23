// The Add Source form (spec §3.3 W6a/W6b, §3.6 step 2): which kind, the fields that hold no
// secret, and what each submit found. Shared by the Add Source sheet and the welcome window.
//
// The secret fields (the Canvas token, the feed address) are not here: they live in the view's
// field, which hands its text to `submit…` and keeps it until it is added or rejected (spec §3.3,
// rule 3).

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class AddSourceForm {
    public enum Kind: Hashable, Sendable {
        /// Course folder + calendar feed (recommended, any LMS).
        case folderFeed
        /// Canvas access token (personal use).
        case canvas
    }

    /// A part of the form a call is about; it names the error texts (`sources.addErrors.<part>`).
    public enum Part: String, Hashable, Sendable {
        case folder
        case feed
        case canvas
        /// Replace Token….
        case token
    }

    /// A field the last submit found empty.
    public enum Missing: Hashable, Sendable {
        /// Neither a folder nor a feed address.
        case folderOrFeed
        /// The feed address was rejected, and its field cleared (rule 3): it is asked for again
        /// rather than left out without a word. (A field the student empties after another
        /// failure leaves the feed out, as on the desktop.)
        case feed
        case canvasAddress
        case token
    }

    /// A line that says what is wrong with the last submit: what the page scrolls to.
    public enum Problem: Hashable, Sendable {
        case missing(Missing)
        case failure(Part)
    }

    public var kind: Kind = .folderFeed

    // Course folder + calendar feed
    public var folderPath = ""
    public var usesTermStart = false
    public var termStart: Date
    /// The folder's name (the feed is named after its kind).
    public var folderName = ""

    // Canvas
    public var canvasAddress = ""

    public private(set) var submitting = false
    public private(set) var missing: Set<Missing> = []
    /// The last failure per part.
    public private(set) var failures: [Part: PageLampFailure] = [:]
    /// Counts the submits that added less than was asked for: the page brings `firstProblem` into
    /// view at each one, also when it is the same again.
    public private(set) var failedAttempts = 0
    /// Parts already added: a failed submit keeps them, and the next submit doesn't add them again.
    public private(set) var folderAdded: SourceRecord?
    public private(set) var feedAdded: SourceRecord?

    @ObservationIgnored private let service: any PageLampService
    @ObservationIgnored private let calendar: Calendar
    /// The feed's name in the UI's language (`common.sourceKind.ical`).
    @ObservationIgnored private let feedLabel: @MainActor () -> String

    public init(
        service: any PageLampService,
        calendar: Calendar,
        today: Date,
        folder: String? = nil,
        feedLabel: @escaping @MainActor () -> String
    ) {
        self.service = service
        self.calendar = calendar
        self.feedLabel = feedLabel
        termStart = calendar.startOfDay(for: today)
        folderPath = folder ?? ""
    }

    /// The address typed with an explicit `http://`: Canvas uses https (a visible warning, not a
    /// silent fix).
    public var isPlainHttp: Bool {
        canvasAddress.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("http://")
    }

    /// "canvas.example.edu" → "https://canvas.example.edu"; an address with a scheme as typed.
    public static func withScheme(_ address: String) -> String {
        let pattern = /^[a-zA-Z][a-zA-Z0-9+.\-]*:\/\//
        return address.firstMatch(of: pattern) != nil ? address : "https://" + address
    }

    /// The key of a failure's text: the part's own words for the four kinds a field can cause,
    /// else the common error text.
    public static func errorKey(_ failure: PageLampFailure, part: Part) -> String {
        switch failure.kind {
        case .auth, .network, .invalid, .notFound:
            "sources.addErrors.\(part.rawValue).\(failure.kind.rawValue)"
        default:
            failure.descriptionKey
        }
    }

    /// The first line on the page, from the top, that says what is wrong (nil: nothing is).
    public var firstProblem: Problem? {
        let lines: [Problem] = switch kind {
        case .folderFeed: [.failure(.folder), .missing(.feed), .failure(.feed), .missing(.folderOrFeed)]
        case .canvas: [.missing(.canvasAddress), .missing(.token), .failure(.canvas)]
        }
        return lines.first { line in
            switch line {
            case .missing(let field): missing.contains(field)
            case .failure(let part): failures[part] != nil
            }
        }
    }

    /// A folder was chosen (the panel or a drop) or typed.
    public func setFolder(_ path: String) {
        folderPath = path
        missing.remove(.folderOrFeed)
    }

    /// Adds the folder and the feed, each on its own: one that fails leaves the other added.
    /// Returns every record added so far once nothing is left to add; nil while a part failed
    /// or a field is missing.
    public func submitFolderFeed(feedAddress: String) async -> [SourceRecord]? {
        guard !submitting else { return nil }
        let path = folderPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let feed = feedAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        let wantsFolder = folderAdded == nil && !path.isEmpty
        let wantsFeed = feedAdded == nil && !feed.isEmpty
        guard wantsFolder || wantsFeed || folderAdded != nil || feedAdded != nil else {
            missing = [.folderOrFeed]
            return failed()
        }
        let feedMissing = feedAdded == nil && feed.isEmpty && failures[.feed]?.kind == .auth
        missing = []
        if feedMissing, !wantsFolder {
            missing = [.feed]
            return failed()
        }
        submitting = true
        defer { submitting = false }
        if wantsFolder {
            let name = folderName.trimmingCharacters(in: .whitespacesAndNewlines)
            let start = usesTermStart ? IsoDate.string(from: termStart, calendar: calendar) : nil
            do {
                folderAdded = try await service.addFolderSource(path: path, termStart: start, label: name.isEmpty ? nil : name)
                failures[.folder] = nil
            } catch {
                failures[.folder] = error
            }
        }
        if wantsFeed {
            do {
                feedAdded = try await service.addIcalSource(feedUrl: feed, label: feedLabel())
                failures[.feed] = nil
            } catch {
                failures[.feed] = error
            }
        }
        if (wantsFolder && folderAdded == nil) || (wantsFeed && feedAdded == nil) { return failed() }
        if feedMissing {
            missing = [.feed]
            return failed()
        }
        return [folderAdded, feedAdded].compactMap(\.self)
    }

    /// Checks the token with Canvas and adds the source; nil when a field is missing or the
    /// call failed (`failures[.canvas]`).
    public func submitCanvas(token: String) async -> SourceRecord? {
        guard !submitting else { return nil }
        let address = canvasAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        let secret = token.trimmingCharacters(in: .whitespacesAndNewlines)
        var missing: Set<Missing> = []
        if address.isEmpty { missing.insert(.canvasAddress) }
        if secret.isEmpty { missing.insert(.token) }
        self.missing = missing
        guard missing.isEmpty else { return failed() }
        submitting = true
        defer { submitting = false }
        do {
            let record = try await service.addCanvasSource(baseUrl: Self.withScheme(address), token: secret)
            failures[.canvas] = nil
            return record
        } catch {
            failures[.canvas] = error
            return failed()
        }
    }

    /// A submit's answer when something is wrong, counted (`failedAttempts`).
    private func failed<Added>() -> Added? {
        failedAttempts += 1
        return nil
    }

    /// The tiles switched: the other kind's errors go.
    public func choose(_ kind: Kind) {
        guard kind != self.kind else { return }
        self.kind = kind
        missing = []
    }
}
