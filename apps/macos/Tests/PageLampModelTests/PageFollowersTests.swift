// The toolbar's items and the closed inspector's content come after the page: a quick change from
// page to page leaves nothing of the pages in between, and builds nothing for a page that is gone.

import PageLampModel
import Testing

@testable import PageLamp

@Suite("What follows a change of page") @MainActor
struct PageFollowersTests {
    /// Display frames by hand: the latest request, run by `fire`.
    @MainActor private final class Frames {
        var frames: Int?
        private var work: (() -> Void)?
        var later: Later {
            Later(run: { self.frames = $0; self.work = $1 }, cancel: { self.frames = nil; self.work = nil })
        }

        func fire() {
            let work = self.work
            (frames, self.work) = (nil, nil)
            work?()
        }
    }

    @Test("the page comes at once and its toolbar items after it; a quick change goes straight to the last page's")
    func toolbarFollows() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let frames = Frames()
        let pages = PageSwitch(toolbar: frames.later)
        pages.start(model)
        #expect(model.pageDestination == .thisWeek && model.toolbarDestination == .thisWeek)

        model.destination = .sources
        pages.destinationChanged(model)
        #expect(model.pageDestination == .sources)
        #expect(model.toolbarDestination == .thisWeek)
        #expect(frames.frames == PageSwitch.toolbarFrames)
        // On to a course before the items moved: they never show the page in between.
        let course = Destination.course(model.courses[0].course.id)
        model.destination = course
        pages.destinationChanged(model)
        #expect(model.pageDestination == course)
        #expect(model.toolbarDestination == .thisWeek)
        // The page's commands (menus, shortcuts) are its own already, before its buttons are there.
        let ui = model.ui(for: model.courses[0].course.id)
        ui.update(availableWeeks: [3, 4], currentWeek: 4)
        #expect(model.canStepWeek(by: -1))
        model.stepWeek(by: -1)
        #expect(ui.displayedWeek == 3)
        model.showCurrentWeek()
        #expect(ui.displayedWeek == 4 && model.toolbarDestination == .thisWeek)
        frames.fire()
        #expect(model.toolbarDestination == course)
        #expect(frames.frames == nil)

        // There and back at once: the items are the page's again, whatever ran last.
        model.destination = .connect
        pages.destinationChanged(model)
        model.destination = course
        pages.destinationChanged(model)
        frames.fire()
        #expect(model.pageDestination == course && model.toolbarDestination == course)
    }

    @Test("a closed inspector gets the course a little after the page, only the last one's, and none once the page is gone")
    func closedInspectorFollows() {
        let frames = Frames()
        let inspector = ClosedInspector(later: frames.later)
        let first = CourseDetailModel(courseId: "a"), second = CourseDetailModel(courseId: "b")
        inspector.pageShows(first, open: false)
        #expect(inspector.content(for: first, open: false) == nil)
        #expect(frames.frames == ClosedInspector.frames)
        frames.fire()
        #expect(inspector.content(for: first, open: false) === first)

        // The next course: the closed column keeps what it had until then.
        inspector.pageShows(second, open: false)
        #expect(inspector.content(for: second, open: false) === first)
        // Back to the first before that: nothing is built for the second.
        inspector.pageShows(first, open: false)
        #expect(frames.frames == nil)
        frames.fire()
        #expect(inspector.detail === first)

        // Left for another page before the content came: nothing comes.
        inspector.pageShows(second, open: false)
        inspector.pageGone()
        frames.fire()
        #expect(inspector.detail === first)
    }

    @Test("an open inspector comes with the page; opened before its content came, it has it at once and keeps it when it closes")
    func openInspectorComesWithThePage() {
        let frames = Frames()
        let inspector = ClosedInspector(later: frames.later)
        let first = CourseDetailModel(courseId: "a"), second = CourseDetailModel(courseId: "b")
        #expect(inspector.content(for: first, open: true) === first)
        inspector.pageShows(first, open: true)
        #expect(inspector.detail === first && frames.frames == nil)

        inspector.pageShows(second, open: false)
        #expect(inspector.content(for: second, open: true) === second)
        inspector.pageShows(second, open: true)
        #expect(frames.frames == nil)
        // Closing again: the same content, not an empty column sliding away.
        #expect(inspector.content(for: second, open: false) === second)
    }

    @Test("display frames: the latest work runs, once; cancelled work never does")
    func displayFrames() async {
        let later = Later.displayFrames()
        var ran: [String] = []
        later.run(1) { ran.append("first") }
        later.run(1) { ran.append("second") }
        for _ in 0 ..< 100 where ran.isEmpty { try? await Task.sleep(for: .milliseconds(20)) }
        #expect(ran == ["second"])
        later.run(1) { ran.append("cancelled") }
        later.cancel()
        try? await Task.sleep(for: .milliseconds(200))
        #expect(ran == ["second"])
    }
}
