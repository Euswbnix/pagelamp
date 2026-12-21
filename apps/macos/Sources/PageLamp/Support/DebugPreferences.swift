// Preview-only switches (the Debug menu, PAGELAMP_PREVIEW builds). Nothing else sets them, so a
// release build always runs the defaults.

import Foundation
import Observation

enum DebugPreferences {
    /// The sidebar capsule's timing, to compare on device (spec §2.3 "Motion order"):
    /// false (default): the page switches first and the capsule slides once it is drawn;
    /// true: the capsule starts in the frame of the choice and the page follows two display
    /// frames later (the render server keeps the slide moving while the main thread builds it).
    static let sidebarCapsuleLeads = "debug.sidebarCapsuleLeads"
    /// Course pages show the system section picker (the tabs control of before the glass thumb,
    /// spec §3.2.1) instead of the custom one, to compare on device.
    static let systemSectionPicker = "debug.systemSectionPicker"
}

/// The Debug menu's switches, kept in the app's defaults under `DebugPreferences`; the menu and the
/// views read them here. Not `@AppStorage`, which updates on every write to the app's defaults: in
/// a view that re-runs its body (a sync's first frame drew the sidebar twice); in a `Commands` it
/// re-evaluates the menus, and the menu bar extra's status item writes there each time it updates,
/// which updated the scenes, which updated the status item again: a loop that kept the main thread
/// busy for good (the app's start never ran).
@MainActor @Observable
final class DebugSwitches {
    static let shared = DebugSwitches()

    @ObservationIgnored private let defaults = UserDefaults.standard

    var sidebarCapsuleLeads: Bool {
        didSet { defaults.set(sidebarCapsuleLeads, forKey: DebugPreferences.sidebarCapsuleLeads) }
    }

    var systemSectionPicker: Bool {
        didSet { defaults.set(systemSectionPicker, forKey: DebugPreferences.systemSectionPicker) }
    }

    private init() {
        sidebarCapsuleLeads = defaults.bool(forKey: DebugPreferences.sidebarCapsuleLeads)
        systemSectionPicker = defaults.bool(forKey: DebugPreferences.systemSectionPicker)
    }
}
