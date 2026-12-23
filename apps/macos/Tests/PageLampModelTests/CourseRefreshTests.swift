// A refresh and the course page on screen: the course list and the page's parts (overview,
// deadlines, week) land in one change, and a read another one overtook lands nothing.

import Foundation
import Observation
import PageLampKit
import PageLampModel
import Synchronization
import Testing

@Suite("Course page and refresh") @MainActor
struct CourseRefreshTests {
    private func demo101(_ model: AppModel) throws -> CourseSummary {
        try #require(model.courses.first { $0.course.code == "DEMO101" })
    }

    /// The course's classes start a week earlier: its summary and timeline change.
    private func startWeekEarlier(_ summary: CourseSummary, in mock: MockService) async throws {
        let calendar = TestClock.calendar
        let first = try #require(summary.timeline.term.teaching.first?.firstClass)
        let day = try #require(IsoDate.date(from: first, calendar: calendar))
        let earlier = try #require(calendar.date(byAdding: .day, value: -7, to: day))
        let last = try #require(calendar.date(byAdding: .day, value: 80, to: day))
        _ = try await mock.setCourseDates(course: summary.course.id, dates: CourseDatesInput(
            firstClass: IsoDate.string(from: earlier, calendar: calendar), firstWeekNumber: 1,
            lastClass: IsoDate.string(from: last, calendar: calendar), examsEnd: nil,
            finalExamOn: nil, noFinalExam: false, breaks: [], secondSegment: nil
        ))
    }

    /// Fires (once) when anything the course page draws from changes.
    private func trackPage(_ model: AppModel, _ detail: CourseDetailModel, into changed: PageChanges) {
        let ui = model.ui(for: detail.courseId)
        withObservationTracking {
            _ = model.course(id: detail.courseId)
            _ = detail.week
            _ = detail.isLoadingWeek
            _ = detail.overview
            _ = detail.deadlines
            _ = ui.availableWeeks
            _ = ui.currentWeek
        } onChange: {
            changed.count.withLock { $0 += 1 }
        }
    }

    private func partReads(_ mock: MockService) async -> Int {
        let names = ["weekMaterials", "courseOverview", "listDeadlines"]
        var total = 0
        for name in names { total += await mock.callCount(name) }
        return total
    }

    @Test("one refresh, one page update: the course list and the page's parts land together, and the page's task then reads nothing")
    func oneRefreshOneUpdate() async throws {
        let hold = CallHold()
        let (model, mock) = makeModel(scenario: .demo, wrap: { HeldCourseParts(base: $0, overviewHold: hold) })
        await model.refresh()
        let before = try demo101(model)
        let detail = CourseDetailModel(courseId: before.course.id)
        model.shownCourse = detail
        await detail.load(for: before, using: model)
        #expect(detail.week.value?.timeline == before.timeline)

        try await startWeekEarlier(before, in: mock)
        let changed = PageChanges()
        trackPage(model, detail, into: changed)

        // While the page's overview is still being read, nothing has changed: the course list
        // waits for the page's parts.
        await hold.arm()
        let refreshing = Task { await model.refresh() }
        await hold.waitUntilHeld()
        #expect(changed.count.withLock { $0 } == 0)
        #expect(try demo101(model) == before)
        #expect(detail.week.value?.timeline == before.timeline)

        await hold.release()
        await refreshing.value
        let after = try demo101(model)
        #expect(after.timeline != before.timeline)
        #expect(detail.week.value?.timeline == after.timeline)
        #expect(changed.count.withLock { $0 } == 1)

        // The page's task for the new summary: everything came with the refresh.
        trackPage(model, detail, into: changed)
        let reads = await partReads(mock)
        await detail.load(for: after, using: model)
        #expect(await partReads(mock) == reads)
        #expect(changed.count.withLock { $0 } == 1)
    }

    @Test("a refresh without the page's course changing reads its parts again but changes nothing")
    func quietRefresh() async throws {
        let (model, mock) = makeModel(scenario: .demo)
        await model.refresh()
        let summary = try demo101(model)
        let detail = CourseDetailModel(courseId: summary.course.id)
        model.shownCourse = detail
        await detail.load(for: summary, using: model)
        let changed = PageChanges()
        trackPage(model, detail, into: changed)
        let reads = await partReads(mock)
        await model.refresh()
        #expect(await partReads(mock) > reads)
        #expect(changed.count.withLock { $0 } == 0)

        // No course page on screen: a refresh reads no page parts.
        model.shownCourse = nil
        let quiet = await partReads(mock)
        await model.refresh()
        // (`listDeadlines` is the shell's own read for This Week.)
        #expect(await partReads(mock) == quiet + 1)
    }

    @Test("a week the student stepped to meanwhile isn't overwritten by a refresh's older read")
    func lateWeek() async throws {
        let hold = CallHold()
        let (model, _) = makeModel(scenario: .demo, wrap: { HeldCourseParts(base: $0, weekHold: hold) })
        await model.refresh()
        let summary = try demo101(model)
        let detail = CourseDetailModel(courseId: summary.course.id)
        model.shownCourse = detail
        await detail.load(for: summary, using: model)
        let current = try #require(detail.week.value?.week)

        // A refresh reads the current week, and is held with it.
        await hold.arm()
        let refreshing = Task { await model.refresh() }
        await hold.waitUntilHeld()
        // Meanwhile the student steps back a week, which the page loads and shows.
        let ui = model.ui(for: summary.course.id)
        ui.step(by: -1)
        await detail.load(for: summary, using: model)
        #expect(detail.week.value?.week == current - 1)

        await hold.release()
        await refreshing.value
        // The refresh's week came too late: the stepped-to week stays, not dimmed.
        #expect(detail.week.value?.week == current - 1)
        #expect(!detail.isLoadingWeek)
        #expect(ui.selectedWeek == current - 1)
        // Its overview and deadlines did land, with the course list.
        #expect(detail.overview.value != nil)
        #expect(detail.deadlines.value != nil)
    }

    @Test("a refresh another refresh overtook lands nothing over the newer one's page")
    func lateRefresh() async throws {
        let hold = CallHold()
        let (model, mock) = makeModel(scenario: .demo, wrap: { HeldCourseParts(base: $0, weekHold: hold) })
        await model.refresh()
        let before = try demo101(model)
        let detail = CourseDetailModel(courseId: before.course.id)
        model.shownCourse = detail
        await detail.load(for: before, using: model)

        // The first refresh reads the week as it is, and is held.
        await hold.arm()
        let first = Task { await model.refresh() }
        await hold.waitUntilHeld()
        // The dates change, and a second refresh lands them.
        try await startWeekEarlier(before, in: mock)
        await model.refresh()
        let after = try demo101(model)
        #expect(after.timeline != before.timeline)
        #expect(detail.week.value?.timeline == after.timeline)

        await hold.release()
        await first.value
        #expect(try demo101(model) == after)
        #expect(detail.week.value?.timeline == after.timeline)
    }

    @Test("the page's task reads only the week for another week, everything for new data")
    func pageTask() async throws {
        let (model, mock) = makeModel(scenario: .demo)
        await model.refresh()
        let summary = try demo101(model)
        let detail = CourseDetailModel(courseId: summary.course.id)
        await detail.load(for: summary, using: model)
        #expect(detail.overview.value != nil)
        #expect(detail.deadlines.value != nil)

        let overviews = await mock.callCount("courseOverview")
        let weeks = await mock.callCount("weekMaterials")
        model.ui(for: summary.course.id).step(by: -1)
        await detail.load(for: summary, using: model)
        #expect(await mock.callCount("courseOverview") == overviews)
        #expect(await mock.callCount("weekMaterials") == weeks + 1)

        // Without a refresh (no page registered), new data reaches the page through its task.
        try await startWeekEarlier(summary, in: mock)
        await model.refresh()
        let after = try demo101(model)
        await detail.load(for: after, using: model)
        #expect(await mock.callCount("courseOverview") == overviews + 1)
        #expect(detail.week.value?.timeline == after.timeline)
    }
}

/// How often the course page's tracked values changed (one-shot trackers).
private final class PageChanges: Sendable {
    let count = Mutex(0)
}

/// The mock, with the page's overview and week reads going through a `CallHold` each (if given):
/// each reads first, then waits, so a held answer is the one from before the hold.
private struct HeldCourseParts: ForwardingService {
    let base: any PageLampService
    var overviewHold: CallHold?
    var weekHold: CallHold?

    func courseOverview(course: String) async throws(PageLampFailure) -> CourseOverview {
        let overview = try await base.courseOverview(course: course)
        if let failure = await overviewHold?.pass() { throw failure }
        return overview
    }

    func weekMaterials(course: String, week: UInt32?) async throws(PageLampFailure) -> WeekMaterials {
        let materials = try await base.weekMaterials(course: course, week: week)
        if let failure = await weekHold?.pass() { throw failure }
        return materials
    }
}
