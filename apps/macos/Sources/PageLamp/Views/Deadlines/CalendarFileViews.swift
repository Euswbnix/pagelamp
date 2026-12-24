// The calendar file's save panel (the system's) and what the page says after it.

import SwiftUI
import PageLampKit
import PageLampModel
import UniformTypeIdentifiers

/// The file as the facade made it, for the system to write.
struct CalendarDocument: FileDocument {
    static let type = UTType(filenameExtension: "ics") ?? .calendarEvent
    static let readableContentTypes = [type]
    let ics: String

    init(ics: String) { self.ics = ics }

    init(configuration: ReadConfiguration) throws { throw CocoaError(.fileReadUnsupportedScheme) }

    /// As the facade made it, byte for byte: iCalendar's lines end with CR LF.
    var data: Data { Data(ics.utf8) }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

extension View {
    /// Asks where to save once the file is ready.
    func savesCalendarFile(_ file: CalendarFileModel) -> some View { modifier(CalendarFileSaver(file: file)) }
}

private struct CalendarFileSaver: ViewModifier {
    let file: CalendarFileModel
    @Environment(\.l10n) private var l10n

    func body(content: Content) -> some View {
        let ready: CalendarExport? = if case .asking(let export) = file.state { export } else { nil }
        content
            .fileExporter(
                // Closed by what the student does in it: the two callbacks say what.
                isPresented: Binding(get: { ready != nil }, set: { _ in }),
                document: ready.map { CalendarDocument(ics: $0.ics) }, contentTypes: [CalendarDocument.type],
                defaultFilename: CalendarFileModel.fileName,
                onCompletion: { file.written($0) }, onCancellation: { file.cancelled() }
            )
            .onChange(of: file.saved) { _, saved in
                guard let saved else { return }
                AccessibilityNotification.Announcement(CalendarFileText(l10n: l10n).saved(saved)).post()
            }
    }
}

/// What is in the file that was saved, or why there is none.
struct CalendarFileResult: View {
    let file: CalendarFileModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        if let failure = file.failure {
            SectionError(title: l10n("deadlines.export.errorTitle"), message: failure.localizedDescription(in: l10n)) {
                Task { await file.tryAgain(using: model) }
            }
        } else if let saved = file.saved {
            let text = CalendarFileText(l10n: l10n)
            let leftOut = text.leftOut(saved)
            Callout(
                tone: .info, symbol: "calendar", title: text.saved(saved),
                message: [leftOut, l10n("deadlines.export.copy")].compactMap(\.self).joined(separator: "\n")
            ) {
                if leftOut != nil {
                    Button(l10n("mac.actions.saveWithFeed")) { Task { await file.save(withFeed: true, using: model) } }
                        .disabled(file.state != .idle)
                }
            }
        }
    }
}
