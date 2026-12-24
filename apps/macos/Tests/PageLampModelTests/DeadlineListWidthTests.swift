// A course's deadlines at every width of the window: where a line gets too narrow it breaks into two, and a
// title is never squeezed into a column of letters.

import AppKit
import PageLampKit
import SwiftUI
import Testing

@testable import PageLamp
@testable import PageLampModel

@Suite("A course's deadlines at every width") @MainActor
struct DeadlineListWidthTests {
    @Test("a wider window never makes the list taller, also with a row that says who says it is done", arguments: [AppLanguage.english, .simplifiedChinese])
    func widths(language: AppLanguage) async throws {
        let (model, mock) = makeModel(scenario: .demo, language: language)
        await mock.markDone(title: "Quiz 3 — Sampling", by: .submitted)
        await model.refresh()
        let rows = model.upcomingDeadlines.filter { $0.courseCode == "DEMO101" && DeadlineCodes.canBeDone($0) }
        #expect(rows.contains { $0.done?.by == .submitted } && rows.contains { $0.done == nil })
        func height(_ width: CGFloat) -> CGFloat {
            let list = DeadlineList(deadlines: rows, today: "2026-09-25", isPast: false)
                .environment(\.detailColumnWidth, width)
                .frame(width: ReadingMeasure.column(for: width))
                .pageLampEnvironment(model)
            return NSHostingView(rootView: list).fittingSize.height
        }
        var before = height(280)
        for width in stride(from: CGFloat(300), through: 1000, by: 20) {
            let now = height(width)
            #expect(now <= before + 1, "\(width) pt: \(before) to \(now)")
            before = now
        }
    }
}
