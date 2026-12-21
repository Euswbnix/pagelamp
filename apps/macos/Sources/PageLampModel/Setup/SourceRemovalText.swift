// What Remove… says (spec §3.3 W6d): the question with what goes with the source (its download
// folders counted once `source_removal_preview` answers), and the answer's sheet, where each
// folder is now and what was left behind. The Tauri app's RemoveSourceDialog, in Swift.

import Foundation
import PageLampKit

public enum SourceRemovalText {
    /// The keychain service the core stores secrets under (the account is the source's id).
    public static let keychainService = "dev.pagelamp"

    /// The question's paragraphs: what goes for this kind, then (Canvas) its download folders.
    /// Without a preview it says the same without the count.
    public static func question(source: SourceRecord, preview: SourceRemovalPreview?, l10n: L10n) -> [String] {
        var paragraphs = [l10n("sources.remove.description.\(kindKey(source.kind))")]
        guard source.kind == .canvas else { return paragraphs }
        let list = { (names: [String]) -> [String: String] in
            ["folders": names.formatted(.list(type: .and).locale(l10n.locale))]
        }
        let uncounted = preview?.uncountedFolders ?? []
        // Nothing goes to the Trash only when that is known.
        let toTrash = preview.map { $0.downloadedFiles > 0 || !$0.uncountedFolders.isEmpty } ?? true
        if let preview, preview.downloadedFiles > 0 {
            paragraphs.append(l10n.plural(
                uncounted.isEmpty ? "sources.remove.foldersCounted" : "sources.remove.foldersAtLeast",
                count: Int(preview.downloadedFiles),
                ["size": l10n.bytes(preview.downloadedBytes)]
            ))
        } else if toTrash {
            paragraphs.append(l10n("sources.remove.folders"))
        }
        if !uncounted.isEmpty {
            paragraphs.append(l10n("sources.remove.uncounted", list(uncounted)))
        }
        if let shared = preview?.sharedFolders, !shared.isEmpty {
            paragraphs.append(l10n.plural("sources.remove.shared", count: shared.count, list(shared)))
        }
        if let linked = preview?.linkedFolders, !linked.isEmpty {
            paragraphs.append(l10n.plural("sources.remove.linked", count: linked.count, list(linked)))
        }
        paragraphs.append(l10n("sources.remove.kept"))
        return paragraphs
    }

    /// The answer's notes: the secret or backup left behind (the folders are listed apart).
    public static func leftBehind(source: SourceRecord, removal: SourceRemoval, l10n: L10n) -> [String] {
        var notes: [String] = []
        if removal.secretLeft, source.kind != .folder {
            notes.append(l10n("sources.remove.secretLeft.\(kindKey(source.kind))", [
                "service": keychainService,
                "account": source.id,
            ]))
        }
        if removal.backupLeft {
            notes.append(l10n("removal.toast.backupFailed"))
        }
        return notes
    }

    /// "in the Trash", "kept at ~/…", … for one folder.
    public static func outcome(_ folder: SourceFolder, l10n: L10n) -> String {
        let key = switch folder.outcome {
        case .inTrash: "in_trash"
        case .kept: "kept"
        case .notMoved: "not_moved"
        case .unreadable: "unreadable"
        case .link: "link"
        case .shared: "shared"
        case .notCopied: "not_copied"
        }
        return l10n("sources.remove.outcome.\(key)", ["path": folder.path ?? folder.name])
    }

    private static func kindKey(_ kind: SourceKind) -> String {
        switch kind {
        case .canvas: "canvas"
        case .folder: "folder"
        case .ical: "ical"
        }
    }
}
