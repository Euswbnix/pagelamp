// "Save as Calendar File…" (the desktop's CalendarFile): the system's save panel asks where, the facade writes
// the file, then the page says what is in it. A calendar feed's deadlines are left out at first: the student's
// calendar has them already.

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class CalendarFileModel {
    public enum State: Equatable, Sendable {
        case idle
        /// The page shows the save panel; a number for each time it is asked.
        case asking(Int)
        case saving
    }

    public private(set) var state = State.idle
    /// The last file that was saved: closing the panel of another one doesn't undo it.
    public private(set) var saved: CalendarExport?
    public private(set) var failure: PageLampFailure?
    @ObservationIgnored private var withFeed = false
    @ObservationIgnored private var asked = 0

    init() {}

    /// The name the panel offers.
    public static let fileName = "PageLamp.ics"

    /// Asks where to save: the page's panel answers with `chose`.
    public func save(withFeed: Bool = false) {
        guard state == .idle else { return }
        self.withFeed = withFeed
        asked += 1
        state = .asking(asked)
    }

    public func tryAgain() { save(withFeed: withFeed) }

    /// The answer of panel `number`: a file, or nil where the student closed it.
    public func chose(_ url: URL?, panel number: Int, using model: AppModel) async {
        guard state == .asking(number) else { return }
        guard let url else {
            state = .idle
            return
        }
        state = .saving
        let chinese = model.l10n.locale.language.languageCode == .chinese
        do throws(PageLampFailure) {
            let file = try await model.service.saveCalendarIcs(
                path: url.path(percentEncoded: false),
                options: CalendarExportOptions(includeFeedEntries: withFeed, locale: chinese ? "zh-CN" : "en")
            )
            guard number == asked, state == .saving else { return }
            (state, saved, failure) = (.idle, file, nil)
        } catch {
            guard number == asked, state == .saving else { return }
            (state, saved, failure) = (.idle, nil, error)
        }
    }

    /// The page closes, or another data source.
    func reset() { (state, saved, failure) = (.idle, nil, nil) }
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
