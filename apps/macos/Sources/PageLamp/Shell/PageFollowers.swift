// What follows a change of page instead of coming with it. More than half of a course's first frame
// was the window around the page: the toolbar tiling its items again (about 16 ms) and the closed
// inspector's content (about 14 ms), which nobody sees. The page comes first, then the sidebar's
// selection starts to slide, then the toolbar's items change, under a movement they can't disturb;
// the closed inspector's content comes a little after that.

import AppKit
import Observation
import PageLampKit
import PageLampModel

/// Work for a few display frames (or milliseconds) from now; the latest request wins and runs once.
@MainActor
struct Later {
    var run: (_ amount: Int, _ work: @escaping () -> Void) -> Void
    var cancel: () -> Void

    static func displayFrames() -> Later {
        let frames = NextFrame()
        return Later(run: { frames.run(afterFrames: $0, $1) }, cancel: { frames.cancel() })
    }

    /// By the clock: a window nobody sees gets no display frames.
    static func milliseconds() -> Later {
        final class Pending { var task: Task<Void, Never>? }
        let pending = Pending()
        return Later(
            run: { amount, work in
                pending.task?.cancel()
                pending.task = Task {
                    try? await Task.sleep(for: .milliseconds(amount))
                    if !Task.isCancelled { work() }
                }
            },
            cancel: { pending.task?.cancel() }
        )
    }
}

/// The inspector opens by itself once: with the first course ever visited, in a window wide enough for
/// it. After that it stays as the student leaves it.
@MainActor
struct FirstCourseVisit {
    static let doneKey = "inspector.firstCourseVisitDone"
    /// Read when the page changes, not with `@AppStorage`: that re-runs a view's body on every write to
    /// the app's defaults.
    var defaults = UserDefaults.standard

    /// Whether the inspector opens with this page. The first course counts as visited either way.
    func opensInspector(with destination: Destination, windowIsWide: Bool) -> Bool {
        guard case .course = destination, !defaults.bool(forKey: Self.doneKey) else { return false }
        defaults.set(true, forKey: Self.doneKey)
        return windowIsWide
    }
}

/// Shows the chosen destination's page, and its toolbar items a moment later: one display frame after
/// the sidebar's selection started to slide, or, with no slide to wait for (Reduce Motion, a course
/// without a row, the sidebar closed), as soon as the page has been committed.
@MainActor
final class PageSwitch {
    /// The page has been committed by then (one frame isn't enough: see `NextFrame`).
    static let toolbarFrames = 2
    /// The slide has gone to the render server by then.
    static let toolbarFramesAfterSlide = 1
    /// At the latest, as the slide itself (`SidebarMotionGate.maxSlideWait`): a sidebar that isn't on
    /// screen may get no display frames, and its slide never starts.
    static let toolbarAtTheLatest = 250

    private let page = Later.displayFrames()
    private let toolbar: Later
    private let latest: Later
    private let firstVisit: FirstCourseVisit
    /// The page is on screen, its items aren't.
    private var toolbarIsDue = false

    init(toolbar: Later = .displayFrames(), latest: Later = .milliseconds(), firstVisit: FirstCourseVisit = FirstCourseVisit()) {
        self.toolbar = toolbar
        self.latest = latest
        self.firstVisit = firstVisit
    }

    /// The window appears: page and toolbar at once.
    func start(_ model: AppModel) {
        model.showDestinationPage()
        model.showDestinationToolbar()
        model.sidebarSlide.onEnd = { [weak self, weak model] in
            if let model { self?.slideStarted(model) }
        }
    }

    /// The student chose another page. `pageAfter`: Debug, the sidebar's capsule leads the page.
    func destinationChanged(_ model: AppModel, windowIsWide: Bool = false, pageAfter frames: Int = 0) {
        guard frames > 0 else { return show(model, windowIsWide) }
        page.run(frames) { [weak self, weak model] in
            if let model { self?.show(model, windowIsWide) }
        }
    }

    private func show(_ model: AppModel, _ windowIsWide: Bool) {
        // In one change with the page. From another view's update, whose order varies, it came after
        // the page now and then, and slid in over it.
        if model.restoredWindowState, firstVisit.opensInspector(with: model.destination, windowIsWide: windowIsWide) {
            model.inspectorShown = true
        }
        model.showDestinationPage()
        toolbarIsDue = true
        toolbar.cancel()  // count from this page, not from the one before
        toolbar.run(Self.toolbarFrames) { [weak self, weak model] in
            // A slide that waits brings the items when it starts (`slideStarted`).
            if let model, !model.sidebarSlide.isWaiting { self?.showToolbar(model) }
        }
        latest.run(Self.toolbarAtTheLatest) { [weak self, weak model] in
            if let model { self?.showToolbar(model) }
        }
    }

    /// The selection starts to slide in this frame (or its slide was dropped): the items in the next.
    private func slideStarted(_ model: AppModel) {
        guard toolbarIsDue else { return }
        toolbar.cancel()  // its frames were counted from the page
        toolbar.run(Self.toolbarFramesAfterSlide) { [weak self, weak model] in
            if let model { self?.showToolbar(model) }
        }
    }

    /// The items of whatever page shows by now: a quick change never leaves those of one in between.
    private func showToolbar(_ model: AppModel) {
        toolbarIsDue = false
        toolbar.cancel()
        latest.cancel()
        PerfProbe.toolbarChanges()  // does nothing unless the probe runs
        model.showDestinationToolbar()
    }
}

/// The course whose inspector is built while its column is closed: the one on screen, once the page
/// has been there for a few frames, so that opening the column finds it ready. Until then the
/// closed column keeps what it had. An open column shows the page's course at once.
@Observable @MainActor
final class ClosedInspector {
    /// After the toolbar's items (`PageSwitch`), not in the same frame.
    static let frames = 8

    /// A course's model and its summary, as the course list had it.
    struct Content: Equatable {
        let detail: CourseDetailModel
        let summary: CourseSummary

        static func == (lhs: Content, rhs: Content) -> Bool {
            lhs.detail === rhs.detail && lhs.summary == rhs.summary
        }
    }

    private(set) var held: Content?
    @ObservationIgnored private let later: Later

    init(later: Later = .displayFrames()) {
        self.later = later
    }

    /// What the column holds for the page's course as it is now.
    func content(for page: Content?, open: Bool) -> Content? {
        open ? page : held
    }

    /// The page shows this course as it is now (or the column opened or closed on it). Closed, the
    /// column follows a little later: another course, or the same one read again (a sync, dates
    /// saved or accepted), which redraws the whole page in one change already.
    func pageShows(_ page: Content?, open: Bool) {
        guard let page, held != page else { return later.cancel() }
        if open {
            later.cancel()
            held = page
        } else {
            later.run(Self.frames) { [weak self] in self?.held = page }
        }
    }

    /// The student left the course: nothing is built for it any more.
    func pageGone() {
        later.cancel()
    }
}
