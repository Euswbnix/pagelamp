// "Save as Calendar File…" (the desktop's CalendarFile): what goes into the file comes from the facade, the
// system asks where and writes it, then the page says what is in it. A calendar feed's deadlines are left
// out at first: the student's calendar has them already.

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class CalendarFileModel {
    public enum State: Equatable, Sendable {
        case idle
        case preparing
        /// The system's save panel is up over the page.
        case asking(CalendarExport)
    }

    public private(set) var state = State.idle
    /// The last file that was saved: closing the panel of another one doesn't undo it.
    public private(set) var saved: CalendarExport?
    public private(set) var failure: PageLampFailure?
    @ObservationIgnored private var withFeed = false
    @ObservationIgnored private var tries = 0

    init() {}

    /// The name the panel offers.
    public static let fileName = "PageLamp.ics"

    public func save(withFeed: Bool = false, using model: AppModel) async {
        guard state == .idle else { return }
        self.withFeed = withFeed
        state = .preparing
        tries += 1
        let number = tries
        let chinese = model.l10n.locale.language.languageCode == .chinese
        do throws(PageLampFailure) {
            let file = try await model.service.calendarIcs(options: CalendarExportOptions(
                includeFeedEntries: withFeed, locale: chinese ? "zh-CN" : "en"
            ))
            guard number == tries else { return }
            state = .asking(file)
        } catch {
            guard number == tries else { return }
            fail(error)
        }
    }

    public func tryAgain(using model: AppModel) async { await save(withFeed: withFeed, using: model) }

    /// The system wrote the file, or couldn't.
    public func written(_ result: Result<URL, any Error>) {
        guard case .asking(let file) = state else { return }
        switch result {
        case .success:
            (state, saved, failure) = (.idle, file, nil)
        case .failure(let error):
            fail(PageLampFailure(kind: .internal, message: error.localizedDescription))
        }
    }

    /// The student closed the panel.
    public func cancelled() {
        if case .asking = state { state = .idle }
    }

    /// The page closes, or another data source.
    func reset() {
        tries += 1
        (state, saved, failure) = (.idle, nil, nil)
    }

    private func fail(_ failure: PageLampFailure) {
        (state, saved, self.failure) = (.idle, nil, failure)
    }
}

/// The lines under a saved file.
public struct CalendarFileText: Sendable {
    public let l10n: L10n

    public init(l10n: L10n) { self.l10n = l10n }

    /// "Saved: 5 deadlines, 1 exam, and 8 plan tasks."
    public func saved(_ file: CalendarExport) -> String {
        let what = [("deadlines", file.deadlines), ("exams", file.exams), ("tasks", file.planTasks)]
            .filter { $0.1 > 0 }
            .map { l10n.plural("deadlines.export.\($0.0)", count: Int($0.1)) }
        guard !what.isEmpty else { return l10n("deadlines.export.savedNothing") }
        return l10n("deadlines.export.saved", ["what": what.formatted(.list(type: .and).locale(l10n.locale))])
    }

    /// Why the calendar feed's deadlines aren't in it; nil: none was left out.
    public func leftOut(_ file: CalendarExport) -> String? {
        file.feedDeadlinesLeftOut > 0 ? l10n.plural("deadlines.export.leftOut", count: Int(file.feedDeadlinesLeftOut)) : nil
    }
}

extension AppModel {
    /// There is something to put into a calendar file, and none is on its way.
    public var canSaveCalendarFile: Bool { !sources.isEmpty && deadlinesPage.file.state == .idle }
}
