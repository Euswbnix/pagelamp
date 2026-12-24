// The calendar file's save panel (the system's) and what the page says after it.

import AppKit
import SwiftUI
import PageLampKit
import PageLampModel
import UniformTypeIdentifiers

extension View {
    /// Asks where to save, in a panel on this view's window. It goes with the view.
    func savesCalendarFile(_ file: CalendarFileModel) -> some View { modifier(CalendarFileSaver(file: file)) }
}

private struct CalendarFileSaver: ViewModifier {
    let file: CalendarFileModel
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @State private var window = WindowReference()

    func body(content: Content) -> some View {
        let panel: Int? = if case .asking(let number) = file.state { number } else { nil }
        content
            .background(WindowReader(reference: window))
            .task(id: panel) {
                guard let panel else { return }
                let url = await CalendarSavePanel.ask(on: window.window ?? NSApp.mainWindow)
                await file.chose(url, panel: panel, using: model)
            }
            .onChange(of: file.saved) { _, saved in
                guard let saved else { return }
                AccessibilityNotification.Announcement(CalendarFileText(l10n: l10n).saved(saved)).post()
            }
    }
}

/// (Not `fileExporter`: once its panel was closed from code, as when the page is left with ⌘1, it never
/// showed one again.)
@MainActor
enum CalendarSavePanel {
    static func make() -> NSSavePanel {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = CalendarFileModel.fileName
        panel.allowedContentTypes = [UTType(filenameExtension: "ics") ?? .calendarEvent]
        panel.canCreateDirectories = true
        return panel
    }

    /// nil: closed by the student, or with the page.
    static func ask(on window: NSWindow?) async -> URL? {
        guard let window else { return nil }
        let panel = make()
        let answer = await withTaskCancellationHandler {
            await panel.beginSheetModal(for: window)
        } onCancel: {
            Task { @MainActor in panel.cancel(nil) }
        }
        return answer == .OK ? panel.url : nil
    }
}

/// The window a view is in.
@MainActor
private final class WindowReference { weak var window: NSWindow? }

private struct WindowReader: NSViewRepresentable {
    final class Reader: NSView {
        var reference: WindowReference?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            reference?.window = window
        }
    }

    let reference: WindowReference

    func makeNSView(context: Context) -> Reader {
        let view = Reader()
        view.reference = reference
        return view
    }

    func updateNSView(_ view: Reader, context: Context) {}
}

/// What is in the file that was saved, or why there is none.
struct CalendarFileResult: View {
    let file: CalendarFileModel

    @Environment(\.l10n) private var l10n

    var body: some View {
        if let failure = file.failure {
            SectionError(title: l10n("deadlines.export.errorTitle"), message: failure.localizedDescription(in: l10n)) {
                file.tryAgain()
            }
        } else if let saved = file.saved {
            let text = CalendarFileText(l10n: l10n)
            let leftOut = text.leftOut(saved)
            Callout(
                tone: .info, symbol: "calendar", title: text.saved(saved),
                message: [leftOut, l10n("deadlines.export.copy")].compactMap(\.self).joined(separator: "\n")
            ) {
                if leftOut != nil {
                    Button(l10n("mac.actions.saveWithFeed")) { file.save(withFeed: true) }
                        .disabled(file.state != .idle)
                }
            }
        }
    }
}
