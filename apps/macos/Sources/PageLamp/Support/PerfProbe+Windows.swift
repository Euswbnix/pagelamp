// The performance probe's window-server watch: this app's on-screen windows (bounds and alpha),
// sampled every 3 ms on a thread of its own. A sheet's own animation can hold the main thread (no
// display-link frames and no timers of the parent window then), so when a sheet is on screen and
// whether its animation moves without a gap is read from the window server instead.

import AppKit
import CoreGraphics

// Off the main actor (the package's default): its thread reads and writes it under the lock.
nonisolated final class WindowServerWatch: @unchecked Sendable {
    nonisolated struct Window: Equatable, Sendable {
        let bounds: CGRect
        let alpha: Double
    }

    nonisolated struct Sample: Sendable {
        let time: CFTimeInterval
        let windows: [Int: Window]
    }

    private let lock = NSLock()
    private var samples: [Sample] = []
    private var running = true

    init() {
        let thread = Thread { [self] in
            while isRunning {
                record()
                usleep(3000)
            }
        }
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    private var isRunning: Bool { lock.withLock { running } }

    private func record() {
        let pid = Int(getpid())
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        var windows: [Int: Window] = [:]
        for info in list where (info[kCGWindowOwnerPID as String] as? Int) == pid {
            guard let number = info[kCGWindowNumber as String] as? Int,
                  let dict = info[kCGWindowBounds as String] as? NSDictionary,
                  let bounds = CGRect(dictionaryRepresentation: dict as CFDictionary) else { continue }
            windows[number] = Window(bounds: bounds, alpha: info[kCGWindowAlpha as String] as? Double ?? 1)
        }
        let sample = Sample(time: CACurrentMediaTime(), windows: windows)
        lock.withLock { samples.append(sample) }
    }

    /// Stops the thread and gives what it saw.
    func stop() -> [Sample] {
        lock.withLock {
            running = false
            return samples
        }
    }

    /// From the change at `start`: when a window first came or went (ms), how many times the
    /// windows' bounds or alpha changed after that, and the longest gap between two changes while
    /// they changed (a gap over 1.5 frames is a frame the animation didn't move in).
    static func analyse(_ samples: [Sample], start: CFTimeInterval) -> [String: Double] {
        guard let first = samples.first else { return [:] }
        let before = Set(first.windows.keys)
        var cameOrWentAt: CFTimeInterval?
        var changes: [CFTimeInterval] = []
        var last = first.windows
        for sample in samples.dropFirst() {
            if cameOrWentAt == nil, Set(sample.windows.keys) != before { cameOrWentAt = sample.time }
            if sample.windows != last {
                changes.append(sample.time)
                last = sample.windows
            }
        }
        var maxGap = 0.0
        if changes.count > 1 { for j in 1..<changes.count { maxGap = max(maxGap, changes[j] - changes[j - 1]) } }
        return [
            "windowCameOrWentMs": cameOrWentAt.map { ($0 - start) * 1000 } ?? -1,
            "windowChanges": Double(changes.count),
            "windowChangesForMs": changes.count > 1 ? (changes.last! - changes.first!) * 1000 : 0,
            "windowMaxGapMs": maxGap * 1000,
        ]
    }
}
