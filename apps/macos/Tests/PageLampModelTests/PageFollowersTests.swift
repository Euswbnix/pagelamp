// The toolbar's items and the closed inspector's content come after the page: a quick change from
// page to page leaves nothing of the pages in between, and builds nothing for a page that is gone.

import AppKit
import PageLampModel
import Testing

@testable import PageLamp

@Suite("What follows a change of page") @MainActor
struct PageFollowersTests {
    /// Display frames (or milliseconds) by hand: the latest request, run by `fire`.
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
        let pages = PageSwitch(toolbar: frames.later, latest: Frames().later)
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

    @Test("with a slide waiting, the items come one frame after it starts, not two after the page, and only once")
    func toolbarWaitsForTheSlide() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let frames = Frames(), latest = Frames()
        let pages = PageSwitch(toolbar: frames.later, latest: latest.later)
        pages.start(model)

        model.destination = .sources
        pages.destinationChanged(model)
        model.sidebarSlide.setWaiting(true)
        frames.fire()  // two frames after the page: the slide still waits
        #expect(model.pageDestination == .sources && model.toolbarDestination == .thisWeek)
        #expect(frames.frames == nil)
        model.sidebarSlide.setWaiting(false)
        #expect(model.toolbarDestination == .thisWeek)  // not in the slide's own frame
        #expect(frames.frames == PageSwitch.toolbarFramesAfterSlide)
        frames.fire()
        #expect(model.toolbarDestination == .sources)
        #expect(frames.frames == nil && latest.frames == nil)

        // The slide starts before the two frames are over: from then on its own frame counts.
        model.destination = .connect
        pages.destinationChanged(model)
        model.sidebarSlide.setWaiting(true)
        #expect(frames.frames == PageSwitch.toolbarFrames)
        model.sidebarSlide.setWaiting(false)
        #expect(frames.frames == PageSwitch.toolbarFramesAfterSlide)
        frames.fire()
        #expect(model.toolbarDestination == .connect)

        // A slide with no change of page (a preview's glide) moves no items.
        model.sidebarSlide.setWaiting(true)
        model.sidebarSlide.setWaiting(false)
        #expect(frames.frames == nil)
    }

    @Test("another choice while the slide waits: the last page's items, one frame after the slide")
    func quickChangeWhileTheSlideWaits() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let frames = Frames(), latest = Frames()
        let pages = PageSwitch(toolbar: frames.later, latest: latest.later)
        pages.start(model)
        model.destination = .sources
        pages.destinationChanged(model)
        model.sidebarSlide.setWaiting(true)
        frames.fire()
        model.destination = .connect
        pages.destinationChanged(model)
        frames.fire()
        #expect(model.pageDestination == .connect && model.toolbarDestination == .thisWeek)
        model.sidebarSlide.setWaiting(false)
        frames.fire()
        #expect(model.toolbarDestination == .connect)
    }

    @Test("a slide that never starts doesn't keep the items: they come after a quarter of a second at the latest")
    func toolbarAtTheLatest() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let frames = Frames(), latest = Frames()
        let pages = PageSwitch(toolbar: frames.later, latest: latest.later)
        pages.start(model)
        model.destination = .sources
        pages.destinationChanged(model)
        model.sidebarSlide.setWaiting(true)
        frames.fire()
        #expect(Double(latest.frames ?? 0) == SidebarMotionGate.maxSlideWait * 1000)
        latest.fire()
        #expect(model.toolbarDestination == .sources)
        // Should it start after all, nothing is due any more.
        model.sidebarSlide.setWaiting(false)
        #expect(frames.frames == nil)

        // By the clock, for real: the latest request, once.
        let clock = Later.milliseconds()
        var ran: [String] = []
        clock.run(20) { ran.append("first") }
        clock.run(20) { ran.append("second") }
        for _ in 0 ..< 100 where ran.isEmpty { try? await Task.sleep(for: .milliseconds(20)) }
        #expect(ran == ["second"])
        clock.run(20) { ran.append("cancelled") }
        clock.cancel()
        try? await Task.sleep(for: .milliseconds(200))
        #expect(ran == ["second"])
    }

    @Test("the first course ever visited brings the inspector in the same change as its page, in a wide window, once")
    func firstCourseVisit() async throws {
        let name = "PageFollowersTests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let visit = FirstCourseVisit(defaults: defaults)
        let pages = PageSwitch(toolbar: Frames().later, latest: Frames().later, firstVisit: visit)
        pages.start(model)
        func choose(_ destination: Destination, wide: Bool = true) {
            model.destination = destination
            pages.destinationChanged(model, windowIsWide: wide)
        }
        let (first, second) = (Destination.course(model.courses[0].course.id), Destination.course(model.courses[1].course.id))
        // While the window restores where the student was, nothing counts as a visit.
        choose(first)
        #expect(!model.inspectorShown && !defaults.bool(forKey: FirstCourseVisit.doneKey))
        choose(.thisWeek)
        model.restoredWindowState = true
        choose(.sources)
        #expect(!model.inspectorShown)
        // Both within the one call: the page never shows without it.
        choose(first)
        #expect(model.pageDestination == first && model.inspectorShown)
        // The student closes it: it stays closed.
        model.inspectorShown = false
        choose(second)
        choose(first)
        #expect(!model.inspectorShown)

        // The first visit in a narrow window counts too.
        defaults.removeObject(forKey: FirstCourseVisit.doneKey)
        choose(second, wide: false)
        choose(first)
        #expect(!model.inspectorShown)
    }

    @Test("the capsule says when a slide waits and when it's over, and waits for none where nobody sees it")
    func capsuleSaysWhenItWaits() {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 220, height: 400), styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        let sidebar = NSView(frame: NSRect(x: 0, y: 0, width: 220, height: 400))
        window.contentView = sidebar
        let host = SidebarCapsuleHostView(frame: sidebar.bounds)
        var waits: [Bool] = []
        host.onSlideWaits = { waits.append($0) }
        sidebar.addSubview(host)
        func choose(_ destination: Destination, row: CGFloat, animates: Bool = true) {
            host.update(
                target: SidebarCapsuleTarget(destination: destination, top: row * 32, height: 32), committed: destination,
                animates: animates, leadsPage: false, style: SidebarCapsuleStyle()
            )
        }
        choose(.thisWeek, row: 0)
        #expect(waits.isEmpty)  // it appears in its place
        choose(.sources, row: 5)
        #expect(waits == [true])
        choose(.thisWeek, row: 0)  // back before it started: no slide
        #expect(waits == [true, false])

        // Reduce Motion, then the sidebar closed: no slide, nothing to wait for.
        choose(.sources, row: 5, animates: false)
        choose(.sources, row: 5)
        sidebar.isHidden = true
        choose(.connect, row: 6)
        #expect(waits == [true, false])
        sidebar.isHidden = false
        choose(.thisWeek, row: 0)
        #expect(waits == [true, false, true])
        // Out of the window: whatever waits is over.
        host.removeFromSuperview()
        #expect(waits == [true, false, true, false])
    }

    @Test("a closed inspector gets the course a little after the page, only the last one's, and none once the page is gone")
    func closedInspectorFollows() async {
        let frames = Frames()
        let inspector = ClosedInspector(later: frames.later)
        let (first, second) = await contents()
        inspector.pageShows(first, open: false)
        #expect(inspector.content(for: first, open: false) == nil)
        #expect(frames.frames == ClosedInspector.frames)
        frames.fire()
        #expect(inspector.content(for: first, open: false) == first)

        // The next course: the closed column keeps what it had until then.
        inspector.pageShows(second, open: false)
        #expect(inspector.content(for: second, open: false) == first)
        // Back to the first before that: nothing is built for the second.
        inspector.pageShows(first, open: false)
        #expect(frames.frames == nil)
        frames.fire()
        #expect(inspector.held == first)

        // Left for another page before the content came: nothing comes.
        inspector.pageShows(second, open: false)
        inspector.pageGone()
        frames.fire()
        #expect(inspector.held == first)
    }

    @Test("an open inspector comes with the page; opened before its content came, it has it at once and keeps it when it closes")
    func openInspectorComesWithThePage() async {
        let frames = Frames()
        let inspector = ClosedInspector(later: frames.later)
        let (first, second) = await contents()
        #expect(inspector.content(for: first, open: true) == first)
        inspector.pageShows(first, open: true)
        #expect(inspector.held == first && frames.frames == nil)

        inspector.pageShows(second, open: false)
        #expect(inspector.content(for: second, open: true) == second)
        inspector.pageShows(second, open: true)
        #expect(frames.frames == nil)
        // Closing again: the same content, not an empty column sliding away.
        #expect(inspector.content(for: second, open: false) == second)
    }

    @Test("the course read again (dates accepted, a sync): a closed inspector follows a little later, an open one at once")
    func inspectorFollowsTheCourse() async {
        let frames = Frames()
        let inspector = ClosedInspector(later: frames.later)
        let (first, second) = await contents()
        // The same page with what the course list has now.
        let again = ClosedInspector.Content(detail: first.detail, summary: second.summary)
        inspector.pageShows(first, open: true)
        inspector.pageShows(again, open: false)
        #expect(inspector.content(for: again, open: false) == first)
        #expect(frames.frames == ClosedInspector.frames)
        frames.fire()
        #expect(inspector.content(for: again, open: false) == again)
        // Opened before it followed: what the course is now.
        inspector.pageShows(first, open: false)
        #expect(inspector.content(for: first, open: true) == first)
        inspector.pageShows(first, open: true)
        #expect(inspector.held == first && frames.frames == nil)
        // A course that is gone leaves the column as it was.
        inspector.pageShows(nil, open: false)
        #expect(inspector.content(for: nil, open: false) == first && inspector.content(for: nil, open: true) == nil)
    }

    /// Two courses as the inspector holds them.
    private func contents() async -> (ClosedInspector.Content, ClosedInspector.Content) {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        func content(_ index: Int) -> ClosedInspector.Content {
            let summary = model.courses[index]
            return ClosedInspector.Content(detail: CourseDetailModel(courseId: summary.course.id), summary: summary)
        }
        return (content(0), content(1))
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
