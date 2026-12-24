// The performance probe's deadlinesPage mode: the Deadlines page shown from This Week, 120 days asked for, a
// deadline ticked off and opened again, Past and Done unfolded and folded, and the page scrolled. On mock
// data. Does nothing unless PAGELAMP_PERF_PROBE=deadlinesPage.

import SwiftUI
import PageLampKit
import PageLampModel

extension PerfProbe {
    func runDeadlinesPage(model: AppModel, view: NSView, toggles: Int) async -> [String: Any] {
        guard case .mock = model.dataMode else { return ["error": "needs mock data"] }
        await model.useMock(.demo)
        model.inspectorShown = false
        let page = model.deadlinesPage
        var (shown, more, ticks, unfolded, folded): ([[String: Double]], [[String: Double]], [[String: Double]], [[String: Double]], [[String: Double]]) = ([], [], [], [], [])
        for _ in 0 ..< toggles {
            model.destination = .thisWeek
            await sleep(1.2)
            shown.append(await measure { model.destination = .deadlines })
            more.append(await measure { Task { await page.showMore(using: model) } })
        }
        for _ in 0 ..< toggles / 2 {
            for done in [true, false] {
                guard let row = page.content.value?.open.first?.deadlines.first(where: { DeadlineCodes.canBeDone($0) }) else { continue }
                ticks.append(await measure(for: 1.2) { model.deadlineMarks.set(row, done: done, in: page.kept, using: model) })
            }
        }
        for _ in 0 ..< toggles / 2 {
            unfolded.append(await measure { (page.showsPast, page.showsDone) = (true, true) })
            folded.append(await measure { (page.showsPast, page.showsDone) = (false, false) })
        }
        var report: [String: Any] = [
            "rows": Double(page.content.value?.open.reduce(0) { $0 + $1.deadlines.count } ?? 0), "past": Double(page.content.value?.past.count ?? 0),
            "show": Self.summarise(shown), "moreDays": Self.summarise(more), "tick": Self.summarise(ticks),
            "unfold": Self.summarise(unfolded), "fold": Self.summarise(folded),
        ]
        if let scroll = Self.pageScrollView(in: view) {
            var (down, up): ([[String: Double]], [[String: Double]]) = ([], [])
            for _ in 0 ..< toggles / 2 {
                down.append(await measure(for: 1.0) { Task { await Self.wheel(scroll, by: -24, times: 40) } })
                up.append(await measure(for: 1.0) { Task { await Self.wheel(scroll, by: 24, times: 40) } })
            }
            (report["scrollDown"], report["scrollUp"]) = (Self.summarise(down), Self.summarise(up))
        }
        return report
    }
}
