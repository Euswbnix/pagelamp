// AppModel over MockService: loading, the sync flow and the status capsule, navigation, the data
// mode and refresh on activation.

import AppKit
import Foundation
import Observation
import PageLampKit
import Testing

@testable import PageLampModel

@Suite("AppModel") @MainActor
struct AppModelTests {
    @Test("refresh loads the shell data and the This Week inputs")
    func refreshLoads() async {
        let (model, _) = makeModel(scenario: .demo)
        #expect(model.phase == .loading)
        await model.refresh()
        #expect(model.phase == .ready)
        #expect(model.courses.count == 4)
        // Hidden DEMO099 (also a past course) is not in the sidebar.
        #expect(model.visibleCourses.map { $0.course.code ?? "" } == ["DEMO101", "DEMO205", "DEMO310"])
        #expect(model.sources.map(\.id) == ["folder:demo-courses", "ical:demo-calendar", "canvas:canvas.demo.test"])
        #expect(model.studyPlan?.plan.items.count == 8)
        #expect(model.thisWeek.dueCount == 3)
        #expect(model.failingSources.isEmpty)
        #expect(model.footerStatus == .synced(TestClock.now.addingTimeInterval(-2 * 3600)))
        #expect(model.capsule == .hidden)
        #expect(model.sectionErrors.isEmpty)
        #expect(model.canSync)
    }

    @Test("a sync streams progress into the capsule, finishes, then hides")
    func syncFlow() async {
        let gate = SyncStepGate()
        let timers = ManualTimers()
        let (model, mock) = makeModel(scenario: .demo, gate: gate, timers: timers)
        await model.refresh()
        #expect(model.capsule == .hidden)

        let sync = Task { await model.syncAll() }
        // Held before the folder's first step: syncing 1 of 3.
        #expect(await gate.held() == SyncStepPosition(sourceId: "folder:demo-courses", step: 1))
        #expect(await until {
            if case .syncing(let syncing) = model.capsule { syncing.sourceIndex == 1 } else { false }
        })
        // Held before the feed's first step: syncing 2 of 3.
        await gate.advance(until: SyncStepPosition(sourceId: "ical:demo-calendar", step: 1))
        let sawProgress = await until {
            if case .syncing(let syncing) = model.capsule { syncing.sourceIndex == 2 } else { false }
        }
        #expect(sawProgress)
        #expect(model.isSyncing)
        #expect(model.footerStatus == .syncing)
        #expect(!model.canSync)
        if case .syncing(let syncing) = model.capsule {
            #expect(syncing.sourceCount == 3)
            #expect(syncing.sourceLabel != nil)
        }
        #expect(model.syncProgress?.sourceCount == 3)

        // A second request while syncing is ignored (the button is disabled anyway).
        await model.syncAll()
        #expect(await mock.callCount("sync") == 1)

        await gate.open()
        _ = await sync.value
        #expect(!model.isSyncing)
        #expect(model.syncProgress == nil)
        #expect(model.capsule == .finished(.init(problems: 0)))
        #expect(model.lastRun?.results.map(\.ok) == [true, true, true])
        // The folder source reported a warning along the way.
        #expect(model.lastRun?.result(for: "folder:demo-courses")?.warnings.count == 1)

        // "Sync finished" stays until its `finishedCapsule` timer fires, then the capsule leaves.
        await timers.waitForTimer(.seconds(4))
        #expect(model.capsule == .finished(.init(problems: 0)))
        await timers.fire(.seconds(4))
        #expect(await until { model.capsule == .hidden })
        model.hideResults()
        #expect(model.lastRun == nil)
    }

    @Test("Sync Now on one source shows it running from the click; the core's start changes nothing")
    func syncOneFromTheClick() async throws {
        let gate = SyncStepGate()
        let call = CallHold()
        let (model, _) = makeModel(scenario: .demo, gate: gate) { HeldSync(base: $0, hold: call) }
        await model.refresh()
        let source = try #require(model.sources.first { $0.id == "ical:demo-calendar" })
        let started = SyncProgress(starting: source.id, label: source.label)

        // The core has the call and has said nothing yet.
        await call.arm()
        let sync = Task { await model.syncSource(source.id) }
        await call.waitUntilHeld()
        #expect(model.isSyncing)
        // From the click: the source's block (no message yet) and the capsule's words.
        #expect(model.syncProgress == started)
        #expect(model.capsule == .syncing(.init(sourceIndex: 1, sourceCount: 1, sourceLabel: source.label)))
        let rows = model.sourceRows
        let row = try #require(rows.first { $0.source.id == source.id })
        let live = try #require(row.progress)
        #expect(live.message == nil && live.fraction == nil)
        #expect(row.status == .syncing(current: nil, total: nil))
        #expect(rows.filter { $0.progress != nil }.count == 1)

        // The core has said the source started (it is held before its first step): nothing moved.
        await call.release()
        #expect(await gate.held() == SyncStepPosition(sourceId: source.id, step: 1))
        for _ in 0 ..< 20 { await Task.yield() }
        #expect(model.syncProgress == started)

        // Its first step moves the bar.
        await gate.advance()
        #expect(await until { model.syncProgress?.current == 1 })
        #expect(model.syncProgress?.sourceIndex == 1)
        await gate.open()
        _ = await sync.value
        #expect(model.syncProgress == nil)
    }

    @Test("a sync's steps update the source's block, not the tint or the toolbar's inputs")
    func syncStepsStayNarrow() async throws {
        let gate = SyncStepGate()
        let (model, _) = makeModel(scenario: .demo, gate: gate)
        await model.refresh()
        let source = try #require(model.sources.first { $0.id == "ical:demo-calendar" })
        model.destination = .sources
        final class Changes: @unchecked Sendable { var count = 0 }  // main actor only
        let tintChanges = Changes()
        // What the page and the toolbar ask for their tint.
        withObservationTracking {
            _ = model.showsCapsuleFix
            _ = model.primaryActionWinner(for: model.sourcesPrimaryCandidates)
        } onChange: {
            tintChanges.count += 1
        }

        let sync = Task { await model.syncSource(source.id) }
        #expect(await until { model.isSyncing })
        #expect(await gate.held() == SyncStepPosition(sourceId: source.id, step: 1))
        await gate.advance()
        #expect(await until { model.syncProgress?.current == 1 })
        let first = model.capsule
        // What the page, its sections and the capsule's glass are drawn from.
        let outlineChanges = Changes()
        withObservationTracking {
            _ = model.sourceOutlineRows
            _ = model.capsuleOutline
        } onChange: {
            outlineChanges.count += 1
        }
        await gate.advance()
        #expect(await until { model.syncProgress?.current == 2 })
        // The capsule's ring moved with the step; the tint's inputs and the outlines did not.
        #expect(model.capsule != first)
        #expect(tintChanges.count == 0)
        #expect(outlineChanges.count == 0)
        // The running row is there, without its numbers, which its own views read.
        let row = try #require(model.sourceOutlineRows.first { $0.id == source.id })
        #expect(row.progress == SourceLiveProgress())
        #expect(row.status == .syncing(current: nil, total: nil))
        #expect(model.liveProgress(of: source)?.current == 2)
        #expect(model.sources.filter { model.liveProgress(of: $0) != nil }.map(\.id) == [source.id])
        await gate.open()
        _ = await sync.value
        // The end of the source is no step: the outlines follow it.
        #expect(outlineChanges.count == 1)
        #expect(model.syncOutline == nil && model.liveProgress(of: source) == nil)
        #expect(!model.capsuleNeedsAttention)
    }

    @Test("a Sync All shows its first source once the core starts it")
    func syncAllWaitsForTheCore() async {
        var progress = SyncProgress(sourceCount: 3)
        #expect(progress.sourceIndex == 0 && progress.sourceId == nil)
        progress.apply(.sourceStarted(sourceId: "folder:demo-courses", label: "Demo courses"))
        #expect(progress.sourceIndex == 1 && progress.sourceId == "folder:demo-courses")
        progress.apply(.sourceFinished(sourceId: "folder:demo-courses", ok: true, error: nil, errorKind: nil))
        progress.apply(.sourceStarted(sourceId: "ical:demo-calendar", label: "Demo calendar"))
        #expect(progress.sourceIndex == 2 && progress.sourceLabel == "Demo calendar")
    }

    @Test("an expired token needs attention at launch; × dismisses it until it fails again")
    func attention() async {
        let (model, _) = makeModel(scenario: .expired)
        await model.refresh()
        let expected = CapsuleState.attention(.init(
            sourceId: "canvas:canvas.demo.test", sourceLabel: "Demo Canvas", fix: .replaceToken
        ))
        #expect(model.capsule == expected)
        #expect(model.footerStatus == .needsAttention)
        #expect(model.isSourceFailing("canvas:canvas.demo.test"))

        model.dismissAttention()
        #expect(model.capsule == .hidden)
        await model.refresh()
        #expect(model.capsule == .hidden)

        // Syncing again: Canvas rejects the token again, a new problem.
        await model.syncAll()
        #expect(model.capsule == expected)
        #expect(model.lastRun?.result(for: "canvas:canvas.demo.test")?.errorKind == .authExpiredOrRevoked)

        // The fix bubble opens Sources & Sync at the source, highlighted (the Replace sheet is M2).
        model.performCapsuleFix()
        #expect(model.destination == .sources)
        #expect(model.sourceHighlight?.sourceId == "canvas:canvas.demo.test")
    }

    @Test("Debug ▸ mock sync with a rejected token turns a healthy demo into attention")
    func rejectedTokenDebugAction() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        #expect(model.capsule == .hidden)
        await model.runMockSyncWithRejectedToken()
        guard case .attention(let attention) = model.capsule else {
            Issue.record("expected attention, got \(model.capsule)")
            return
        }
        #expect(attention.sourceLabel == "Demo Canvas")
        #expect(model.failingSources.map(\.id) == ["canvas:canvas.demo.test"])
    }

    @Test("a sync refused as busy shows a short notice")
    func busy() async {
        let timers = ManualTimers()
        let (model, _) = makeModel(scenario: .busy, timers: timers)
        await model.refresh()
        // The CLI holds the lock: the footer says so even though this app isn't syncing.
        #expect(model.footerStatus == .syncing)
        await model.syncAll()
        #expect(model.capsule == .failed(.busy))
        #expect(model.lastRun == nil)
        await timers.waitForTimer(.seconds(6))
        await timers.fire(.seconds(6))
        #expect(await until { model.capsule == .hidden })
    }

    @Test("a course's week stepping follows its available weeks")
    func weekStepping() async throws {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        let demo101 = try #require(model.visibleCourses.first { $0.course.code == "DEMO101" }).course.id
        #expect(!model.canStepWeek(by: -1))

        model.destination = .course(demo101)
        let week = try await model.weekMaterials(for: demo101)
        #expect(week.week == 4)
        let ui = model.ui(for: demo101)
        #expect(ui.availableWeeks == [1, 2, 3, 4])
        #expect(ui.showsCurrentWeek)
        #expect(model.canStepWeek(by: -1))
        #expect(!model.canStepWeek(by: 1))
        #expect(!model.canShowCurrentWeek)

        model.stepWeek(by: -1)
        #expect(ui.selectedWeek == 3)
        #expect(!ui.showsCurrentWeek)
        #expect(model.canShowCurrentWeek)
        #expect(try await model.weekMaterials(for: demo101).week == 3)

        model.stepWeek(by: 1)
        // Back on the current week is "now" again.
        #expect(ui.selectedWeek == nil)
        #expect(ui.showsCurrentWeek)

        model.stepWeek(by: -1)
        model.showCurrentWeek()
        #expect(ui.selectedWeek == nil)

        // Unknown week: no stepping.
        let demo310 = try #require(model.visibleCourses.first { $0.course.code == "DEMO310" }).course.id
        model.destination = .course(demo310)
        #expect(try await model.weekMaterials(for: demo310).noteKind == .currentWeekUnknown)
        #expect(!model.canStepWeek(by: -1))
        #expect(!model.canStepWeek(by: 1))
        #expect(!model.canShowCurrentWeek)
    }

    @Test("the page follows the destination when the detail column says so")
    func pageDestination() {
        let (model, _) = makeModel(scenario: .demo)
        #expect(model.pageDestination == .thisWeek)
        model.destination = .sources
        #expect(model.pageDestination == .thisWeek)
        model.showDestinationPage()
        #expect(model.pageDestination == .sources)
    }

    @Test("switching the mock scenario reloads everything")
    func dataMode() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        model.destination = .course(model.visibleCourses[0].course.id)
        await model.useMock(.empty)
        #expect(model.dataMode == .mock(.empty))
        #expect(model.phase == .ready)
        #expect(model.courses.isEmpty)
        #expect(model.sources.isEmpty)
        #expect(model.footerStatus == .neverSynced)
        #expect(!model.canSync)
        #expect(model.destination == .thisWeek)
        #expect(model.service is MockService)

        await model.useMock(.crashed)
        #expect(model.lastCrash?.process == .app)
    }

    @Test("the app refreshes when it becomes active")
    func refreshOnActivation() async {
        let center = NotificationCenter()
        let (model, mock) = makeModel(scenario: .demo, notificationCenter: center)
        await model.start()
        let before = model.refreshCount
        let statusCalls = await mock.callCount("status")
        center.post(name: NSApplication.didBecomeActiveNotification, object: nil)
        // The activation refresh started and applied its results.
        #expect(await until { model.appliedRefresh > before })
        #expect(model.phase == .ready)
        #expect(await mock.callCount("status") > statusCalls)
    }

    @Test("the diagnostic report loads for its preview")
    func diagnosticReport() async {
        let (model, _) = makeModel(scenario: .demo)
        await model.showDiagnosticReport()
        guard case .loaded(let text) = model.diagnosticReport else {
            Issue.record("expected a report, got \(String(describing: model.diagnosticReport))")
            return
        }
        #expect(text.hasPrefix("# PageLamp diagnostic report"))
        model.dismissDiagnosticReport()
        #expect(model.diagnosticReport == nil)
    }

    @Test("the arbiter picks one tinted action: policy > source fix > term dates > page")
    func arbiter() {
        #expect(PrimaryActionArbiter.winner([]) == nil)
        #expect(PrimaryActionArbiter.winner([.pagePrimary]) == .pagePrimary)
        #expect(PrimaryActionArbiter.winner([.pagePrimary, .setTermDates]) == .setTermDates)
        #expect(PrimaryActionArbiter.winner([.pagePrimary, .fixSource("b"), .fixSource("a")]) == .fixSource("b"))
        #expect(PrimaryActionArbiter.winner([.fixSource("a"), .saveAIPolicy, .setTermDates]) == .saveAIPolicy)
    }

    @Test("from an unknown week, ‹ steps to the last available week and Current Week comes back")
    func unknownWeekStepping() {
        let ui = CourseUIState()
        ui.update(availableWeeks: [3, 1, 2], currentWeek: nil)
        #expect(ui.displayedWeek == nil)
        #expect(ui.previousWeek == 3)
        #expect(ui.nextWeek == nil)
        #expect(!ui.isAwayFromDefault)
        ui.step(by: -1)
        #expect(ui.selectedWeek == 3)
        #expect(ui.isAwayFromDefault)
        #expect(ui.previousWeek == 2)
        #expect(!ui.showsCurrentWeek)
        ui.showCurrentWeek()
        #expect(ui.selectedWeek == nil)
        #expect(!ui.isAwayFromDefault)
    }

    @Test("every Replace… leads to one place; the report opens on the window that asked")
    func fixAndReportHost() async {
        let (model, _) = makeModel(scenario: .expired)
        await model.refresh()
        model.fixSource("canvas:canvas.demo.test")
        #expect(model.destination == .sources)
        #expect(model.sourceHighlight?.sourceId == "canvas:canvas.demo.test")

        await model.showDiagnosticReport(in: .settings)
        #expect(model.diagnosticReportHost == .settings)
        model.dismissDiagnosticReport()
        await model.showDiagnosticReport()
        #expect(model.diagnosticReportHost == .main)
    }
}

/// The mock, with a source's sync held (`hold`) before the core has said anything of it.
private struct HeldSync: ForwardingService {
    let base: any PageLampService
    let hold: CallHold

    func syncSource(sourceId: String, request: SyncRequest, observer: any SyncObserver) async throws(PageLampFailure) -> SourceSyncResult {
        if let failure = await hold.pass() { throw failure }
        return try await base.syncSource(sourceId: sourceId, request: request, observer: observer)
    }
}
