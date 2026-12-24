// A reading page in columns of every width: one width wherever the whole reading column fits, never
// wider than its column, and back again (in windows that are never shown).

import AppKit
import PageLampModel
import SwiftUI
import Testing

@testable import PageLamp

@Suite("A page keeps one width where it fits") @MainActor
struct PageWidthTests {
    /// What a page's content was offered and where it was put, over all layout passes.
    private final class Seen: @unchecked Sendable {
        var offered: [CGFloat] = []
        var page = CGRect.zero
    }

    /// Content that writes down the widths it is laid out in.
    private struct Probe: Layout {
        let seen: Seen
        var height: CGFloat = 300

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            if let width = proposal.width { seen.offered.append(width) }
            return CGSize(width: proposal.width ?? 10, height: height)
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {}
    }

    private func window(_ width: CGFloat, _ view: some View) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width, height: 760), styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.contentView?.layoutSubtreeIfNeeded()
        return window
    }

    private func resize(_ window: NSWindow, to width: CGFloat) async {
        window.setContentSize(NSSize(width: width, height: 760))
        for _ in 0 ..< 5 {
            window.contentView?.layoutSubtreeIfNeeded()
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    private func scrollViews(_ window: NSWindow) -> [NSScrollView] {
        func all(_ view: NSView) -> [NSScrollView] { (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap(all) }
        return (window.contentView.map(all) ?? []).filter { !$0.isHiddenOrHasHiddenAncestor }
    }

    /// Scroll bars that float over the page (a trackpad) or take room beside it (a mouse, or "always"),
    /// whatever this Mac shows. Returns the room they take.
    private func show(_ bars: NSScroller.Style, in window: NSWindow, width: CGFloat) async throws -> CGFloat {
        let scroll = try #require(scrollViews(window).first)
        scroll.scrollerStyle = bars
        // The page is laid out again at the next change of its width.
        await resize(window, to: width - 1)
        await resize(window, to: width)
        #expect(scroll.scrollerStyle == bars)
        let room = bars == .legacy ? try #require(scroll.verticalScroller).frame.width : 0
        #expect((room > 0) == (bars == .legacy))
        return room
    }

    @Test("the page's width: the whole reading column where the column has room for it, else the column's")
    func widths() {
        #expect(ReadingMeasure.whole == 840)
        let widths: [(column: CGFloat, page: CGFloat)] = [(1400, 840), (841, 840), (840, 840), (839, 839), (650, 650), (300, 300)]
        for (column, page) in widths {
            #expect(ReadingMeasure.page(in: column) == page)
        }
    }

    @Test("a new column width moves the page without laying it out again; a narrow column does, and back")
    func movesOnly() async {
        let seen = Seen()
        let page = ScrollView {
            ReadingPage {
                LampBand(lit: true) { Text(verbatim: "Band") }
            } content: {
                Probe(seen: seen) {}
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { seen.page = $0 }
            }
        }
        let window = window(950, page)
        await resize(window, to: 950)
        #expect(seen.page.width == 840 && seen.page.midX == 475)
        // The sidebar goes: the page moves to the middle of the wider column, laid out at no other width.
        seen.offered = []
        for width in stride(from: 960.0, through: 1180, by: 20) { await resize(window, to: width) }
        #expect(seen.page.width == 840 && seen.page.midX == 590)
        #expect(Set(seen.offered).subtracting([840]).isEmpty)

        // The inspector takes its part: as wide as what is left, not wider.
        await resize(window, to: 650)
        #expect(seen.page.width == 650 && seen.page.minX == 0)
        await resize(window, to: 950)
        #expect(seen.page.width == 840 && seen.page.minX == 55)
    }

    @Test("the column grows past the page's whole width and back: one width at each step, with either scroll bars", arguments: [NSScroller.Style.overlay, .legacy])
    func pastTheWholeWidth(_ bars: NSScroller.Style) async throws {
        let seen = Seen()
        let page = ScrollView {
            ReadingPage {
                LampBand(lit: true) { Text(verbatim: "Band") }
            } content: {
                Probe(seen: seen, height: 1400) {}
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { seen.page = $0 }
            }
        }
        let window = window(820, page)
        await resize(window, to: 820)
        let taken = try await show(bars, in: window, width: 820)
        let columns: [CGFloat] = Array(stride(from: 820, through: 900, by: 4)) + Array(stride(from: 896, through: 820, by: -4))
        for column in columns {
            seen.offered = []
            await resize(window, to: column)
            let width = min(column - taken, 840)
            #expect(seen.page.width == width, "a \(column) pt column")
            // In the middle, to the half point: this window has whole pixels only.
            #expect(abs(seen.page.midX - (column - taken) / 2) <= 0.5, "a \(column) pt column")
            #expect(Set(seen.offered).subtracting([width]).isEmpty, "a \(column) pt column")
        }
    }

    @Test("beside the open inspector a course's page is as wide as its column, and comes back when it closes", arguments: [NSScroller.Style.overlay, .legacy])
    func besideTheInspector(_ bars: NSScroller.Style) async throws {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let course = model.courses[0].course.id
        let detail = CourseDetailModel(courseId: course)
        model.inspectorShown = false
        let window = window(950, CourseDetailView(courseId: course, detail: detail).pageLampEnvironment(model))
        await resize(window, to: 950)
        let taken = try await show(bars, in: window, width: 950)
        // The page's scroll view spans the whole detail column, also under the open inspector (its glass
        // floats over it, and the safe area keeps the page and its scroll bar out from under it): the
        // page's room ends where the inspector or a scroll bar that takes room begins.
        func page() throws -> (room: CGFloat, width: CGFloat) {
            let scrolls = scrollViews(window).map { (view: $0, left: $0.convert($0.bounds, to: nil).minX) }.sorted { $0.left < $1.left }
            let page = try #require(scrolls.first).view
            #expect(page.scrollerStyle == bars)
            let inspector = min(scrolls.dropFirst().first?.left ?? 950, 950)
            let bar = try #require(page.verticalScroller)
            return (bars == .legacy ? min(inspector, bar.convert(bar.bounds, to: nil).minX) : inspector, page.documentView?.frame.width ?? 0)
        }
        /// Once the column has stopped moving: the same twice, 100 ms apart.
        func settled(after change: () -> Void) async throws -> (room: CGFloat, width: CGFloat) {
            let before = try page()
            change()
            _ = try await eventually {
                await resize(window, to: 950)
                return try page() != before
            }
            var last = try page()
            _ = try await eventually {
                await resize(window, to: 950)
                await resize(window, to: 950)
                let now = try page()
                defer { last = now }
                return now == last
            }
            return last
        }
        #expect(try page() == (950 - taken, 950 - taken))
        let open = try await settled { model.inspectorShown = true }
        #expect(open.room == 950 - PLSize.inspectorIdeal - taken)
        #expect(open.width == open.room)  // 840 here cut the page's left edge off
        #expect(try await settled { model.inspectorShown = false } == (950 - taken, 950 - taken))
    }
}
