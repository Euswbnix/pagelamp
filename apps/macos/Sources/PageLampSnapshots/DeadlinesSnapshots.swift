// The Deadlines page in its states for the snapshot catalogue: as it opens, with one ticked and one Canvas
// says was handed in (Past and Done unfolded), narrow, nothing for 30 days, no sources.

import SwiftUI
import PageLamp
import PageLampKit
import PageLampModel

enum DeadlinesSnapshots {
    /// The detail column at the minimum window with the inspector open.
    private static let narrowWidth: CGFloat = 400

    /// The detail column of the minimum window.
    private static let minWidth = WindowMetrics.mainMinWidth - WindowMetrics.sidebarIdeal

    static let pages: [SnapshotPage] = [
        SnapshotPage(name: "deadlines", width: SnapshotCatalog.detailWidth) { model in await page(model) },
        SnapshotPage(name: "deadlines-done", width: SnapshotCatalog.detailWidth) { model in await page(model, marked: true) },
        SnapshotPage(name: "deadlines-done-narrow", width: narrowWidth) { model in await page(model, marked: true) },
        SnapshotPage(name: "deadlines-done-min", width: minWidth) { model in await page(model, marked: true) },
        SnapshotPage(name: "deadlines-nothing", width: SnapshotCatalog.detailWidth, setup: SnapshotSetup(service: { mock, _, _ in NoDeadlines(base: mock) })) { model in
            await page(model)
        },
        SnapshotPage(name: "deadlines-empty", width: SnapshotCatalog.detailWidth, minHeight: 560, setup: SnapshotSetup(scenario: .empty)) { model in await page(model) },
    ]

    /// `marked`: one the student ticked off before the page was opened and one Canvas says was handed in;
    /// the folded lists are open.
    private static func page(_ model: AppModel, marked: Bool = false) async -> AnyView {
        model.destination = .deadlines
        if marked, let mock = model.service as? MockService {
            await mock.markDone(title: "Problem Set 2", by: .student)
            await mock.markDone(title: "Quiz 3 — Sampling", by: .submitted)
        }
        await model.deadlinesPage.open(using: model)
        (model.deadlinesPage.showsPast, model.deadlinesPage.showsDone) = (marked, marked)
        return AnyView(DeadlinesPage())
    }
}

/// Nothing is due, in any course.
private struct NoDeadlines: ForwardingService {
    let base: any PageLampService

    func listDeadlines(course: String?, daysAhead: UInt32, daysBack: UInt32) async throws(PageLampFailure) -> [Deadline] { [] }
}
