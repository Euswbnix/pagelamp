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

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            if let width = proposal.width { seen.offered.append(width) }
            return CGSize(width: proposal.width ?? 10, height: 300)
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

    @Test("beside the open inspector a course's page is as wide as its column, and comes back when it closes")
    func besideTheInspector() async throws {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let course = model.courses[0].course.id
        let detail = CourseDetailModel(courseId: course)
        model.inspectorShown = false
        let window = window(950, CourseDetailView(courseId: course, detail: detail).pageLampEnvironment(model))
        await resize(window, to: 950)
        // The page's scroll view spans the whole detail column, also under the open inspector (its glass
        // floats over it, and the safe area keeps the page out from under it): what is left for the page
        // ends where the inspector begins.
        func page() throws -> (room: CGFloat, width: CGFloat) {
            func all(_ view: NSView) -> [NSScrollView] { (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap(all) }
            let content = try #require(window.contentView)
            let scrolls = all(content).filter { !$0.isHiddenOrHasHiddenAncestor }
                .map { (view: $0, left: $0.convert($0.bounds, to: nil).minX) }.sorted { $0.left < $1.left }
            let page = try #require(scrolls.first)
            return (min(scrolls.dropFirst().first?.left ?? 950, 950), page.view.documentView?.frame.width ?? 0)
        }
        /// Once the column has stopped moving: the same twice, 100 ms apart.
        func settled(after change: () -> Void) async throws -> (room: CGFloat, width: CGFloat) {
            let before = try page()
            change()
            for _ in 0 ..< 60 { await resize(window, to: 950); if try page() != before { break } }
            var last = try page()
            for _ in 0 ..< 60 {
                await resize(window, to: 950)
                await resize(window, to: 950)
                let now = try page()
                if now == last { break }
                last = now
            }
            return last
        }
        #expect(try page() == (950, 950))
        let open = try await settled { model.inspectorShown = true }
        #expect(open.room == 950 - PLSize.inspectorIdeal)
        #expect(open.width == open.room)  // 840 here cut the page's left edge off
        #expect(try await settled { model.inspectorShown = false } == (950, 950))
    }
}
