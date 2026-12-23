// What follows a change of page instead of coming with it. More than half of a course's first frame
// was the window around the page: the toolbar tiling its items again (about 16 ms) and the closed
// inspector's content (about 14 ms), which nobody sees. The page comes first; the toolbar's items
// change two display frames later, the closed inspector's content a little after that.

import AppKit
import Observation
import PageLampModel

/// Work for a few display frames from now; the latest request wins and runs once.
@MainActor
struct Later {
    var run: (_ frames: Int, _ work: @escaping () -> Void) -> Void
    var cancel: () -> Void

    static func displayFrames() -> Later {
        let frames = NextFrame()
        return Later(run: { frames.run(afterFrames: $0, $1) }, cancel: { frames.cancel() })
    }
}

/// Shows the chosen destination's page, and its toolbar items right after.
@MainActor
final class PageSwitch {
    /// The page has been committed by then (one frame isn't enough: see `NextFrame`).
    static let toolbarFrames = 2

    private let page = Later.displayFrames()
    private let toolbar: Later

    init(toolbar: Later = .displayFrames()) {
        self.toolbar = toolbar
    }

    /// The window appears: page and toolbar at once.
    func start(_ model: AppModel) {
        model.showDestinationPage()
        model.showDestinationToolbar()
    }

    /// The student chose another page. `pageAfter`: Debug, the sidebar's capsule leads the page.
    func destinationChanged(_ model: AppModel, pageAfter frames: Int = 0) {
        guard frames > 0 else { return show(model) }
        page.run(frames) { [weak self, weak model] in
            if let model { self?.show(model) }
        }
    }

    private func show(_ model: AppModel) {
        model.showDestinationPage()
        // Whatever page shows by then, so a quick change never leaves the items of one in between.
        toolbar.run(Self.toolbarFrames) { [weak model] in model?.showDestinationToolbar() }
    }
}

/// The course whose inspector is built while its column is closed: the one on screen, once the page
/// has been there for a few frames, so that opening the column finds it ready. Until then the
/// closed column keeps what it had. An open column shows the page's course at once.
@Observable @MainActor
final class ClosedInspector {
    /// After the toolbar's items (`PageSwitch.toolbarFrames`), not in the same frame.
    static let frames = 8

    private(set) var detail: CourseDetailModel?
    @ObservationIgnored private let later: Later

    init(later: Later = .displayFrames()) {
        self.later = later
    }

    /// What the column holds for the page's course.
    func content(for page: CourseDetailModel, open: Bool) -> CourseDetailModel? {
        open ? page : detail
    }

    /// The page shows this course (or the column opened or closed on it).
    func pageShows(_ page: CourseDetailModel, open: Bool) {
        guard detail !== page else { return later.cancel() }
        if open {
            later.cancel()
            detail = page
        } else {
            later.run(Self.frames) { [weak self] in self?.detail = page }
        }
    }

    /// The student left the course: nothing is built for it any more.
    func pageGone() {
        later.cancel()
    }
}
