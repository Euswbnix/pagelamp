// Whether the sidebar's selection is waiting to slide (`SidebarMotionGate`). The capsule's host view
// says so; the detail column lets the toolbar's items change once the slide is on its way, so that
// their work neither holds the slide up nor shows (the render server draws the slide by itself).
// Not observable: no view is drawn by it.

import Foundation

@MainActor
public final class SidebarSlide {
    /// A slide has been asked for and hasn't started.
    public private(set) var isWaiting = false
    /// The wait is over: the slide starts in this display frame, or it was dropped.
    public var onEnd: (() -> Void)?

    public init() {}

    public func setWaiting(_ waiting: Bool) {
        guard waiting != isWaiting else { return }
        isWaiting = waiting
        if !waiting { onEnd?() }
    }
}
