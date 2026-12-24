// Scenes (spec §2.1): the main window, the welcome window (at the first launch, and from Window ▸
// Set Up PageLamp…), Settings and, in preview builds until it ships, the menu bar extra (M3; off
// until the student turns it on in Settings ▸ General). One window at launch: the welcome window
// while no source was added and it wasn't skipped, else the main window (spec §2.2).

import AppKit
import SwiftUI
import PageLampModel

/// The app's scenes; `PageLampApp` (the executable) owns the model and the delegate.
public struct PageLampScenes: Scene {
    /// The main window's scene id (`openWindow(id:)`).
    static let mainWindowID = "main"
    /// The welcome window's scene id.
    static let welcomeWindowID = "welcome"

    /// Settings ▸ General's "Show PageLamp in the menu bar" (spec §2.1: off until chosen).
    static let showInMenuBarKey = "showInMenuBar"

    let model: AppModel
    @AppStorage(PageLampScenes.showInMenuBarKey) private var showInMenuBar = false
    /// Read once at launch, before the model loads (a UI hint, refreshed after each status).
    private let firstRun = LaunchHint.needsWelcome

    public init(model: AppModel) {
        self.model = model
    }

    public var body: some Scene {
        Window(model.menuL10n("mac.app.name"), id: Self.mainWindowID) {
            RootView()
                .pageLampEnvironment(model)
        }
        .defaultSize(width: PLSize.windowMainWidth, height: PLSize.windowMainHeight)
        .windowResizability(.contentMinSize)
        .defaultLaunchBehavior(firstRun ? .suppressed : .presented)
        .commands {
            SidebarCommands()
            InspectorCommands()
            ToolbarCommands()
            PageLampCommands(model: model)
            CourseMenuCommands(model: model)
            #if PAGELAMP_PREVIEW
            DebugCommands(model: model)
            #endif
        }

        Window(model.menuL10n("onboarding.welcome.title"), id: Self.welcomeWindowID) {
            WelcomeWindow()
                .pageLampEnvironment(model)
                .appAppearance(model.appearance)
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)
        .windowBackgroundDragBehavior(.enabled)
        .restorationBehavior(.disabled)
        .defaultLaunchBehavior(firstRun ? .presented : .suppressed)

        Settings {
            SettingsView()
                .pageLampEnvironment(model)
        }

        #if PAGELAMP_PREVIEW
        MenuBarExtra(isInserted: $showInMenuBar) {
            MenuBarWeekView()
                .pageLampEnvironment(model)
        } label: {
            MenuBarLabel()
                .environment(model)
        }
        .menuBarExtraStyle(.window)
        #endif
    }
}

/// Last window closed → quit, unless PageLamp is in the menu bar (spec §2.2), or the welcome
/// window is handing over to the main window.
public final class PageLampAppDelegate: NSObject, NSApplicationDelegate {
    /// Set while the welcome window is open and for a moment after it closes: closing it (Skip for
    /// Now) opens the main window, and the app must not quit in between when it was the last one.
    static var welcomeHandsOver = false
    /// Ends the guard (tests wait for it).
    private(set) static var handOverEnd: Task<Void, Never>?

    override public init() {
        super.init()
    }

    /// The welcome window opened (again): no earlier close may end the guard while it is open.
    static func welcomeOpened() {
        handOverEnd?.cancel()
        handOverEnd = nil
        welcomeHandsOver = true
    }

    /// The welcome window closed: the main window it opened has a moment to appear.
    static func welcomeClosed() {
        handOverEnd?.cancel()
        handOverEnd = Task {
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled else { return }
            welcomeHandsOver = false
        }
    }

    public func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        if Self.welcomeHandsOver { return false }
        return !UserDefaults.standard.bool(forKey: PageLampScenes.showInMenuBarKey)
    }
}

/// Whether the welcome window opens at launch: no source was added yet and it wasn't skipped.
enum LaunchHint {
    static var needsWelcome: Bool {
        // The performance probe opens the window it measures, whatever the hint says.
        if let probe = PerfProbe.opensWelcome { return probe }
        return !UserDefaults.standard.bool(forKey: UserDefaultsSettingsStore.hasSourcesOrSkippedKey)
    }
}
