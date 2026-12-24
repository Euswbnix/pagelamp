// Performance probe (a debug tool; does nothing unless PAGELAMP_PERF_PROBE is set, and only on
// mock data: PerfProbe+Gate.swift).
//
// PAGELAMP_PERF_PROBE=inspector | sidebar | navigate | courses | enter | all opens a course and
// repeats the interaction exactly as the UI does it (the inspector button, the sidebar toggle,
// page switches), records every display frame with the window's display link, prints one JSON
// line (median first-frame delay, longest frame, hitch ms per second, main-thread CPU time, where
// the long frames were) and quits. Panel-animation jank has no unit-test seam (it lives in
// AppKit's window layout), so run scripts/perf-probe.sh on a release build before and after
// layout changes.
//
// PAGELAMP_PERF_PROBE=capsule drives the sidebar with real input events (clicks with a 0 and a
// 50 ms press, arrows, a held arrow, ⌘1/2/3, a drag, type-select, a cross-link) and records the
// selection capsule's on-screen position on every display frame (one layer read per frame), to
// check that every change slides, smoothly, after the new page's first frame (spec §2.3 "Motion
// order"), and that page switches never queue up.
//
// PAGELAMP_PERF_PROBE=welcome opens the welcome window instead of the main window and steps it
// forward and back (the step push, spec §3.6); =status shows the status capsule's "Token replaced"
// with its fused Sync Now on Sources & Sync, then presses Sync Now (mock data only).
//
// PAGELAMP_PERF_PROBE=sheet opens and closes the Add Source sheet; =scroll scrolls This Week and a
// course's Timeline with real scroll-wheel events (as a mouse wheel), down and back up; =idle
// leaves the window open and in front for 30 s, then the app hidden for 30 s, and reports the
// main thread's and the whole process's CPU and how often the main run loop woke (a repeating
// layout or body loop shows in both); =dates opens and closes the course dates sheet, then saves
// with a copy to the other courses and undoes it; =noop measures nothing changing (the counters'
// own noise). Every interaction also counts its frames over budget (gaps over 1.5 frames: 12.5 ms
// at 120 Hz) and its main-thread stalls over 8.3 ms (what drops a frame at 120 Hz, read on any
// display), and the sheets' are also timed from the window server (PerfProbe+Windows.swift).
//
// PAGELAMP_PERF_PROBE=segment drives the course section picker's glass thumb (spec §3.2.1) through
// every kind of change (real clicks with a 50 and a 0 ms press, or only PAGELAMP_PERF_PRESS ms;
// down and up in one pass; a held press; a drag; → and Space; VoiceOver's press; the model; Go ▸
// Current Week; a retarget; a cross-link and a second one) and records the thumb's on-screen x on
// every display frame (one layer read per frame), to check that every change slides, from the
// frame after the input, smoothly per unit of time (the render server draws the spring while the
// section builds), and that the selection changes only on mouse-up.

import AppKit
import QuartzCore
import SwiftUI
import PageLampModel

@MainActor
final class PerfProbe: NSObject {
    static let toggleSidebar = Notification.Name("PerfProbe.toggleSidebar")
    /// Gives the sidebar keyboard focus (the capsule mode's keys go to it).
    static let focusSidebar = Notification.Name("PerfProbe.focusSidebar")
    /// The sidebar's capsule host while the capsule mode runs (`register(capsuleHost:)`).
    private static weak var capsuleHost: SidebarCapsuleHostView?
    /// The course section picker while the segment mode runs (`register(segmentedControl:)`; the
    /// latest wins: a cross-link builds a new one).
    private static weak var segmentedControl: GlassSegmentedControl?
    private static let requestedMode = ProcessInfo.processInfo.environment["PAGELAMP_PERF_PROBE"]
    /// The app was launched with PAGELAMP_PERF_PROBE: Debug ▸ Data Source is off.
    static var isRequested: Bool { requestedMode != nil }
    static var longFrames: [[Double]] = []
    private var stamps: [CFTimeInterval] = []
    private var interval: CFTimeInterval = 1.0 / 60.0
    var link: CADisplayLink?
    /// The capsule mode's per-frame record while a change is measured (nil otherwise).
    private var capsuleSamples: [CapsuleSample]?
    /// The segment mode's per-frame record while a change is measured (nil otherwise).
    private var segmentSamples: [SegmentSample]?
    private var trackedModel: AppModel?

    /// The capsule host registers itself when it enters a window; kept only for the capsule mode.
    static func register(capsuleHost host: SidebarCapsuleHostView) {
        guard requestedMode == "capsule" else { return }
        capsuleHost = host
    }

    /// The toolbar's items are about to change (`PageSwitch`); when they are complete is measured from it.
    static func toolbarChanges() {
        guard isRequested else { return }
        toolbarChangedAt = CACurrentMediaTime()
    }
    private static var toolbarChangedAt: CFTimeInterval?

    /// The section picker registers itself when it enters a window; kept only for the segment mode.
    static func register(segmentedControl control: GlassSegmentedControl) {
        guard requestedMode == "segment" else { return }
        segmentedControl = control
    }

    static func runIfRequested(model: AppModel) async {
        // One mode, or several in one launch ("sidebar,inspector,idle"); on mock data only.
        switch PerfProbeGate.decide(requestedMode, dataMode: model.dataMode, known: PerfProbeGate.mainModes) {
        case .notRequested:
            return
        case .refused:
            Self.refuse()
        case .run:
            let probe = PerfProbe()
            probe.gateModel = model
            await probe.run(model: model)
        }
    }

    /// The model whose data the probe checks before every interaction (mock data only).
    private weak var gateModel: AppModel?

    /// Whether the probe may go on: the model is still on mock data. Debug ▸ Data Source is off
    /// in a launch with the probe, so this is the second guard: on live data `measure` runs no
    /// change, and the probe ends without a report and without quitting the app.
    private func onMockData() -> Bool {
        guard let gateModel else { return false }
        return PerfProbeGate.allows(gateModel.dataMode)
    }

    /// The refusal, once: the runner reads it, and the app goes on as it is.
    private static func refuse() {
        print(PerfProbeGate.refusal)
        fflush(stdout)
    }

    /// What the process has done so far, in instructions and cycles. A stall's length depends on the
    /// clock the processor happens to run at (the same launch can stall once or six times per sidebar
    /// toggle); the instructions of a change don't, so two builds compare by them.
    nonisolated static func processWork() -> (instructions: UInt64, cycles: UInt64) {
        var info = rusage_info_v4()
        let failed = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0) }
        }
        return failed == 0 ? (info.ri_instructions, info.ri_cycles) : (0, 0)
    }

    private var cpuStamps: [(CFTimeInterval, Double)] = []
    /// Main-thread CPU time in ms (not affected by other processes taking the CPU).
    private static func threadCPUms() -> Double { Double(clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)) / 1_000_000 }

    @objc private func tick(_ link: CADisplayLink) {
        stamps.append(link.timestamp)
        cpuStamps.append((CACurrentMediaTime(), Self.threadCPUms()))
        let frame = link.targetTimestamp - link.timestamp
        if frame > 0 { interval = frame }
        // The segment mode: one layer read per frame.
        if segmentSamples != nil, let control = Self.segmentedControl, let layer = control.thumbLayer, let model = trackedModel {
            let read = CACurrentMediaTime()
            // A slide added after this frame began and before this read may not be committed yet.
            let committed = !(control.lastSlideTime > link.timestamp && control.lastSlideTime <= read)
            segmentSamples?.append(SegmentSample(
                frame: link.timestamp, read: read, x: Double((layer.presentation() ?? layer).frame.origin.x),
                committed: committed, control: ObjectIdentifier(control),
                section: model.selectedCourseId.map { model.ui(for: $0).section }
            ))
        }
        // The capsule mode: one layer read per frame (walking the window would distort the timing).
        if capsuleSamples != nil, let host = Self.capsuleHost, let layer = host.capsuleLayer, let model = trackedModel {
            let y = Double((layer.presentation() ?? layer).position.y)
            // A slide added earlier in this same frame isn't committed yet: its read is not what
            // the screen shows (the analysis interpolates it).
            let committed = abs(host.lastSlideFrame - link.timestamp) > 0.001
            capsuleSamples?.append(CapsuleSample(
                frame: link.timestamp, read: CACurrentMediaTime(), y: y, committed: committed, destination: model.pageDestination
            ))
        }
    }

    func sleep(_ seconds: Double) async {
        try? await Task.sleep(for: .seconds(seconds))
    }

    private func run(model: AppModel) async {
        let env = ProcessInfo.processInfo.environment
        let code = env["PAGELAMP_PERF_COURSE"] ?? "DEMO310"
        let toggles = Int(env["PAGELAMP_PERF_TOGGLES"] ?? "") ?? 10
        // Wait for the fixture data.
        for _ in 0..<100 where model.courses.isEmpty { await sleep(0.1) }
        guard let course = model.courses.first(where: { $0.course.code == code }) ?? model.courses.first else {
            print("PAGELAMP_PERF {\"error\":\"no courses\"}"); NSApp.terminate(nil); return
        }
        model.inspectorShown = false
        model.destination = .course(course.course.id)
        await sleep(2.0)
        guard let view = NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil })?.contentView else {
            print("PAGELAMP_PERF {\"error\":\"no window\"}"); NSApp.terminate(nil); return
        }
        NSApp.activate()
        view.window?.makeKeyAndOrderFront(nil)
        let link = view.displayLink(target: self, selector: #selector(tick(_:)))
        link.add(to: .main, forMode: .common)
        self.link = link
        await sleep(0.5)

        var modes = Set((env["PAGELAMP_PERF_PROBE"] ?? "all").split(separator: ",").map(String.init))
        if modes.remove("all") != nil { modes.formUnion(["inspector", "sidebar", "navigate"]) }
        var report: [String: Any] = ["refreshHz": (1 / interval).rounded()]
        if modes.contains("inspector") {
            model.destination = .course(course.course.id)
            await sleep(1.0)
            var runs: [[String: Double]] = []
            for _ in 0..<toggles {
                runs.append(await measure { model.inspectorShown.toggle() })  // the toolbar button
            }
            report["inspector"] = Self.summarise(runs)
        }
        if modes.contains("sidebar") {
            // PAGELAMP_PERF_PAGE=thisWeek | sources | connect toggles the sidebar over that page instead.
            model.destination = switch env["PAGELAMP_PERF_PAGE"] {
            case "thisWeek": .thisWeek
            case "sources": .sources
            case "connect": .connect
            default: .course(course.course.id)
            }
            model.inspectorShown = false
            await sleep(1.0)
            var runs: [[String: Double]] = []
            for _ in 0..<toggles {
                runs.append(await measure { NotificationCenter.default.post(name: Self.toggleSidebar, object: nil) })
            }
            report["sidebar"] = Self.summarise(runs)
        }
        if modes.contains("courses") {
            // Course to course: the course page is rebuilt and loads its data each time.
            let ids = model.courses.prefix(3).map { $0.course.id }
            var runs: [[String: Double]] = []
            for i in 0..<(toggles * 2) {
                let id = ids[i % ids.count]
                runs.append(await measure { model.destination = .course(id) })
            }
            report["courses"] = Self.summarise(runs)
        }
        if modes.contains("enter") {
            // This Week → course → This Week: the course page is built from scratch each time.
            var runs: [[String: Double]] = []
            for _ in 0..<toggles {
                runs.append(await measure { model.destination = .course(course.course.id) })
                _ = await measure { model.destination = .thisWeek }
            }
            report["enter"] = Self.summarise(runs)
        }
        if modes.contains("capsule") {
            report["capsule"] = await runCapsule(model: model, view: view)
        }
        if modes.contains("status") {
            report["status"] = await runStatus(model: model, toggles: toggles)
        }
        if modes.contains("noop") {
            // The control: nothing changes (the counters' own noise).
            model.destination = .course(course.course.id)
            await sleep(1.0)
            var runs: [[String: Double]] = []
            for _ in 0..<toggles { runs.append(await measure {}) }
            report["noop"] = Self.summarise(runs)
        }
        if modes.contains("sheet") {
            report["sheet"] = await runSheet(model: model, toggles: toggles)
        }
        if modes.contains("scroll") {
            report["scroll"] = await runScroll(model: model, view: view, courseId: course.course.id, toggles: toggles)
        }
        if modes.contains("idle") {
            // The probe's own display link would wake the main thread every frame.
            link.isPaused = true
            report["idle"] = await runIdle(model: model)
            link.isPaused = false
        }
        if modes.contains("dates") {
            report["dates"] = await runDates(model: model, view: view, toggles: toggles)
        }
        if modes.contains("marks") {
            report["marks"] = await runMarks(model: model, toggles: toggles)
        }
        if modes.contains("deadlinesPage") {
            report["deadlinesPage"] = await runDeadlinesPage(model: model, view: view, toggles: toggles)
        }
        if modes.contains("proposals") {
            report["timeline"] = await runTimeline(model: model, toggles: toggles)
            report["proposals"] = await runProposals(model: model, view: view, toggles: toggles)
        }
        if modes.contains("segment") {
            // A course whose current week is known (Go ▸ Current Week works from Deadlines).
            let segmentCourse = env["PAGELAMP_PERF_COURSE"] == nil ? model.courses.first { $0.course.code == "DEMO205" } ?? course : course
            report["segment"] = await runSegment(model: model, view: view, courseId: segmentCourse.course.id, clicks: toggles)
        }
        if modes.contains("navigate") {
            model.inspectorShown = false
            let stops: [Destination] = [.thisWeek, .course(course.course.id), .sources, .connect]
            var perStop: [String: [[String: Double]]] = [:]
            for _ in 0..<max(toggles, 3) {
                for stop in stops {
                    let r = await measure { model.destination = stop }
                    perStop[Self.name(stop), default: []].append(r)
                }
            }
            report["navigate"] = perStop.mapValues { Self.summarise($0, skip: 1) }
        }
        link.invalidate()
        report["longFramesAtMs"] = Self.longFrames
        let counts = Self.longFrames.map { Double($0.count) }
        let even = counts.enumerated().filter { $0.offset % 2 == 0 }.map(\.element)
        let odd = counts.enumerated().filter { $0.offset % 2 == 1 }.map(\.element)
        report["longPerToggleEven"] = even.reduce(0, +) / Double(max(even.count, 1))
        report["longPerToggleOdd"] = odd.reduce(0, +) / Double(max(odd.count, 1))
        guard onMockData() else { return Self.refuse() }
        let data = try? JSONSerialization.data(withJSONObject: report, options: [.sortedKeys])
        print("PAGELAMP_PERF " + (data.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"))
        fflush(stdout)
        NSApp.terminate(nil)
    }

    // MARK: Welcome window and status capsule (M-A)

    /// Whether the app opens the welcome window at launch, when a probe runs (nil: no probe).
    static var opensWelcome: Bool? {
        requestedMode.map { $0 == "welcome" }
    }

    /// The welcome mode, from the welcome window once its model is loaded. In a task of its own:
    /// the window's `.task` can be cancelled under it (then every sleep returns at once).
    static func runWelcomeIfRequested(welcome: WelcomeModel, model: AppModel) {
        switch PerfProbeGate.decide(requestedMode, dataMode: model.dataMode, known: PerfProbeGate.welcomeModes) {
        case .notRequested:
            return
        case .refused:
            Self.refuse()
        case .run:
            let probe = PerfProbe()
            probe.gateModel = model
            Task { await probe.runWelcome(welcome) }
        }
    }

    /// The step push both ways (Get Started, Back), without acknowledging anything.
    private func runWelcome(_ welcome: WelcomeModel) async {
        let toggles = Int(ProcessInfo.processInfo.environment["PAGELAMP_PERF_TOGGLES"] ?? "") ?? 10
        await sleep(1.5)
        // The welcome window: titled (its title bar is hidden), unlike the status bar's.
        guard let view = NSApp.windows.first(where: { $0.isVisible && $0.styleMask.contains(.titled) && $0.contentView != nil })?.contentView else {
            print("PAGELAMP_PERF {\"error\":\"no window\"}"); NSApp.terminate(nil); return
        }
        NSApp.activate()
        view.window?.makeKeyAndOrderFront(nil)
        // Launched from a shell the app may stay behind the front app, and an occluded window
        // gets no display frames: float it for the probe.
        view.window?.level = .floating
        view.window?.orderFrontRegardless()
        await sleep(0.5)
        // A locked screen or a sleeping display occludes every window: no frames to measure.
        if let window = view.window, !window.occlusionState.contains(.visible) {
            print("PAGELAMP_PERF {\"error\":\"the window is occluded (display asleep, screen locked or covered)\"}")
            fflush(stdout)
            NSApp.terminate(nil)
            return
        }
        let link = view.displayLink(target: self, selector: #selector(tick(_:)))
        link.add(to: .main, forMode: .common)
        await sleep(0.5)
        var forward: [[String: Double]] = []
        var back: [[String: Double]] = []
        for _ in 0..<toggles {
            forward.append(await measure { welcome.step = .source })
            back.append(await measure { welcome.step = .welcome })
        }
        link.invalidate()
        let report: [String: Any] = [
            "refreshHz": (1 / interval).rounded(),
            "window": [Double(view.bounds.width), Double(view.bounds.height)],
            "frames": Double(stamps.count),
            "welcomeForward": Self.summarise(forward),
            "welcomeBack": Self.summarise(back),
            "longFramesAtMs": Self.longFrames,
        ]
        guard onMockData() else { return Self.refuse() }
        let data = try? JSONSerialization.data(withJSONObject: report, options: [.sortedKeys])
        print("PAGELAMP_PERF " + (data.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"))
        fflush(stdout)
        NSApp.terminate(nil)
    }

    /// "Token replaced" coming in with its fused Sync Now, then Sync Now pressed; on mock data
    /// only (the replacement goes to the facade).
    private func runStatus(model: AppModel, toggles: Int) async -> [String: Any] {
        guard case .mock = model.dataMode, let canvas = model.sources.first(where: { $0.kind == .canvas }) else {
            return ["error": "needs mock data with a Canvas source"]
        }
        model.inspectorShown = false
        model.destination = .sources
        await sleep(1.0)
        var shown: [[String: Double]] = []
        var synced: [[String: Double]] = []
        var syncTrace: [[String: [String]]] = []
        for _ in 0..<toggles {
            shown.append(await measure { Task { try? await model.replaceSecret(sourceId: canvas.id, secret: "demo-token-0000") } })
            Self.trace = []
            Self.traceStart = CACurrentMediaTime()
            synced.append(await measure { Task { await model.syncSource(canvas.id) } })
            Self.traceStart = nil
            syncTrace.append(["bodies": Self.trace, "stalls": Self.lastStalls])
            for _ in 0..<100 where model.isSyncing { await sleep(0.1) }
        }
        return ["replaced": Self.summarise(shown), "syncNow": Self.summarise(synced), "syncTrace": syncTrace]
    }

    /// One interaction: run `change`, watch frames for `seconds`.
    func measure(for seconds: Double = 0.9, watchWindows: Bool = false, _ change: () -> Void) async -> [String: Double] {
        // Never on the student's own data: no change, nothing measured.
        guard onMockData() else { return [:] }
        stamps.removeAll()
        cpuStamps.removeAll()
        let watch = watchWindows ? WindowServerWatch() : nil
        if watch != nil { await sleep(0.05) }  // its first samples: the windows before the change
        Self.toolbarChangedAt = nil
        let workBefore = Self.processWork()
        let cpuStart = Self.threadCPUms()
        let start = CACurrentMediaTime()
        change()
        let afterChange = CACurrentMediaTime()
        // A 2 ms timer on the main run loop: a gap over 8.3 ms between its fires is a main-thread
        // stall that would drop a frame at 120 Hz (also measurable on a 60 Hz display).
        let fires = Fires(start)
        let stallTimer = Timer(timeInterval: 0.002, repeats: true) { _ in fires.times.append(CACurrentMediaTime()) }
        RunLoop.main.add(stallTimer, forMode: .common)
        await sleep(seconds)
        stallTimer.invalidate()
        let times = fires.times
        let work = Self.processWork()
        var stalls: [Double] = []
        // Those that start after the change's first display frame (its build is allowed time).
        var stallsAfterFirst = 0
        var longestAfterFirst = 0.0
        let firstFrame = stamps.first { $0 >= start - 0.001 } ?? start
        Self.lastStalls = []
        if times.count > 1 {
            for j in 1..<times.count where times[j] - times[j - 1] > 1.0 / 120 {
                stalls.append((times[j] - times[j - 1]) * 1000)
                Self.lastStalls.append("\(Int(((times[j - 1] - start) * 1000).rounded()))+\(Int(((times[j] - times[j - 1]) * 1000).rounded()))")
                if times[j - 1] >= firstFrame {
                    stallsAfterFirst += 1
                    longestAfterFirst = max(longestAfterFirst, (times[j] - times[j - 1]) * 1000)
                }
            }
        }
        // The change's own work: from the click until the main thread is first free again (stalls one
        // right after the other count as one). The first display tick can come before it, and the
        // change is on screen after it.
        var workUntil = 0.0
        for j in 1..<max(times.count, 1) where times[j] - times[j - 1] > 1.0 / 120 {
            let begins = (times[j - 1] - start) * 1000
            guard begins <= (workUntil == 0 ? 5 : workUntil + 3) else { break }
            workUntil = (times[j] - start) * 1000
        }
        // The longest piece of main-thread work, whatever its length (2 ms is the timer's own step):
        // from the first display frame on, and from when the change's own work was done as well.
        let pieces = times.indices.dropFirst().map { (begins: times[$0 - 1], length: (times[$0] - times[$0 - 1]) * 1000) }
        let longestPiece = pieces.filter { $0.begins >= firstFrame }.map(\.length).max() ?? 0
        let longestAfterWork = pieces.filter { $0.begins >= max(firstFrame, start + workUntil / 1000) }.map(\.length).max() ?? 0
        // When the toolbar's items were complete: the end of the piece that changed them, or of the
        // change's own work where they came with it.
        let toolbarPiece = Self.toolbarChangedAt.flatMap { changed in
            pieces.filter { $0.begins + $0.length / 1000 > changed && $0.begins <= changed + interval }.max { $0.length < $1.length }
        }
        let toolbarDone = toolbarPiece.map { ($0.begins - start) * 1000 + $0.length } ?? workUntil
        let window = stamps.filter { $0 >= start - 0.001 }
        var gaps: [Double] = []
        if window.count > 1 { for j in 1..<window.count { gaps.append(window[j] - window[j - 1]) } }
        let firstGap = (window.first ?? start) - start
        let hitchAfterFirst = gaps.reduce(0) { $0 + max(0, $1 - interval * 1.5) }
        let hitch = hitchAfterFirst + max(0, firstGap - interval * 1.5)
        // Where the long frames are: offsets (ms after the change) of gaps > 1.5 frames
        var longAt: [Double] = []
        if firstGap > interval * 1.5 { longAt.append(0) }
        if window.count > 1 { for j in 1..<window.count where window[j] - window[j - 1] > interval * 1.5 { longAt.append(((window[j - 1] - start) * 1000).rounded()) } }
        Self.longFrames.append(longAt)
        // CPU the main thread spent until the first frame after the change, and over the 0.9 s.
        let cpuFirst = (cpuStamps.first { $0.0 >= start }?.1 ?? cpuStart) - cpuStart
        let cpuTotal = (cpuStamps.last?.1 ?? cpuStart) - cpuStart
        var result: [String: Double] = [
            "workUntilMs": workUntil,
            "toolbarDoneMs": toolbarDone,
            "longestPieceMs": longestPiece,
            "longestAfterWorkMs": longestAfterWork,
            "instructionsM": Double(work.instructions &- workBefore.instructions) / 1e6,
            "cyclesM": Double(work.cycles &- workBefore.cycles) / 1e6,
            "cpuFirstMs": cpuFirst,
            "cpuTotalMs": cpuTotal,
            "syncMs": (afterChange - start) * 1000,
            "firstFrameMs": firstGap * 1000,
            "maxGapMs": max(gaps.max() ?? 0, firstGap) * 1000,
            "hitchMsPerS": hitch * 1000 / seconds,
            // The frames after the first one (an animation's smoothness; the first is its latency).
            "hitchAfterFirstMsPerS": hitchAfterFirst * 1000 / seconds,
            "frames": Double(window.count),
            // Frames over budget: gaps over 1.5 frames (each is at least one frame dropped).
            "overBudget": Double(longAt.count),
            "stallsOver8ms": Double(stalls.count),
            "stallsAfterFirstFrame": Double(stallsAfterFirst),
            "longestStallMs": stalls.max() ?? 0,
            "longestStallAfterFirstMs": longestAfterFirst,
        ]
        if let watch {
            result.merge(WindowServerWatch.analyse(watch.stop(), start: start)) { $1 }
        }
        return result
    }

    /// Which clock these runs had: the process's cycles per nanosecond of main-thread CPU time. Not the
    /// frequency itself (the other threads' cycles count in it), but a launch at the processor's low
    /// clock and one at its high clock are far apart in it (about 3 and over 4 on an M5 Max). Lengths
    /// in milliseconds compare only between runs at the same clock; the low one is the strict case.
    static func clock(of runs: [[String: Double]]) -> Double {
        let cpu = runs.map { $0["cpuTotalMs"] ?? 0 }.reduce(0, +)
        return cpu > 0 ? runs.map { $0["cyclesM"] ?? 0 }.reduce(0, +) / cpu : 0
    }

    /// Medians and the worst of `runs`, without the first `skip`: the first use after a start builds
    /// things once. Those are reported by themselves (`round1…`, `round2…`), not left out silently.
    static func summarise(_ runs: [[String: Double]], skip: Int = 2) -> [String: Double] {
        let r = runs.dropFirst(skip)
        func mean(_ k: String) -> Double { r.map { $0[k] ?? 0 }.reduce(0, +) / Double(max(r.count, 1)) }
        func worst(_ k: String) -> Double { r.map { $0[k] ?? 0 }.max() ?? 0 }
        func median(_ k: String) -> Double { let v = r.map { $0[k] ?? 0 }.sorted(); return v.isEmpty ? 0 : v[v.count / 2] }
        var summary: [String: Double] = ["medCpuFirstMs": median("cpuFirstMs"), "medCpuTotalMs": median("cpuTotalMs"), "medFirstFrameMs": median("firstFrameMs"), "medMaxGapMs": median("maxGapMs"), "medHitchMsPerS": median("hitchMsPerS"),
                "meanHitchMsPerS": mean("hitchMsPerS"), "meanMaxGapMs": mean("maxGapMs"), "worstMaxGapMs": worst("maxGapMs"),
                "meanFirstFrameMs": mean("firstFrameMs"), "meanSyncMs": mean("syncMs"),
                "medOverBudget": median("overBudget"), "meanOverBudget": mean("overBudget"), "worstOverBudget": worst("overBudget"),
                "medStallsOver8ms": median("stallsOver8ms"), "worstStallsOver8ms": worst("stallsOver8ms"), "worstStallMs": worst("longestStallMs"),
                "medStallsAfterFirst": median("stallsAfterFirstFrame"), "worstStallsAfterFirst": worst("stallsAfterFirstFrame"),
                "worstStallAfterFirstMs": worst("longestStallAfterFirstMs"), "worstFirstFrameMs": worst("firstFrameMs"),
                "medHitchAfterFirstMsPerS": median("hitchAfterFirstMsPerS"), "worstHitchAfterFirstMsPerS": worst("hitchAfterFirstMsPerS"),
                "medInstructionsM": median("instructionsM"), "medCyclesM": median("cyclesM"), "clock": Self.clock(of: Array(r)),
                "medToolbarDoneMs": median("toolbarDoneMs"), "worstToolbarDoneMs": worst("toolbarDoneMs"),
                "medLongestPieceMs": median("longestPieceMs"), "worstLongestPieceMs": worst("longestPieceMs"),
                "medLongestAfterWorkMs": median("longestAfterWorkMs"), "worstLongestAfterWorkMs": worst("longestAfterWorkMs"),
                "medWorkUntilMs": median("workUntilMs"), "worstWorkUntilMs": worst("workUntilMs"),
                "n": Double(r.count)]
        for (index, run) in runs.prefix(skip).enumerated() {
            for (key, name) in [("workUntilMs", "WorkUntilMs"), ("firstFrameMs", "FirstFrameMs"), ("stallsAfterFirstFrame", "Stalls"),
                                ("longestStallAfterFirstMs", "LongestStallMs"), ("hitchAfterFirstMsPerS", "HitchMsPerS"), ("windowCameOrWentMs", "WindowMs")] {
                if let value = run[key] { summary["round\(index + 1)\(name)"] = value }
            }
        }
        // Sheets: what the window server showed (only where it was watched).
        if r.contains(where: { $0["windowCameOrWentMs"] != nil }) {
            summary.merge([
                "medWindowCameOrWentMs": median("windowCameOrWentMs"), "worstWindowCameOrWentMs": worst("windowCameOrWentMs"),
                "medWindowChanges": median("windowChanges"), "medWindowChangesForMs": median("windowChangesForMs"),
                "worstWindowMaxGapMs": worst("windowMaxGapMs"),
            ]) { $1 }
        }
        return summary
    }

    /// The stall timer's fire times (it fires on the main run loop only).
    private nonisolated final class Fires: @unchecked Sendable {
        var times: [CFTimeInterval]
        init(_ start: CFTimeInterval) { times = [start] }
    }

    /// The Add Source sheet on Sources & Sync, opened and closed (the sheets' reference: m3 has no
    /// dates sheet).
    private func runSheet(model: AppModel, toggles: Int) async -> [String: Any] {
        model.inspectorShown = false
        model.destination = .sources
        await sleep(1.0)
        var opened: [[String: Double]] = []
        var closed: [[String: Double]] = []
        for _ in 0..<toggles {
            opened.append(await measure(watchWindows: true) { model.showAddSource() })
            closed.append(await measure(watchWindows: true) { model.sourceSheet = nil })
        }
        return ["addSourceOpen": Self.summarise(opened), "addSourceClose": Self.summarise(closed)]
    }

    /// The page's scroll view (the tallest document that doesn't fit), scrolled by real wheel
    /// events, 40 of 24 pt 8 ms apart, down and back up; on This Week and a course's Deadlines
    /// and Timeline.
    func runScroll(model: AppModel, view: NSView, courseId: String, toggles: Int) async -> [String: Any] {
        model.inspectorShown = false
        var result: [String: Any] = [:]
        let pages: [(String, @MainActor () -> Void)] = [
            ("thisWeek", { model.destination = .thisWeek }),
            ("deadlines", {
                model.destination = .course(courseId)
                model.ui(for: courseId).section = .deadlines
            }),
            ("timeline", {
                model.destination = .course(courseId)
                model.ui(for: courseId).section = .timeline
            }),
        ]
        for (name, show) in pages {
            show()
            await sleep(1.5)
            guard let scroll = Self.pageScrollView(in: view), let document = scroll.documentView else {
                result[name] = ["error": "no scroll view taller than the window"]
                continue
            }
            var down: [[String: Double]] = []
            var up: [[String: Double]] = []
            var travel: [Double] = []
            for _ in 0..<toggles {
                let top = scroll.contentView.bounds.origin.y
                down.append(await measure(for: 1.0) { Task { await Self.wheel(scroll, by: -24, times: 40) } })
                let bottom = scroll.contentView.bounds.origin.y
                up.append(await measure(for: 1.0) { Task { await Self.wheel(scroll, by: 24, times: 40) } })
                travel.append(Double(abs(bottom - top)))
            }
            result[name] = [
                "documentHeight": Double(document.frame.height), "visibleHeight": Double(scroll.contentView.bounds.height),
                // How far each pass scrolled (0 would mean the events didn't scroll it).
                "minTravelPt": travel.min() ?? 0,
                "down": Self.summarise(down), "up": Self.summarise(up),
            ]
        }
        return result
    }

    /// The scroll view with the tallest document that doesn't fit in it (the page's).
    static func pageScrollView(in root: NSView) -> NSScrollView? {
        var best: NSScrollView?
        var tallest: CGFloat = 0
        var stack = [root]
        while let view = stack.popLast() {
            if let scroll = view as? NSScrollView, let document = scroll.documentView,
               document.frame.height > scroll.contentView.bounds.height + 40, document.frame.height > tallest {
                best = scroll
                tallest = document.frame.height
            }
            stack.append(contentsOf: view.subviews)
        }
        return best
    }

    /// `times` wheel events of `delta` points (precise, as a mouse wheel's) to `scroll`, 8 ms apart.
    static func wheel(_ scroll: NSScrollView, by delta: Int32, times: Int) async {
        for _ in 0..<times {
            if let event = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: delta, wheel2: 0, wheel3: 0)
                .flatMap({ NSEvent(cgEvent: $0) }) {
                scroll.scrollWheel(with: event)
            }
            try? await Task.sleep(for: .milliseconds(8))
        }
    }

    /// The window open and in front for 30 s, then the app hidden for 30 s: CPU and run-loop
    /// wake-ups while nothing happens (both ~0 unless something repeats).
    private func runIdle(model: AppModel) async -> [String: Any] {
        model.inspectorShown = false
        await sleep(2.0)
        let front = await idle(seconds: 30)
        NSApp.hide(nil)
        await sleep(1.0)
        let hidden = await idle(seconds: 30)
        NSApp.unhide(nil)
        return ["front": front, "hidden": hidden]
    }

    /// Whether the idle mode counts body passes now (`bodyRan`), and the counts by view.
    private static var countsBodies = false
    private static var bodyPasses: [String: Int] = [:]

    /// Called from the bodies of the shell's main views; counts only while the idle mode measures,
    /// and notes when it ran while a trace is on (`traceStart`).
    static func bodyRan(_ view: String) -> Bool {
        if countsBodies { bodyPasses[view, default: 0] += 1 }
        if let traceStart { trace.append("\(view) \(Int(((CACurrentMediaTime() - traceStart) * 1000).rounded()))") }
        return true
    }

    /// A trace: which bodies ran when (ms after `traceStart`), and the last measure's stalls
    /// (start+length, ms after the change); Save and Sync Now report one per round.
    static var traceStart: CFTimeInterval?
    static var trace: [String] = []
    static var lastStalls: [String] = []

    func idle(seconds: Double) async -> [String: Any] {
        nonisolated final class Count: @unchecked Sendable { var value = 0 }  // main run loop only
        let wakeups = Count()
        let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.afterWaiting.rawValue, true, 0) { _, _ in
            wakeups.value += 1
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        Self.bodyPasses = [:]
        Self.countsBodies = true
        let start = CACurrentMediaTime()
        let main0 = Self.threadCPUms()
        let process0 = Self.processCPUms()
        await sleep(seconds)
        let elapsed = CACurrentMediaTime() - start
        let main = Self.threadCPUms() - main0
        let process = Self.processCPUms() - process0
        CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes)
        Self.countsBodies = false
        return [
            "bodyPasses": Self.bodyPasses,
            "seconds": elapsed,
            "mainCpuMsPerS": main / elapsed,
            "processCpuPercent": process / elapsed / 10,
            "mainWakeupsPerS": Double(wakeups.value) / elapsed,
        ]
    }

    /// The whole process's CPU time (user and system, every thread) in ms.
    private static func processCPUms() -> Double {
        var usage = rusage()
        getrusage(RUSAGE_SELF, &usage)
        let seconds = Double(usage.ru_utime.tv_sec) + Double(usage.ru_stime.tv_sec)
        let micros = Double(usage.ru_utime.tv_usec) + Double(usage.ru_stime.tv_usec)
        return seconds * 1000 + micros / 1000
    }

    private static func name(_ d: Destination) -> String {
        switch d { case .thisWeek: "thisWeek"; case .deadlines: "deadlines"; case .course: "course"; case .sources: "sources"; case .connect: "connect" }
    }
}

// MARK: - Capsule mode

extension PerfProbe {
    /// One display frame: its timestamp, when it was read, where the capsule was (its layer's
    /// presentation y), whether that read shows committed state, and the destination at that
    /// moment (a change there is a page switch's first frame).
    fileprivate struct CapsuleSample {
        let frame: CFTimeInterval
        let read: CFTimeInterval
        var y: Double
        let committed: Bool
        let destination: Destination
    }

    /// When the capsule mode last posted an input event (the rapid-key and hold rules count from it).
    private static var lastPostedAt: CFTimeInterval = 0

    /// One measured change: an optional unmeasured reset first, then the input.
    private struct CapsuleStep {
        let name: String
        var reset: Destination?
        /// A held key or a drag: the capsule glides before the page (a preview).
        var previews = false
        let input: () async -> Void
    }

    private func runCapsule(model: AppModel, view: NSView) async -> [String: Any] {
        guard let window = view.window else { return ["error": "no window"] }
        model.inspectorShown = false
        model.destination = .thisWeek
        await sleep(1.0)
        NotificationCenter.default.post(name: Self.focusSidebar, object: nil)
        await sleep(0.5)
        guard let host = Self.capsuleHost, let capsule = host.capsuleLayer else { return ["error": "no capsule host"] }
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        await sleep(0.3)
        let activeAtStart = NSApp.isActive
        // Where the capsule and its glass (the first sublayer) are: the glass must fill the capsule.
        let geometry = [capsule.frame, capsule.sublayers?.first?.frame ?? .zero].map {
            [$0.minX, $0.minY, $0.width, $0.height].map { Double($0) }
        }
        // The row height gives the student's Sidebar icon size; the layout gives every row's frame.
        let height = capsule.bounds.height
        let size: SidebarMetrics.Size = height < 28 ? .small : height > 36 ? .large : .medium
        let layout = SidebarLayout(outline: model.sidebarOutline(l10n: model.l10n), metrics: SidebarMetrics(size))
        let courses = model.visibleCourses.map { Destination.course($0.course.id) }
        guard courses.count >= 3 else { return ["error": "needs 3 courses"] }
        let (c1, c2, c3) = (courses[0], courses[1], courses[2])
        func point(_ destination: Destination) -> NSPoint {
            let frame = layout.frame(of: destination) ?? SidebarLayout.Frame(top: 0, height: 0)
            return host.convert(NSPoint(x: host.bounds.midX, y: frame.top + frame.height / 2), to: nil)
        }
        func click(_ destination: Destination, pressMs: Double) async {
            Self.post(mouse: .mouseMoved, at: point(destination), window: window)
            Self.post(mouse: .leftMouseDown, at: point(destination), window: window)
            if pressMs > 0 { await sleep(pressMs / 1000) }
            Self.post(mouse: .leftMouseUp, at: point(destination), window: window)
        }
        func arrow(down: Bool, pause: Double = 0) async {
            Self.post(arrowDown: down, phase: .keyDown, window: window)
            Self.post(arrowDown: down, phase: .keyUp, window: window)
            if pause > 0 { await sleep(pause) }
        }
        let steps: [CapsuleStep] = [
            CapsuleStep(name: "click thisWeek>c1 0ms") { await click(c1, pressMs: 0) },
            CapsuleStep(name: "click c1>c2 50ms") { await click(c2, pressMs: 50) },
            CapsuleStep(name: "click c2>c3 0ms") { await click(c3, pressMs: 0) },
            CapsuleStep(name: "click c3>sources 50ms") { await click(.sources, pressMs: 50) },
            CapsuleStep(name: "click sources>connect 0ms") { await click(.connect, pressMs: 0) },
            CapsuleStep(name: "click connect>thisWeek 50ms") { await click(.thisWeek, pressMs: 50) },
        ] + (0..<5).map { i in CapsuleStep(name: "down \(i + 1)") { await arrow(down: true) } }
            + (0..<5).map { i in CapsuleStep(name: "up \(i + 1)") { await arrow(down: false) } }
            + [("2", 19), ("3", 20), ("1", 18), ("2", 19)].map { key, code in
                CapsuleStep(name: "cmd\(key)") { Self.post(command: key, keyCode: code, window: window) }
            }
            + [
                CapsuleStep(name: "showSource", reset: .thisWeek) {
                    if let failing = model.failingSources.first { model.showSource(failing.id) }
                },
                CapsuleStep(name: "held down", reset: .thisWeek, previews: true) {
                    Self.post(arrowDown: true, phase: .keyDown, window: window)
                    await self.sleep(NSEvent.keyRepeatDelay)
                    for i in 0..<4 {
                        if i > 0 { await self.sleep(NSEvent.keyRepeatInterval) }
                        Self.post(arrowDown: true, phase: .keyDown, repeating: true, window: window)
                    }
                    await self.sleep(NSEvent.keyRepeatInterval)
                    Self.post(arrowDown: true, phase: .keyUp, window: window)
                },
                CapsuleStep(name: "rapid down x3", reset: .thisWeek) {
                    for _ in 0..<3 { await arrow(down: true, pause: 0.04) }
                },
                CapsuleStep(name: "drag c1>c3", reset: .thisWeek, previews: true) {
                    let (from, to) = (point(c1), point(c3))
                    Self.post(mouse: .mouseMoved, at: from, window: window)
                    Self.post(mouse: .leftMouseDown, at: from, window: window)
                    for i in 1...12 {
                        await self.sleep(0.025)
                        let f = Double(i) / 12
                        Self.post(mouse: .leftMouseDragged, at: NSPoint(x: from.x, y: from.y + (to.y - from.y) * f), window: window)
                    }
                    await self.sleep(0.05)
                    Self.post(mouse: .leftMouseUp, at: to, window: window)
                },
                CapsuleStep(name: "type s") { Self.post(character: "s", keyCode: 1, window: window) },
            ]

        trackedModel = model
        var results: [[String: Any]] = []
        for step in steps {
            guard onMockData() else { break }  // its input goes to a window over the student's data
            if let reset = step.reset, model.destination != reset {
                model.destination = reset
                await sleep(0.7)
            }
            let before = model.destination
            capsuleSamples = []
            let start = CACurrentMediaTime()
            Self.lastPostedAt = start
            await step.input()
            let lastEvent = Self.lastPostedAt
            await sleep(0.7)
            let samples = capsuleSamples ?? []
            capsuleSamples = nil
            var result = Self.analyseCapsule(
                samples, start: start, lastEvent: lastEvent, before: before,
                interval: interval, rowHeight: Double(layout.metrics.rowHeight), previews: step.previews
            )
            result["name"] = step.name
            result["end"] = Self.name(model.destination)
            if step.name == "rapid down x3" {
                let ok = model.destination == c3 && (result["pageSwitches"] as? Int ?? 0) <= 2
                    && (result["lastSwitchAfterLastEventMs"] as? Double ?? 0) <= 300
                result["noQueue"] = ok
            }
            if step.name == "held down" { result["noQueue"] = (result["pageSwitches"] as? Int) == 2 }
            results.append(result)
        }
        trackedModel = nil
        let judged = results.filter { $0["judged"] as? Bool == true }
        let passed = judged.filter { $0["pass"] as? Bool == true }
        let passedPerTime = judged.filter { $0["passPerTime"] as? Bool == true }
        let queues = results.compactMap { $0["noQueue"] as? Bool }
        return [
            "changes": results,
            "judged": judged.count,
            "passed": passed.count,
            "passedPerTime": passedPerTime.count,
            "failedPerTime": judged.filter { $0["passPerTime"] as? Bool != true }.compactMap { $0["name"] as? String },
            "failed": judged.filter { $0["pass"] as? Bool != true }.compactMap { $0["name"] as? String },
            "noQueue": queues.allSatisfy { $0 },
            "sidebarSize": "\(size)",
            // Clicks in an inactive app only activate it (macOS may refuse the probe's activation
            // while someone uses another app); keys still reach the key window.
            "appActiveAtStart": activeAtStart,
            "capsuleFrame": geometry[0],
            "glassFrame": geometry[1],
            "sidebarWidth": Double(host.bounds.width),
        ]
    }

    /// The capsule check for one change that moves at least a row: it slides (18 distinct positions
    /// at 120 Hz, 10 at 60 Hz), starts at least a frame after the page's first frame and within
    /// 250 ms of the input, and moves smoothly: no main-thread gap over 1.5 frames, no step over
    /// 1.5× (1.7× at 60 Hz) the median of its ±3 neighbours, the largest step within 1.15× of the
    /// ideal spring's for the same travel. `passPerTime` judges the steps per unit of time instead
    /// (what the render server shows while the main thread is busy).
    private static func analyseCapsule(
        _ samples: [CapsuleSample], start: CFTimeInterval, lastEvent: CFTimeInterval, before: Destination,
        interval: Double, rowHeight: Double, previews: Bool
    ) -> [String: Any] {
        guard samples.count > 2 else { return ["error": "no frames", "judged": false] }
        let is120 = interval < 1.0 / 90
        var samples = samples
        var uncommitted = 0
        for i in samples.indices.dropFirst().dropLast() where !samples[i].committed {
            // A slide that starts from rest hasn't moved on screen in its first frame; a retarget
            // of a moving capsule is halfway between its neighbours.
            let atRest = i < 2 || abs(samples[i - 1].y - samples[i - 2].y) < 0.25
            samples[i].y = atRest ? samples[i - 1].y : (samples[i - 1].y + samples[i + 1].y) / 2
            uncommitted += 1
        }
        var result: [String: Any] = ["frames": samples.count, "uncommittedReads": uncommitted]
        // Page switches: frames whose destination differs from the frame before.
        var pageFrames: [Int] = []
        for (i, sample) in samples.enumerated() where sample.destination != (i == 0 ? before : samples[i - 1].destination) {
            pageFrames.append(i)
        }
        result["pageSwitches"] = pageFrames.count
        if let first = pageFrames.first { result["firstPageFrameMs"] = ((samples[first].read - start) * 1000).rounded() }
        if let last = pageFrames.last { result["lastSwitchAfterLastEventMs"] = ((samples[last].read - lastEvent) * 1000).rounded() }
        // Motion.
        var steps: [(index: Int, size: Double)] = []
        for i in 1..<samples.count {
            let size = abs(samples[i].y - samples[i - 1].y)
            if size >= 0.25 { steps.append((i, size)) }
        }
        var distinct = [samples[0].y]
        for sample in samples where abs(sample.y - (distinct.last ?? sample.y)) > 0.25 { distinct.append(sample.y) }
        let path = steps.map(\.size).reduce(0, +)
        result["distinct"] = distinct.count
        result["rows"] = (path / rowHeight * 10).rounded() / 10
        guard let firstMove = steps.first?.index, let lastMove = steps.last?.index, path >= rowHeight * 0.9 else {
            result["judged"] = false
            return result
        }
        result["judged"] = true
        // The capsule is visibly somewhere new at `firstMove`; it started in the frame before.
        let firstMoveMs = (samples[firstMove].read - start) * 1000
        result["firstMoveMs"] = firstMoveMs.rounded()
        let framesAfterPage = pageFrames.first.map { firstMove - 1 - $0 }
        result["framesAfterPageFrame"] = framesAfterPage ?? -1
        var maxGap = 0.0
        for i in max(firstMove, 1)...lastMove { maxGap = max(maxGap, samples[i].frame - samples[i - 1].frame) }
        result["maxGapFrames"] = (maxGap / interval * 100).rounded() / 100
        let sizes = steps.map(\.size)
        var maxLocal = 0.0
        for j in sizes.indices {
            let neighbours = (max(0, j - 3)...min(sizes.count - 1, j + 3)).filter { $0 != j }.map { sizes[$0] }
            if let median = median(neighbours), median > 0 { maxLocal = max(maxLocal, sizes[j] / median) }
        }
        result["maxLocalRatio"] = (maxLocal * 100).rounded() / 100
        let overMedian = (sizes.max() ?? 0) / (median(sizes) ?? 1)
        let ideal = idealStepRatio(travel: path, interval: interval)
        result["maxOverMedian"] = (overMedian * 100).rounded() / 100
        result["idealMaxOverMedian"] = (ideal * 100).rounded() / 100
        let moves = distinct.count >= (is120 ? 18 : 10)
        let ordered = (framesAfterPage.map { $0 >= 1 } ?? true) && firstMoveMs <= (previews ? 250 + (lastEvent - start) * 1000 : 250)
        let smooth = maxGap <= interval * 1.5 && maxLocal <= (is120 ? 1.5 : 1.7) && overMedian <= ideal * 1.15
        // The slide itself runs in the render server, which keeps drawing it while the main thread
        // is busy: the main-thread reads above see such a gap as one large step. Per unit of time
        // the steps show what the screen shows (a main-thread gap stays visible in maxGapFrames).
        let rates = steps.map { step in
            step.size * interval / max(samples[step.index].read - samples[step.index - 1].read, interval * 0.5)
        }
        var maxLocalRate = 0.0
        for j in rates.indices {
            let neighbours = (max(0, j - 3)...min(rates.count - 1, j + 3)).filter { $0 != j }.map { rates[$0] }
            if let median = median(neighbours), median > 0 { maxLocalRate = max(maxLocalRate, rates[j] / median) }
        }
        let rateOverMedian = (rates.max() ?? 0) / (median(rates) ?? 1)
        result["maxLocalRateRatio"] = (maxLocalRate * 100).rounded() / 100
        result["rateMaxOverMedian"] = (rateOverMedian * 100).rounded() / 100
        let smoothOnScreen = maxLocalRate <= (is120 ? 1.5 : 1.7) && rateOverMedian <= ideal * 1.15
        result["moves"] = moves
        result["ordered"] = ordered
        result["smooth"] = smooth
        result["smoothPerTime"] = smoothOnScreen
        result["pass"] = moves && ordered && smooth
        result["passPerTime"] = moves && ordered && smoothOnScreen
        return result
    }

    private static func median(_ values: [Double]) -> Double? {
        guard !values.isEmpty else { return nil }
        let sorted = values.sorted()
        return sorted.count % 2 == 1 ? sorted[sorted.count / 2] : (sorted[sorted.count / 2 - 1] + sorted[sorted.count / 2]) / 2
    }

    /// Largest step ÷ median step (steps ≥ 0.25 pt) of the ideal spring (`motion.quick`, the
    /// capsule's) over `travel` points, sampled once per display frame: the reference for "smooth".
    private static func idealStepRatio(travel: Double, interval: Double, spring: PLMotion.Spring = PLMotion.quickSpring) -> Double {
        let (duration, bounce) = (spring.duration, spring.bounce)
        let stiffness = pow(2 * Double.pi / duration, 2)
        let damping = 4 * Double.pi * (1 - bounce) / duration
        let w0 = stiffness.squareRoot(), zeta = damping / (2 * w0), wd = w0 * (1 - zeta * zeta).squareRoot()
        func remaining(_ t: Double) -> Double {
            // Bounce 0 (`motion.section`) is critically damped.
            guard zeta < 1 else { return exp(-w0 * t) * (1 + w0 * t) }
            return exp(-zeta * w0 * t) * (cos(wd * t) + zeta * w0 / wd * sin(wd * t))
        }
        var steps: [Double] = []
        var previous = travel
        var t = interval
        while t < 1.5 {
            let y = travel * remaining(t)
            if abs(y - previous) >= 0.25 { steps.append(abs(y - previous)) }
            previous = y
            t += interval
        }
        return (steps.max() ?? 1) / (median(steps) ?? 1)
    }

    // Real input events through the app's event queue (what a mouse or keyboard sends).

    private static func post(mouse type: NSEvent.EventType, at point: NSPoint, window: NSWindow) {
        guard let event = NSEvent.mouseEvent(
            with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1,
            pressure: type == .leftMouseDown || type == .leftMouseDragged ? 1 : 0
        ) else { return }
        NSApp.postEvent(event, atStart: false)
        lastPostedAt = CACurrentMediaTime()
    }

    private static func post(arrowDown down: Bool, phase: NSEvent.EventType, repeating: Bool = false, window: NSWindow) {
        let key = String(UnicodeScalar(down ? 0xF701 : 0xF700) ?? " ")
        post(key: key, keyCode: down ? 125 : 126, modifiers: [.numericPad, .function], phase: phase, repeating: repeating, window: window)
    }

    private static func post(command key: String, keyCode: UInt16, window: NSWindow) {
        post(key: key, keyCode: keyCode, modifiers: [.command], phase: .keyDown, window: window)
        post(key: key, keyCode: keyCode, modifiers: [.command], phase: .keyUp, window: window)
    }

    private static func post(character key: String, keyCode: UInt16, window: NSWindow) {
        post(key: key, keyCode: keyCode, modifiers: [], phase: .keyDown, window: window)
        post(key: key, keyCode: keyCode, modifiers: [], phase: .keyUp, window: window)
    }

    private static func post(
        key: String, keyCode: UInt16, modifiers: NSEvent.ModifierFlags, phase: NSEvent.EventType,
        repeating: Bool = false, window: NSWindow
    ) {
        guard let event = NSEvent.keyEvent(
            with: phase, location: .zero, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, characters: key, charactersIgnoringModifiers: key,
            isARepeat: repeating, keyCode: keyCode
        ) else { return }
        NSApp.postEvent(event, atStart: false)
        lastPostedAt = CACurrentMediaTime()
    }
}

// MARK: - Segment mode

extension PerfProbe {
    /// One display frame: its timestamp, when it was read, where the thumb was (its layer's
    /// presentation x), whether that read shows committed state, which control it was (a
    /// cross-link builds a new one) and the course's section at that moment.
    fileprivate struct SegmentSample {
        let frame: CFTimeInterval
        let read: CFTimeInterval
        let x: Double
        let committed: Bool
        let control: ObjectIdentifier
        let section: CourseSection?
    }

    /// How a change should move the thumb.
    private enum SegmentMotion {
        /// One slide from rest: every read must lie on the ideal `motion.section` spring.
        case slide
        /// A slide retargeted mid-way in the same direction: it must never step back.
        case retarget
        /// Following the pointer: no step out of line with its neighbours.
        case follow
        /// Nothing may move (a second cross-link).
        case still
    }

    /// One measured change: an unmeasured reset to a section first, then the input.
    private struct SegmentStep {
        let name: String
        var reset: CourseSection?
        var motion = SegmentMotion.slide
        /// A pointer change: the selection may change only after the (first) mouse-up.
        var pointer = false
        /// A change from the model (the slide is added in the SwiftUI update that also builds the
        /// new section, so it starts with that update's commit, not in the next frame).
        var programmatic = false
        let input: () async -> Void
    }

    private func runSegment(model: AppModel, view: NSView, courseId: String, clicks: Int) async -> [String: Any] {
        guard let window = view.window else { return ["error": "no window"] }
        let ui = model.ui(for: courseId)
        model.inspectorShown = false
        ui.section = .week
        model.destination = .course(courseId)
        await sleep(1.5)
        guard let first = Self.segmentedControl, first.window != nil else { return ["error": "no glass section picker"] }
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        await sleep(0.3)
        let activeAtStart = NSApp.isActive
        /// The control on screen now (a cross-link replaces it).
        func control() -> GlassSegmentedControl? { Self.segmentedControl }
        func point(_ segment: Int) -> NSPoint { control()?.segmentCenter(segment) ?? .zero }
        /// When the step's first mouse-up was posted (the selection may change from then).
        var upPostedAt: CFTimeInterval = 0
        func postUp(at point: NSPoint) {
            if upPostedAt == 0 { upPostedAt = CACurrentMediaTime() }
            Self.post(mouse: .leftMouseUp, at: point, window: window)
        }
        func click(_ segment: Int, pressMs: Double) async {
            Self.post(mouse: .mouseMoved, at: point(segment), window: window)
            Self.post(mouse: .leftMouseDown, at: point(segment), window: window)
            if pressMs > 0 {
                await sleep(pressMs / 1000)
            } else {
                // A trackpad tap: the up follows in the next run-loop turn.
                await Task.yield()
            }
            postUp(at: point(segment))
        }
        func key(_ character: String, code: UInt16) {
            let modifiers: NSEvent.ModifierFlags = character == " " ? [] : [.numericPad, .function]
            Self.post(key: character, keyCode: code, modifiers: modifiers, phase: .keyDown, window: window)
            Self.post(key: character, keyCode: code, modifiers: modifiers, phase: .keyUp, window: window)
        }
        let rightArrow = String(UnicodeScalar(0xF703) ?? " ")
        let env = ProcessInfo.processInfo.environment
        let presses: [Double] = env["PAGELAMP_PERF_PRESS"].flatMap { Double($0) }.map { [$0] } ?? [50, 0]
        let order = [1, 2, 0]
        var steps: [SegmentStep] = []
        for press in presses {
            steps += (0..<clicks).map { i in
                SegmentStep(name: "click \(order[(i + 2) % 3])>\(order[i % 3]) \(Int(press))ms", pointer: true) {
                    await click(order[i % 3], pressMs: press)
                }
            }
        }
        steps += [
            SegmentStep(name: "down+up one pass 0>1", reset: .week, pointer: true) {
                Self.post(mouse: .leftMouseDown, at: point(1), window: window)
                postUp(at: point(1))
            },
            SegmentStep(name: "hold 400ms 0>2", reset: .week, pointer: true) {
                await click(2, pressMs: 400)
            },
            SegmentStep(name: "drag 0>2", reset: .week, motion: .follow, pointer: true) {
                let (from, to) = (point(0), point(2))
                Self.post(mouse: .mouseMoved, at: from, window: window)
                Self.post(mouse: .leftMouseDown, at: from, window: window)
                for i in 1...12 {
                    await self.sleep(0.025)
                    Self.post(mouse: .leftMouseDragged, at: NSPoint(x: from.x + (to.x - from.x) * Double(i) / 12, y: from.y), window: window)
                }
                await self.sleep(0.05)
                postUp(at: to)
            },
            SegmentStep(name: "focus, right, space 0>1", reset: .week) {
                if let control = control() { window.makeFirstResponder(control) }
                key(rightArrow, code: 124)
                await self.sleep(0.1)
                key(" ", code: 49)
            },
            SegmentStep(name: "accessibility press 1>2", reset: .deadlines) {
                window.makeFirstResponder(nil)
                _ = control()?.elements[2].accessibilityPerformPress()
            },
            SegmentStep(name: "model 2>0", reset: .timeline, programmatic: true) { ui.section = .week },
            SegmentStep(name: "current week 1>0", reset: .deadlines, programmatic: true) { model.showCurrentWeek() },
            SegmentStep(name: "retarget 0>1>2", reset: .week, motion: .retarget, pointer: true) {
                await click(1, pressMs: 0)
                await self.sleep(0.08)
                await click(2, pressMs: 0)
            },
            // The picker has shown This Week (pickerSection); This Week then opens the course at
            // Deadlines: the new page's thumb slides from This Week once.
            SegmentStep(name: "cross-link 0>1", reset: .week, programmatic: true) {
                model.destination = .thisWeek
                await self.sleep(0.7)
                ThisWeekNavigation.open(courseId: courseId, section: .deadlines, model: model)
            },
            SegmentStep(name: "second cross-link 1>1", motion: .still) {
                model.destination = .thisWeek
                await self.sleep(0.7)
                ThisWeekNavigation.open(courseId: courseId, section: .deadlines, model: model)
            },
        ]

        trackedModel = model
        var results: [[String: Any]] = []
        for step in steps {
            guard onMockData() else { break }  // its input goes to a window over the student's data
            if let reset = step.reset, ui.section != reset || model.destination != .course(courseId) {
                model.destination = .course(courseId)
                ui.section = reset
                await sleep(0.7)
            }
            let before = ui.section
            // Where the thumb stands before the input (the first read may come only after the
            // section build, already on its way).
            let startX = control().map { Double($0.segmentLayout.thumbFrame(CourseSection.allCases.firstIndex(of: before) ?? 0).minX) }
            let slidesBefore = control()?.lastSlideTime ?? 0
            let controlBefore = control().map(ObjectIdentifier.init)
            upPostedAt = 0
            segmentSamples = []
            let start = CACurrentMediaTime()
            await step.input()
            await sleep(0.7)
            var samples = segmentSamples ?? []
            segmentSamples = nil
            if let startX, let first = samples.first {
                samples.insert(SegmentSample(frame: start, read: start, x: startX, committed: true, control: first.control, section: before), at: 0)
            }
            // The input was handled when its slide was added (a new control: in its first frame).
            let latest = control()
            let handledAt = latest.flatMap { control in
                control.lastSlideTime > slidesBefore || ObjectIdentifier(control) != controlBefore ? control.lastSlideTime : nil
            }
            var result = Self.analyseSegment(
                samples, start: start, handledAt: handledAt, interval: interval, motion: step.motion, programmatic: step.programmatic
            )
            result["name"] = step.name
            result["end"] = ui.section.rawValue
            if env["PAGELAMP_PERF_TRACE"] != nil {
                // Every read: ms after the input, x, committed.
                result["trace"] = samples.map { [(($0.read - start) * 10000).rounded() / 10, ($0.x * 100).rounded() / 100, $0.committed ? 1 : 0] }
            }
            if step.pointer {
                // The selection changes on mouse-up only (never while the press is down).
                let changed = samples.first { $0.section != nil && $0.section != before }
                result["selectionAtMouseUpOnly"] = changed.map { $0.read >= upPostedAt } ?? (ui.section != before)
            }
            results.append(result)
        }
        trackedModel = nil
        return [
            "changes": results,
            "judged": results.count,
            "passed": results.filter { $0["pass"] as? Bool == true && $0["selectionAtMouseUpOnly"] as? Bool != false }.count,
            "failed": results.filter { $0["pass"] as? Bool != true || $0["selectionAtMouseUpOnly"] as? Bool == false }
                .compactMap { $0["name"] as? String },
            // Changes that should slide but jumped or stood still.
            "skipped": results.filter { $0["expectsSlide"] as? Bool == true && ($0["distinct"] as? Int ?? 0) <= 3 }.count,
            "appActiveAtStart": activeAtStart,
            "presses": presses,
        ]
    }

    /// The thumb check for one change (x per display frame of the latest control). Every change
    /// but a `.still` one slides (18 distinct positions at 120 Hz, 10 at 60 Hz; a retarget 14 / 8,
    /// as its window holds two section builds, when the main thread takes no reads) and starts
    /// promptly: a single slide's fitted spring starts at most one frame after the input was handled
    /// (`springLagMs`), a change from the model with the commit of the update that carried it (its
    /// spring has started by the first frame the main thread serves after it, + 1 frame:
    /// `startsWithUpdate`), a retarget or a drag is visibly moving at most one frame after the
    /// input was handled (`firstMoveFrames`). Smoothness, judged per unit of time because the render
    /// server keeps drawing while the section builds: a single slide's reads all lie within 1 pt of
    /// the ideal `motion.section` spring (its start time fitted); a retarget never steps back; a
    /// drag has no step (per unit of time) over 1.5× (1.7× at 60 Hz) the median of its ±3
    /// neighbours. The capsule mode's largest-step ratio (`rateMaxOverMedian`) and the main-thread
    /// gaps while it moves (`mainMaxGapMs`) are reported, not judged: main-thread reads are uneven
    /// (the ideal spring sampled at the same read times fails that ratio just as often).
    ///
    /// Reads are taken as they are: one that may predate its slide's commit (`committed` false: a
    /// late display-link tick can look like one) is left out of the spring fit but never rewritten,
    /// and the fit drops a first displaced read that comes before the spring it fits best without it
    /// (a read during the commit of a new page's first frame).
    private static func analyseSegment(
        _ all: [SegmentSample], start: CFTimeInterval, handledAt: CFTimeInterval?, interval: Double, motion: SegmentMotion,
        programmatic: Bool
    ) -> [String: Any] {
        let expectsSlide = motion != .still
        var result: [String: Any] = ["expectsSlide": expectsSlide]
        // The first sample is where the thumb stood before the input (`runSegment`): a new control
        // (a cross-link) starts there too.
        guard let latest = all.last?.control else {
            result["error"] = "no frames"
            result["pass"] = false
            return result
        }
        let samples = all.enumerated().filter { $0.offset == 0 || $0.element.control == latest }.map(\.element)
        guard samples.count > 2 else {
            result["error"] = "no frames"
            result["pass"] = false
            return result
        }
        let is120 = interval < 1.0 / 90
        // The spring fit uses the reads as taken, less the ones that may predate their slide's commit.
        let reads = samples.filter(\.committed)
        result["frames"] = samples.count
        result["uncommittedReads"] = samples.dropFirst().filter { !$0.committed }.count
        var steps: [(index: Int, size: Double)] = []
        for i in 1..<samples.count {
            let size = samples[i].x - samples[i - 1].x
            if abs(size) >= 0.25 { steps.append((i, size)) }
        }
        var distinct = [samples[0].x]
        for sample in samples where abs(sample.x - (distinct.last ?? sample.x)) > 0.25 { distinct.append(sample.x) }
        let (x0, x1) = (samples[0].x, samples[samples.count - 1].x)
        result["distinct"] = distinct.count
        result["travel"] = ((x1 - x0) * 10).rounded() / 10
        guard let firstMove = steps.first?.index, let lastMove = steps.last?.index else {
            result["slides"] = false
            result["pass"] = !expectsSlide
            return result
        }
        let slides = distinct.count >= (motion == .retarget ? (is120 ? 14 : 8) : (is120 ? 18 : 10))
        result["slides"] = slides
        result["firstMoveMs"] = ((samples[firstMove].read - start) * 1000).rounded()
        var firstMoveFrames: Int?
        var mainFreeAt: CFTimeInterval?
        if let handledAt, let handled = samples.firstIndex(where: { $0.read >= handledAt }) {
            firstMoveFrames = max(firstMove - handled, 0)
            mainFreeAt = samples[handled].read
            result["handledMs"] = ((handledAt - start) * 1000).rounded()
            result["mainFreeMs"] = ((samples[handled].read - start) * 1000).rounded()
        }
        result["firstMoveFrames"] = firstMoveFrames ?? -1
        var maxGap = 0.0
        // Between real reads (the first sample is the start position, not a frame).
        for i in max(firstMove, 2)...max(lastMove, 2) where i < samples.count {
            maxGap = max(maxGap, samples[i].frame - samples[i - 1].frame)
        }
        result["mainMaxGapMs"] = (maxGap * 10000).rounded() / 10
        let sizes = steps.map { abs($0.size) }
        let rates = steps.map { step in
            abs(step.size) * interval / max(samples[step.index].read - samples[step.index - 1].read, interval * 0.5)
        }
        var maxLocalRate = 0.0
        for j in rates.indices {
            let neighbours = (max(0, j - 3)...min(rates.count - 1, j + 3)).filter { $0 != j }.map { rates[$0] }
            if let median = median(neighbours), median > 0 { maxLocalRate = max(maxLocalRate, rates[j] / median) }
        }
        let ideal = idealStepRatio(travel: sizes.reduce(0, +), interval: interval, spring: PLMotion.sectionSpring)
        result["maxLocalRateRatio"] = (maxLocalRate * 100).rounded() / 100
        result["rateMaxOverMedian"] = ((rates.max() ?? 0) / (median(rates) ?? 1) * 100).rounded() / 100
        result["idealMaxOverMedian"] = (ideal * 100).rounded() / 100
        let smooth: Bool
        var prompt = (firstMoveFrames ?? 99) <= 1
        switch motion {
        case .slide:
            let fit = springFit(reads, from: x0, to: x1, spring: PLMotion.sectionSpring)
            result["springStartMs"] = ((fit.start - start) * 1000).rounded()
            result["springMaxErrorPt"] = (fit.maxError * 100).rounded() / 100
            if fit.droppedEarlyRead { result["droppedEarlyRead"] = true }
            smooth = fit.maxError <= 1
            if programmatic, let mainFreeAt {
                let withUpdate = fit.start <= mainFreeAt + interval
                result["startsWithUpdate"] = withUpdate
                prompt = withUpdate
            } else if let handledAt {
                // The spring the reads lie on starts within a frame of the input's handling: a 60 Hz
                // frame at most, so a 120 Hz display doesn't fail a one-frame scheduling hiccup.
                let lag = fit.start - handledAt
                result["springLagMs"] = (lag * 10000).rounded() / 10
                prompt = lag <= max(interval, 1.0 / 60)
            }
        case .retarget:
            let direction = (x1 - x0).sign
            let backward = steps.contains { $0.size.sign != direction }
            result["backward"] = backward
            smooth = !backward
        case .follow:
            smooth = maxLocalRate <= (is120 ? 1.5 : 1.7)
        case .still:
            smooth = false
        }
        result["passPerTime"] = smooth
        result["pass"] = expectsSlide && slides && prompt && smooth
        return result
    }

    /// The ideal spring from `x0` to `x1` that best fits the reads (its start searched in 0.5 ms
    /// steps), and the largest distance of any read from it. A render-server spring lies on it
    /// whatever the main thread did; a thumb stepped by the main thread doesn't. The first read off
    /// `x0` is dropped when the spring fitted without it starts after that read and fits better:
    /// the read was taken before the slide's commit (`droppedEarlyRead`).
    private static func springFit(
        _ samples: [SegmentSample], from x0: Double, to x1: Double, spring: PLMotion.Spring
    ) -> (start: CFTimeInterval, maxError: Double, droppedEarlyRead: Bool) {
        let fit = bestSpring(samples, from: x0, to: x1, spring: spring)
        guard let early = samples.firstIndex(where: { abs($0.x - x0) > 0.25 }) else { return (fit.start, fit.maxError, false) }
        var rest = samples
        rest.remove(at: early)
        let refit = bestSpring(rest, from: x0, to: x1, spring: spring)
        if refit.start > samples[early].read, refit.maxError < fit.maxError { return (refit.start, refit.maxError, true) }
        return (fit.start, fit.maxError, false)
    }

    private static func bestSpring(
        _ samples: [SegmentSample], from x0: Double, to x1: Double, spring: PLMotion.Spring
    ) -> (start: CFTimeInterval, maxError: Double) {
        let w0 = 2 * Double.pi / spring.duration
        let zeta = 1 - spring.bounce
        let wd = w0 * max(1 - zeta * zeta, 0).squareRoot()
        func x(at t: Double, from start: Double) -> Double {
            let tau = t - start
            guard tau > 0 else { return x0 }
            let remaining = zeta < 1
                ? exp(-zeta * w0 * tau) * (cos(wd * tau) + zeta * w0 / wd * sin(wd * tau))
                : exp(-w0 * tau) * (1 + w0 * tau)
            return x1 + (x0 - x1) * remaining
        }
        guard let first = samples.first?.read, let last = samples.last?.read else { return (0, .infinity) }
        var best = (start: first, maxError: Double.infinity)
        var start = first - 0.05
        while start < last {
            let error = samples.map { abs($0.x - x(at: $0.read, from: start)) }.max() ?? .infinity
            if error < best.maxError { best = (start, error) }
            start += 0.0005
        }
        return best
    }
}
