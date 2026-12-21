// Closing the welcome window, the last window on a first launch, never quits before the main
// window opens.

import AppKit
import Testing
@testable import PageLamp

@MainActor
@Suite("Welcome hand-over", .serialized)
struct WelcomeHandOverTests {
    @Test("While the welcome window hands over, the last window closing doesn't quit")
    func handOver() async throws {
        let delegate = PageLampAppDelegate()
        defer { PageLampAppDelegate.welcomeHandsOver = false }
        PageLampAppDelegate.welcomeOpened()
        #expect(!delegate.applicationShouldTerminateAfterLastWindowClosed(NSApplication.shared))

        // Closed and opened again at once: the earlier close doesn't end the guard.
        PageLampAppDelegate.welcomeClosed()
        PageLampAppDelegate.welcomeOpened()
        try await Task.sleep(for: .milliseconds(2500))
        #expect(PageLampAppDelegate.welcomeHandsOver)

        // Closed: the guard ends a little later (the main window opens in between).
        PageLampAppDelegate.welcomeClosed()
        #expect(PageLampAppDelegate.welcomeHandsOver)
        let end = ContinuousClock.now + .seconds(5)
        while PageLampAppDelegate.welcomeHandsOver, ContinuousClock.now < end {
            try await Task.sleep(for: .milliseconds(100))
        }
        #expect(!PageLampAppDelegate.welcomeHandsOver)
    }
}
