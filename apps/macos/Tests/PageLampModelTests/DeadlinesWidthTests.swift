// The Deadlines page at every width of the window: where a line gets too narrow it breaks into two, and a
// title is never squeezed into a column of letters.

import AppKit
import PageLampKit
import SwiftUI
import Testing

@testable import PageLamp
@testable import PageLampModel

@Suite("The Deadlines page at every width") @MainActor
struct DeadlinesWidthTests {
    private func height(_ model: AppModel, width: CGFloat) -> CGFloat {
        let page = DeadlinesPage()
            .environment(\.detailColumnWidth, width)
            .frame(width: width)
            .pageLampEnvironment(model)
        return NSHostingView(rootView: page).fittingSize.height
    }

    @Test("a wider window never makes the page taller, also with a row that says who says it is done", arguments: [AppLanguage.english, .simplifiedChinese])
    func widths(language: AppLanguage) async throws {
        let (model, mock) = makeModel(scenario: .demo, language: language)
        let course = try #require(try await mock.listCourses().first { $0.course.code == "DEMO205" })
        _ = try await mock.setCourseDates(course: course.course.id, dates: CourseDatesInput(
            firstClass: "2026-09-08", lastClass: nil, examsEnd: nil, finalExamOn: "2026-10-07", breaks: [], secondSegment: nil
        ))
        await model.refresh()
        let page = model.deadlinesPage
        await page.open(using: model)
        // Ticked off just now, it stays in Open with the longest text on the right.
        let title = "Seminar presentation"
        page.kept.keep(try #require(page.content.value?.open.flatMap(\.deadlines).first { $0.event.title == title }))
        await mock.markDone(title: title, by: .submitted)
        await model.refresh()
        #expect(page.content.value?.open.flatMap(\.deadlines).first { $0.event.title == title }?.done?.by == .submitted)
        #expect(page.exams.value?.count == 1)
        var before = height(model, width: 280)
        #expect(before > 400)
        for width in stride(from: CGFloat(300), through: 1000, by: 20) {
            let now = height(model, width: width)
            #expect(now <= before + 1, "\(width) pt")
            before = now
        }
    }
    @Test("a list just unfolded comes four rows at a time and is complete after ten portions, however long it is")
    func portions() {
        for count in [1, 4, 5, 39, 40, 41, 49, 500] {
            var (shown, portions) = (PortionedDeadlines.next(after: 0, of: count), 1)
            while shown < .max {
                #expect(shown == portions * 4 && shown < count)
                shown = PortionedDeadlines.next(after: shown, of: count)
                portions += 1
            }
            #expect(portions == min((count + 3) / 4, 10), "\(count) rows")
        }
    }
}
