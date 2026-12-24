// Adding, fixing and removing sources in the mock, ported from the Tauri mock
// (apps/desktop/src/api/mock/index.ts): the same checks and failure kinds, so every state of
// the Add Source sheet, the welcome window, Replace and Remove can be reached with words that
// trigger them ("offline" in an address, "expired" in a token, "missing" in a folder path, "404"
// in a feed address).

import Foundation
import PageLampKit

extension MockService {
    /// What a downloaded file weighs in the mock (the Tauri mock's `DOWNLOAD_BYTES`).
    static let downloadBytes: UInt64 = 1_677_722

    public func addCanvasSource(baseUrl: String, token: String) async throws(PageLampFailure) -> SourceRecord {
        await respond("addCanvasSource")
        let url = try Self.canvasAddress(baseUrl)
        if url.host.contains("offline") {
            throw PageLampFailure(kind: .network, message: "Couldn't reach \(url.host).")
        }
        try Self.checkCanvasToken(token)
        return try addSource(
            id: "canvas:\(url.host)", kind: .canvas, label: url.host,
            config: Self.json(["base_url": url.origin, "account_name": "Demo Student"])
        )
    }

    public func addFolderSource(path: String, termStart: String?, label: String?) async throws(PageLampFailure) -> SourceRecord {
        await respond("addFolderSource")
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw PageLampFailure(kind: .invalid, message: "Choose a folder first.")
        }
        if trimmed.contains("missing") {
            throw PageLampFailure(kind: .notFound, message: "Folder \(trimmed) was not found.")
        }
        if let termStart, IsoDate.date(from: termStart, calendar: calendar) == nil {
            throw PageLampFailure(kind: .invalid, message: "Term start must be a date like 2026-09-08.")
        }
        let name = label?.trimmingCharacters(in: .whitespacesAndNewlines)
        // The facade's rule: the same folder again is the source it already is.
        if let index = db.sources.firstIndex(where: { $0.kind == .folder && Self.path(of: $0) == trimmed }) {
            if let name, !name.isEmpty { db.sources[index].label = name }
            return db.sources[index].record
        }
        let last = trimmed.split(separator: "/").last.map(String.init) ?? trimmed
        var config = ["path": trimmed]
        if let termStart { config["term_start"] = termStart }
        return try addSource(
            id: "folder:mock-\(takeSourceNumber())", kind: .folder,
            label: name.flatMap { $0.isEmpty ? nil : $0 } ?? last, config: Self.json(config)
        )
    }

    public func addIcalSource(feedUrl: String, label: String?) async throws(PageLampFailure) -> SourceRecord {
        await respond("addIcalSource")
        try Self.checkFeedAddress(feedUrl)
        let name = label?.trimmingCharacters(in: .whitespacesAndNewlines)
        return try addSource(
            id: "ical:mock-\(takeSourceNumber())", kind: .ical,
            label: name.flatMap { $0.isEmpty ? nil : $0 } ?? "Calendar feed", config: "{}"
        )
    }

    public func sourceRemovalPreview(sourceId: String) async throws(PageLampFailure) -> SourceRemovalPreview {
        await respond("sourceRemovalPreview")
        let files = try downloadFolders(sourceId).reduce(0) { $0 + $1.files }
        return SourceRemovalPreview(
            downloadedFiles: UInt32(files), downloadedBytes: UInt64(files) * Self.downloadBytes,
            uncountedFolders: [], sharedFolders: [], linkedFolders: []
        )
    }

    public func removeSource(sourceId: String) async throws(PageLampFailure) -> SourceRemoval {
        await respond("removeSource")
        let folders = try downloadFolders(sourceId)
        if syncRunning {
            throw PageLampFailure(kind: .busy, message: "A sync is running. Try again when it has finished.")
        }
        if removalFails {
            removalFails = false
            throw PageLampFailure(
                kind: .internal,
                message: "The database is locked.",
                folders: folders.map { SourceFolder(name: $0.name, outcome: .inTrash, path: nil) }
            )
        }
        let gone = Set(courses(of: sourceId).map(\.course.id))
        db.sources.removeAll { $0.id == sourceId }
        db.courses.removeAll { gone.contains($0.course.id) }
        if seededBy == sourceId { seededBy = nil }
        return SourceRemoval(
            folders: folders.map { SourceFolder(name: $0.name, outcome: .inTrash, path: nil) },
            secretLeft: false, backupLeft: false
        )
    }

    public func updateSourceSecret(sourceId: String, secret: String) async throws(PageLampFailure) -> SourceRecord {
        await respond("updateSourceSecret")
        guard let index = db.sources.firstIndex(where: { $0.id == sourceId }) else {
            throw PageLampFailure(kind: .notFound, message: "No source with id \(sourceId)")
        }
        switch db.sources[index].kind {
        case .canvas: try Self.checkCanvasToken(secret)
        case .ical: try Self.checkFeedAddress(secret)
        case .folder: throw PageLampFailure(kind: .invalid, message: "Folder sources have no secret.")
        }
        db.sources[index].lastError = nil
        db.sources[index].lastErrorKind = nil
        db.features.keychainAsks.remove(sourceId)
        return db.sources[index].record
    }

    // MARK: - Helpers

    private func takeSourceNumber() -> Int {
        defer { nextSourceNumber += 1 }
        return nextSourceNumber
    }

    private func addSource(id: String, kind: SourceKind, label: String, config: String) throws(PageLampFailure) -> SourceRecord {
        if db.sources.contains(where: { $0.id == id }) {
            throw PageLampFailure(kind: .invalid, message: "\(label) is already added")
        }
        let source = MockSource(id: id, kind: kind, label: label, config: config)
        db.sources.append(source)
        return source.record
    }

    /// The download folders of a Canvas source's courses that hold files (none for the others).
    private func downloadFolders(_ sourceId: String) throws(PageLampFailure) -> [(name: String, files: Int)] {
        guard let source = db.sources.first(where: { $0.id == sourceId }) else {
            throw PageLampFailure(kind: .notFound, message: "No source with id \(sourceId)")
        }
        guard source.kind == .canvas else { return [] }
        return courses(of: sourceId)
            .map { course in
                let downloaded = downloadedCourses.contains(course.course.id)
                let files = course.materials.filter { material in
                    material.kind == .file && material.downloadBlocked == nil
                        && (material.textStatus == .ok || (downloaded && material.textStatus == .notDownloaded))
                }.count
                let tail = course.course.id.split(separator: "/").last.map(String.init) ?? course.course.id
                return (name: "\(course.course.code ?? "course")-\(tail)", files: files)
            }
            .filter { $0.files > 0 }
    }

    private static func path(of source: MockSource) -> String? {
        guard let data = source.config.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }
        return object["path"] as? String
    }

    private static func json(_ fields: [String: String]) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys])) ?? Data("{}".utf8)
        return String(decoding: data, as: UTF8.self)
    }

    /// "canvas.example.edu" → https://canvas.example.edu; refuses what can't be a Canvas address.
    static func canvasAddress(_ input: String) throws(PageLampFailure) -> (host: String, origin: String) {
        let invalid = PageLampFailure(
            kind: .invalid,
            message: "That is not a Canvas address. Enter just the address, like https://lms.example.edu"
        )
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.contains("~") else { throw invalid }
        let withScheme = trimmed.contains("://") ? trimmed : "https://\(trimmed)"
        guard let components = URLComponents(string: withScheme),
              let scheme = components.scheme?.lowercased(), scheme == "https" || scheme == "http",
              var host = components.host?.lowercased(), !host.isEmpty
        else { throw invalid }
        while host.hasSuffix(".") { host.removeLast() }
        guard host.contains(".") || host == "localhost" else { throw invalid }
        let port = components.port.map { ":\($0)" } ?? ""
        return (host: host, origin: "\(scheme)://\(host)\(port)")
    }

    static func checkCanvasToken(_ token: String) throws(PageLampFailure) {
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 8 else {
            throw PageLampFailure(kind: .invalid, message: "That doesn't look like a Canvas access token.")
        }
        let lower = trimmed.lowercased()
        if lower.contains("expired") || lower.contains("revoked") || lower.contains("bad") {
            throw PageLampFailure(kind: .auth, message: "Canvas rejected this token. It may have expired or been revoked.")
        }
    }

    static func checkFeedAddress(_ feedUrl: String) throws(PageLampFailure) {
        let trimmed = feedUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        // A webcal:// address is the same feed over https.
        let address = trimmed.lowercased().hasPrefix("webcal://") ? "https://" + trimmed.dropFirst("webcal://".count) : trimmed
        guard let components = URLComponents(string: address),
              let scheme = components.scheme?.lowercased(), scheme == "https" || scheme == "http",
              let host = components.host, !host.isEmpty
        else {
            throw PageLampFailure(kind: .invalid, message: "Paste the full calendar feed address (https://…).")
        }
        if components.path.contains("404") {
            throw PageLampFailure(kind: .notFound, message: "The calendar feed address returned 404 Not Found.")
        }
        if host.contains("offline") {
            throw PageLampFailure(kind: .network, message: "Couldn't reach \(host).")
        }
    }
}
