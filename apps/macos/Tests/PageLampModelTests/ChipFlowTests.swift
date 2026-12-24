// The row that breaks: its parts at the width they want, side by side while the row has room for them,
// and on one baseline (in windows that are never shown).

import AppKit
import PageLampModel
import SwiftUI
import Testing

@testable import PageLamp

@Suite("A row that breaks") @MainActor
struct ChipFlowTests {
    private final class Seen: @unchecked Sendable {
        var frames: [Int: CGRect] = [:]
    }

    private func frames(_ width: CGFloat, _ parts: [AnyView]) -> [CGRect] {
        let seen = Seen()
        let flow = ChipFlow(spacing: 8) {
            ForEach(Array(parts.enumerated()), id: \.offset) { index, part in
                part.onGeometryChange(for: CGRect.self) { $0.frame(in: .named("flow")) } action: { seen.frames[index] = $0 }
            }
        }
        .coordinateSpace(.named("flow"))
        .frame(width: width)
        .fixedSize(horizontal: false, vertical: true)
        let host = NSHostingView(rootView: flow)
        host.frame = NSRect(x: 0, y: 0, width: width, height: 400)
        host.layoutSubtreeIfNeeded()
        return parts.indices.compactMap { seen.frames[$0] }
    }

    @Test("the parts keep the width they want; the row breaks exactly where the next doesn't fit")
    func breaks() {
        let parts = [100, 60, 50].map { AnyView(Color.clear.frame(width: $0, height: 20)) }
        // 100 + 8 + 60 + 8 + 50 = 226
        #expect(frames(226, parts).map(\.minY) == [0, 0, 0])
        #expect(frames(226, parts).map(\.minX) == [0, 108, 176])
        #expect(frames(225, parts).map(\.minY) == [0, 0, 28])
        #expect(frames(167, parts).map(\.minY) == [0, 28, 28])
        #expect(frames(117, parts).map(\.minY) == [0, 28, 56])
        for width in [1000, 226, 225, 167, 117, 100] {
            #expect(frames(CGFloat(width), parts).map(\.width) == [100, 60, 50], "in \(width) pt")
        }
    }

    @Test("a card's three buttons are never cut, down to the narrowest window with the inspector open")
    func buttons() {
        let titles = ["Accept", "Edit…", "Dismiss"]
        let parts = titles.map { title in AnyView(Button(title) {}.buttonStyle(.bordered)) }
        let wanted = frames(1000, parts).map(\.width)
        // 180 pt of page beside the inspector, less the card's padding.
        let narrow = frames(140, parts)
        #expect(narrow.map(\.width) == wanted && Set(narrow.map(\.minY)).count > 1)
    }

    @Test("a text beside a button stands on the button's baseline")
    func baseline() {
        let parts = [AnyView(Text(verbatim: "Wrong week?")), AnyView(Button("Set Term Dates…") {}.buttonStyle(.bordered))]
        let seen = frames(600, parts)
        #expect(seen.count == 2 && seen[1].minY == 0 && seen[0].minY > 0 && seen[0].maxY < seen[1].maxY)
    }
}
