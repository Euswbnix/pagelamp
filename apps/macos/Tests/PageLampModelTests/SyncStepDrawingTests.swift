// What a sync's step draws again on Sources & Sync, in a window that is never shown. Each step
// used to draw the whole page and the capsule's glass: 9 to 18 ms of the main thread.

import AppKit
import PageLampKit
import PageLampModel
import QuartzCore
import SwiftUI
import Testing

@testable import PageLamp

@Suite("A sync's steps on Sources & Sync") @MainActor
struct SyncStepDrawingTests {
    @Test("a step draws the running source's bar and numbers, not the page, a section or the capsule; the source's end draws them", arguments: [false, true])
    func stepDrawsLittle(syncAll: Bool) async throws {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let source = try #require(model.sources.first { $0.id == "ical:demo-calendar" })
        // Sync Now on the source, or Sync All with another one done before it.
        var progress = SyncProgress(starting: source.id, label: source.label)
        if syncAll {
            let first = try #require(model.sources.first { $0.id == "folder:demo-courses" })
            progress = SyncProgress(sourceCount: model.sources.count)
            progress.apply(.sourceStarted(sourceId: first.id, label: first.label))
            progress.apply(.sourceFinished(sourceId: first.id, ok: true, error: nil, errorKind: nil))
            progress.apply(.sourceStarted(sourceId: source.id, label: source.label))
        }
        func show(_ event: SyncEvent) {
            progress.apply(event)
            model.syncProgress = progress
            model.capsule = .syncing(progress.capsule)
        }
        func step(_ current: UInt32) -> SyncEvent {
            .progress(sourceId: source.id, message: "Indexing materials (\(current)/9)", current: current, total: 9, stage: nil, course: nil)
        }
        show(step(1))

        let size = CGSize(width: 900, height: 1400)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: SourcesPage()
            .overlay(alignment: .bottom) { AccessoryBar() }
            .frame(width: size.width, height: size.height)
            .pageLampEnvironment(model))
        for _ in 0 ..< 10 {
            window.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(20))
        }

        /// The bodies that run for `event`. No await: other tests draw these views too.
        func drawn(_ event: SyncEvent) -> Set<String> {
            window.layoutIfNeeded()
            PerfProbe.trace = []
            PerfProbe.traceStart = CACurrentMediaTime()
            defer { PerfProbe.traceStart = nil }
            show(event)
            window.layoutIfNeeded()
            return Set(PerfProbe.trace.map { String($0.prefix { $0 != " " }) })
        }
        // The bar's and the ring's values, as the controls have them.
        func shown() -> [Double] {
            progressIndicators(in: window.contentView).filter { !$0.isIndeterminate }
                .map { ($0.doubleValue - $0.minValue) / ($0.maxValue - $0.minValue) }
        }
        for current in [2, 3] as [UInt32] {
            #expect(drawn(step(current)) == ["sourceProgress"])
            let fraction = Double(current) / 9
            #expect(shown().count == 2 && shown().allSatisfy { abs($0 - fraction) < 0.001 }, "\(shown()), expected \(fraction) twice")
        }
        let end = drawn(.sourceFinished(sourceId: source.id, ok: true, error: nil, errorKind: nil))
        #expect(end.isSuperset(of: ["sourcesPage", "sourceSection"]))
        if syncAll {
            // The next source: its section, and the capsule's words.
            let next = try #require(model.sources.first { $0.kind == .canvas })
            let started = drawn(.sourceStarted(sourceId: next.id, label: next.label))
            #expect(started.isSuperset(of: ["sourcesPage", "sourceSection", "sourceProgress", "capsule"]))
        }
    }

    private func progressIndicators(in view: NSView?) -> [NSProgressIndicator] {
        guard let view else { return [] }
        return (view as? NSProgressIndicator).map { [$0] } ?? view.subviews.flatMap(progressIndicators(in:))
    }
}
