// The performance probe runs on mock data only. PAGELAMP_PERF_PROBE drives the app as a student
// would (it replaces a source's token, saves a course's dates, syncs), so it must never do that
// to a student's real data: it refuses to start unless the model is on mock data, and Debug ▸ Data
// Source is off in a launch with it. Should the data be live all the same, it measures nothing more
// and reports nothing.

import PageLampModel

/// Whether the probe runs, from the environment's value and the model's data.
package nonisolated enum PerfProbeGate {
    package nonisolated enum Decision: Equatable, Sendable {
        /// No probe asked for (no value, or a mode the probe doesn't know).
        case notRequested
        /// Asked for, on the student's real data: nothing runs.
        case refused
        /// Asked for, on mock data: these modes run.
        case run([String])
    }

    /// The main window's modes (several in one launch: "sidebar,inspector,idle").
    package static let mainModes: Set<String> = [
        "inspector", "navigate", "sidebar", "courses", "enter", "capsule", "segment", "status", "noop",
        "sheet", "scroll", "idle", "dates", "proposals", "marks", "deadlinesPage", "all",
    ]
    /// The welcome window's mode (alone).
    package static let welcomeModes: Set<String> = ["welcome"]

    /// What the probe does with `value` (PAGELAMP_PERF_PROBE) over `dataMode`, for the modes in
    /// `known`.
    package static func decide(_ value: String?, dataMode: DataMode, known: Set<String>) -> Decision {
        guard let value else { return .notRequested }
        let modes = value.split(separator: ",").map(String.init)
        guard !modes.isEmpty, modes.allSatisfy(known.contains) else { return .notRequested }
        return allows(dataMode) ? .run(modes) : .refused
    }

    /// Mock data only: never the student's own.
    package static func allows(_ dataMode: DataMode) -> Bool {
        if case .mock = dataMode { return true }
        return false
    }

    /// The probe's one line when it refuses or stops (the runner reads it; the app goes on).
    package static let refusal = "PAGELAMP_PERF {\"error\":\"the probe runs on mock data only\"}"
}
