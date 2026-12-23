// The welcome window's page in a window that is never shown: what scrolls, and from where. (The
// snapshots draw the page without its scroll view.)

import AppKit
import PageLampModel
import SwiftUI
import Testing

@testable import PageLamp

@Suite("Welcome window") @MainActor
struct WelcomeWindowTests {
    @Test("the first step shows down to its last line without scrolling", arguments: [AppLanguage.english, .simplifiedChinese])
    func firstStepFits(language: AppLanguage) async throws {
        let (model, _) = makeModel(scenario: .empty, language: language)
        await model.refresh()
        let welcome = WelcomeModel(model: model)
        #expect(!welcome.acknowledged)
        let window = show(welcome, model, size: WelcomeWindow.size)
        let scroll = try #require(await scrollView(in: window))
        let step = try #require(scroll.documentView).frame.height
        let room = scroll.bounds.height - scroll.contentInsets.top - scroll.contentInsets.bottom
        // The button bar covers part of the scroll view (else this would measure nothing), and the
        // step's bottom padding may go under it.
        #expect(scroll.contentInsets.bottom > 0)
        #expect(step - PLSpace.s6 <= room, "\(step) pt with its padding, \(room) pt of room")
    }

    @Test("a step after a scrolled one starts at its top")
    func stepsStartAtTheirTop() async throws {
        let (model, _) = makeModel(scenario: .empty)
        await model.refresh()
        let welcome = WelcomeModel(model: model)
        // Lower than the real window: here every step has something to scroll.
        let window = show(welcome, model, size: CGSize(width: WelcomeWindow.size.width, height: 480))
        let first = try #require(await scrollView(in: window))
        first.contentView.scroll(to: NSPoint(x: 0, y: 60))
        first.reflectScrolledClipView(first.contentView)
        #expect(offset(first) == 60)

        welcome.step = .source
        let next = try #require(await scrollView(in: window, otherThan: first), "the next step shares the scroll view")
        #expect(offset(next) == 0)
    }

    // MARK: -

    private func show(_ welcome: WelcomeModel, _ model: AppModel, size: CGSize) -> NSWindow {
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: WelcomePage(welcome: welcome) { _ in }
            .frame(width: size.width, height: size.height)
            .pageLampEnvironment(model))
        return window
    }

    /// The page's scroll view once it is laid out (nil after 5 s).
    private func scrollView(in window: NSWindow, otherThan old: NSScrollView? = nil) async -> NSScrollView? {
        for _ in 0 ..< 250 {
            window.layoutIfNeeded()
            if let found = scrollViews(in: window.contentView).first(where: { $0 !== old && ($0.documentView?.frame.height ?? 0) > 0 }) {
                return found
            }
            try? await Task.sleep(for: .milliseconds(20))
        }
        return nil
    }

    private func scrollViews(in view: NSView?) -> [NSScrollView] {
        guard let view else { return [] }
        return (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap(scrollViews(in:))
    }

    private func offset(_ scroll: NSScrollView) -> CGFloat {
        scroll.contentView.bounds.origin.y + scroll.contentInsets.top
    }
}
