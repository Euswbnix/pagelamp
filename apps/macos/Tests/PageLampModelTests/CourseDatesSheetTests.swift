// The dates form as its sheet opens (in a window that is never shown): what stands below the sheet's
// edge then, each break's own dates, comes right after the first frame and doesn't hold it up.

import AppKit
import PageLampModel
import SwiftUI
import Testing

@testable import PageLamp

@Suite("The dates form as it opens") @MainActor
struct CourseDatesSheetTests {
    private func datePickers(_ view: NSView) -> Int {
        (view is NSDatePicker ? 1 : 0) + view.subviews.reduce(0) { $0 + datePickers($1) }
    }

    @Test("a break's dates come right after the first frame, the four dates above it with it")
    func breakDatesComeAfter() async throws {
        let (model, _) = makeModel(scenario: .proposals)
        await model.refresh()
        let course = try #require(model.courses.first { $0.course.code == "DEMO101" })
        let detail = CourseDetailModel(courseId: course.course.id)
        model.shownCourse = detail
        await detail.loadAll(using: model)
        detail.editProposal(try #require(detail.proposals.cards.first), in: model)
        let draft = try #require(detail.dates.draft)
        #expect(!draft.breaks.isEmpty)

        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 560, height: 420), styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        let form = NSHostingView(rootView: CourseDatesSheet(dates: detail.dates, draft: draft, undoManager: nil).pageLampEnvironment(model))
        window.contentView = form
        form.layoutSubtreeIfNeeded()
        #expect(datePickers(form) == 4)
        let whole = 4 + 2 * draft.breaks.count
        for _ in 0 ..< 200 where datePickers(form) != whole {
            try? await Task.sleep(for: .milliseconds(10))
            form.layoutSubtreeIfNeeded()
        }
        #expect(datePickers(form) == whole)
        // A break added now has its dates at once.
        _ = draft.addBreak()
        try? await Task.sleep(for: .milliseconds(20))
        form.layoutSubtreeIfNeeded()
        #expect(datePickers(form) == whole + 2)
    }
}
