// A submit of the Add Source form that didn't add everything: which line says why, and that the
// page scrolls to it (the sheet's and the welcome window's, in windows that are never shown).

import AppKit
import PageLampModel
import SwiftUI
import Testing

@testable import PageLamp

@Suite("Add Source: what went wrong comes into view") @MainActor
struct AddSourceProblemTests {
    @Test("the first problem is the topmost line that says one; every failed submit counts, a good one doesn't")
    func firstProblem() async {
        let (model, _) = makeModel(scenario: .empty, wrap: { HeldSources(base: $0) })  // refuses a "401" feed
        await model.refresh()
        let form = model.makeAddSourceForm()
        #expect(form.firstProblem == nil && form.failedAttempts == 0)

        _ = await form.submitFolderFeed(feedAddress: "")
        #expect(form.firstProblem == .missing(.folderOrFeed) && form.failedAttempts == 1)
        // Both refused: the folder's line is above the feed's.
        form.setFolder("/Users/demo/missing")
        _ = await form.submitFolderFeed(feedAddress: "not a feed")
        #expect(form.firstProblem == .failure(.folder) && form.failedAttempts == 2)
        form.setFolder("/Users/demo/Courses")
        _ = await form.submitFolderFeed(feedAddress: "https://lms.example.edu/401.ics")
        #expect(form.firstProblem == .failure(.feed) && form.failedAttempts == 3)
        // The refused feed's field was emptied: it is asked for, above the refusal.
        _ = await form.submitFolderFeed(feedAddress: "")
        #expect(form.firstProblem == .missing(.feed) && form.failedAttempts == 4)
        #expect(await form.submitFolderFeed(feedAddress: "https://lms.example.edu/feed.ics") != nil)
        #expect(form.firstProblem == nil && form.failedAttempts == 4)

        let canvas = model.makeAddSourceForm()
        canvas.choose(.canvas)
        _ = await canvas.submitCanvas(token: "")
        #expect(canvas.firstProblem == .missing(.canvasAddress) && canvas.failedAttempts == 1)
        canvas.canvasAddress = "lms.example.edu"
        _ = await canvas.submitCanvas(token: "")
        #expect(canvas.firstProblem == .missing(.token) && canvas.failedAttempts == 2)
        // The same refusal twice counts twice: the student may have scrolled away in between.
        for attempt in 3 ... 4 {
            _ = await canvas.submitCanvas(token: "expired-0000")
            #expect(canvas.firstProblem == .failure(.canvas) && canvas.failedAttempts == attempt)
        }
    }

    enum Place: CaseIterable { case sheet, welcome }

    @Test("a refused token or feed address scrolls to its line, again after the student scrolled back", arguments: Place.allCases, [AddSourceForm.Kind.canvas, .folderFeed])
    func scrollsToTheLine(place: Place, kind: AddSourceForm.Kind) async throws {
        let (model, _) = makeModel(scenario: .empty, wrap: { HeldSources(base: $0) })  // refuses a "401" feed
        await model.refresh()
        let form: AddSourceForm
        let window: NSWindow
        switch place {
        case .sheet:
            model.setDisclosureAcknowledged(true)
            form = model.makeAddSourceForm()
            form.choose(kind)
            // Lower than on screen: both kinds have something to scroll.
            window = show(AddSourceSheet(model: model, form: form) {}, model, size: CGSize(width: AddSourceSheet.width, height: 420))
        case .welcome:
            let welcome = WelcomeModel(model: model)
            welcome.step = .source
            form = welcome.form
            form.choose(kind)
            window = show(WelcomePage(welcome: welcome) { _ in }, model, size: WelcomeWindow.size)
        }
        let scroll = try #require(await scrollView(in: window))
        #expect(offset(scroll) == 0)

        for _ in 1 ... 2 {
            switch kind {
            case .canvas:
                form.canvasAddress = "lms.example.edu"
                #expect(await form.submitCanvas(token: "expired-0000") == nil)
            case .folderFeed:
                #expect(await form.submitFolderFeed(feedAddress: "https://lms.example.edu/401.ics") == nil)
            }
            // Its line is the step's last: only the padding under it may be out of view.
            #expect(await settles(window) { hiddenBelow(scroll) <= PLSpace.s6 + 1 }, "\(hiddenBelow(scroll)) pt of the step below what shows")
            #expect(offset(scroll) > 0)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: -scroll.contentInsets.top))
            scroll.reflectScrolledClipView(scroll.contentView)
            #expect(offset(scroll) == 0)
        }
    }

    // MARK: -

    private func show(_ page: some View, _ model: AppModel, size: CGSize) -> NSWindow {
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: page.frame(width: size.width, height: size.height).pageLampEnvironment(model))
        return window
    }

    /// Lays the window out until `condition` holds (false after 5 s).
    private func settles(_ window: NSWindow, _ condition: () -> Bool) async -> Bool {
        for _ in 0 ..< 250 {
            window.layoutIfNeeded()
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(20))
        }
        return false
    }

    /// The page's scroll view once it is laid out.
    private func scrollView(in window: NSWindow) async -> NSScrollView? {
        func find(_ view: NSView?) -> NSScrollView? {
            guard let view else { return nil }
            if let scroll = view as? NSScrollView { return scroll }
            return view.subviews.lazy.compactMap(find).first
        }
        _ = await settles(window) { (find(window.contentView)?.documentView?.frame.height ?? 0) > 0 }
        return find(window.contentView)
    }

    private func offset(_ scroll: NSScrollView) -> CGFloat {
        scroll.contentView.bounds.origin.y + scroll.contentInsets.top
    }

    /// How much of the document is below what the bars leave free.
    private func hiddenBelow(_ scroll: NSScrollView) -> CGFloat {
        let room = scroll.bounds.height - scroll.contentInsets.top - scroll.contentInsets.bottom
        return (scroll.documentView?.frame.height ?? 0) - offset(scroll) - room
    }
}
