// The performance probe's marks mode: a course's Deadlines section shown, a deadline ticked off and opened
// again there and in This Week (the box at once, everything read again a moment later). On mock data. Does
// nothing unless PAGELAMP_PERF_PROBE=marks.

import SwiftUI
import PageLampKit
import PageLampModel

extension PerfProbe {
    func runMarks(model: AppModel, toggles: Int) async -> [String: Any] {
        guard case .mock = model.dataMode else { return ["error": "needs mock data"] }
        await model.useMock(.demo)
        guard let course = model.courses.first?.course.id else { return ["error": "no course"] }
        model.inspectorShown = false
        model.ui(for: course).section = .week
        model.destination = .course(course)
        await sleep(1.5)
        var shown: [[String: Double]] = []
        for _ in 0 ..< toggles {
            shown.append(await measure { model.ui(for: course).section = .deadlines })
            model.ui(for: course).section = .week
            await sleep(0.8)
        }
        func ticks(_ rounds: Int) async -> [String: Any] {
            var clicks: [[String: Double]] = []
            for _ in 0 ..< rounds {
                for done in [true, false] {
                    guard let row = model.upcomingDeadlines.first(where: { DeadlineCodes.canBeDone($0) }) else { continue }
                    clicks.append(await measure(for: 1.2) { model.deadlineMarks.set(row, done: done, in: nil, using: model) })
                }
            }
            return Self.summarise(clicks)
        }
        model.ui(for: course).section = .deadlines
        await sleep(1)
        let inCourse = await ticks(toggles / 2)
        model.destination = .thisWeek
        await sleep(1.5)
        let inWeek = await ticks(toggles / 2)
        model.ui(for: course).section = .week
        return ["deadlines": Self.summarise(shown), "tickInCourse": inCourse, "tickInThisWeek": inWeek]
    }
}
