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
        let earlier = try #require(PageLampAppDelegate.handOverEnd)
        PageLampAppDelegate.welcomeOpened()
        await earlier.value
        #expect(PageLampAppDelegate.welcomeHandsOver && PageLampAppDelegate.handOverEnd == nil)

        // Closed: the guard ends a little later (the main window opens in between).
        PageLampAppDelegate.welcomeClosed()
        #expect(PageLampAppDelegate.welcomeHandsOver)
        // Waits for the end itself: on a busy machine no number of seconds is enough.
        await PageLampAppDelegate.handOverEnd?.value
        #expect(!PageLampAppDelegate.welcomeHandsOver)
    }
}
