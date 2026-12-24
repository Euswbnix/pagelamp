// The Deadlines page's model: how far it reads, what a refresh and a tick do to it, and what opening it
// again does. Where a row stands is the core's (views/places.rs).

import Foundation
import PageLampKit
@testable import PageLampModel
import Testing

/// Over the mock: the next read of the page held once it has read (or failing), how far each read reached,
/// and one deadline more in 60 days.
private struct PageDouble: ForwardingService {
    actor Seen {
        private(set) var days: [UInt32] = []
        func read(_ ahead: UInt32) { days.append(ahead) }
    }

    let base: any PageLampService
    var hold = CallHold()
    var seen = Seen()

    func listDeadlines(course: String?, daysAhead: UInt32, daysBack: UInt32) async throws(PageLampFailure) -> [Deadline] {
        guard daysBack == DeadlinesPageModel.daysBack else {
            return try await base.listDeadlines(course: course, daysAhead: daysAhead, daysBack: daysBack)
        }
        await seen.read(daysAhead)
        var rows = try await base.listDeadlines(course: course, daysAhead: daysAhead, daysBack: daysBack)
        if daysAhead > 60, let last = rows.last {
            let due = TestClock.now.addingTimeInterval(60 * 86_400)
            let essay = Event(
                id: "later", sourceId: last.event.sourceId, courseId: last.event.courseId, kind: .assignmentDue, title: "Final essay",
                startsAt: nil, endsAt: nil, dueAt: due, url: nil, updatedAt: last.event.updatedAt, courseHint: nil
            )
            rows.append(Deadline(event: essay, courseCode: last.courseCode, courseName: last.courseName))
        }
        if let failure = await hold.pass() { throw failure }
        return rows
    }
}

@Suite("The Deadlines page") @MainActor
struct DeadlinesPageTests {
    private func opened(_ scenario: MockScenario = .demo) async throws -> (AppModel, MockService, PageDouble) {
        let mock = MockService(scenario: scenario, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now })
        let double = PageDouble(base: mock)
        let (model, _) = makeModel(scenario: scenario) { _ in double }
        await model.refresh()
        await model.deadlinesPage.open(using: model)
        return (model, mock, double)
    }

    private func titles(_ rows: [Deadline]?) -> [String] { (rows ?? []).map(\.event.title) }
    private func open(_ model: AppModel) -> [String] { titles(model.deadlinesPage.content.value?.open.flatMap(\.deadlines)) }

    @Test("every course's deadlines for 30 days, by day; no class; past and not ticked below")
    func lists() async throws {
        let (model, _, double) = try await opened()
        let content = try #require(model.deadlinesPage.content.value)
        #expect(open(model) == ["Problem Set 2", "Quiz 3 — Sampling", "Exercise set 3", "Seminar presentation", "Midterm test", "Exercise set 4"])
        #expect(content.open.map(\.dayOffset) == [2, 5, 6, 9, 12, 13])
        #expect(titles(content.past) == ["Reading response 3"] && content.done.isEmpty)
        #expect(content.toDo == 6 && content.days == 30 && content.today == "2026-09-25" && !content.isEmpty)
        #expect(await double.seen.days == [30])
    }

    @Test("ticked off: it keeps its place until the page is opened again, and isn't counted; what is past goes to Done then too")
    func ticks() async throws {
        let (model, mock, _) = try await opened()
        let page = model.deadlinesPage
        let essay = try #require(page.content.value?.open.first?.deadlines.first)
        let late = try #require(page.content.value?.past.first)
        for row in [essay, late] {
            model.deadlineMarks.set(row, done: true, in: page.kept, using: model)
            await model.deadlineMarks.settle(row)
        }
        // The read after each tick had the page in it.
        #expect(open(model).first == "Problem Set 2" && page.content.value?.open.first?.deadlines.first?.done?.by == .student)
        #expect(titles(page.content.value?.past) == ["Reading response 3"] && page.content.value?.done.isEmpty == true)
        #expect(page.content.value?.toDo == 5)

        (page.showsPast, page.showsDone) = (true, true)
        page.close()
        await page.open(using: model)
        #expect(!page.showsPast && !page.showsDone)
        #expect(open(model).first == "Quiz 3 — Sampling" && page.content.value?.past.isEmpty == true)
        #expect(titles(page.content.value?.done) == ["Problem Set 2", "Reading response 3"] && page.content.value?.toDo == 5)
        // Unticked among the done ones: it counts at once, and stays there.
        let done = try #require(page.content.value?.done.first)
        model.deadlineMarks.set(done, done: false, in: page.kept, using: model)
        await model.deadlineMarks.settle(done)
        #expect(titles(page.content.value?.done) == ["Problem Set 2", "Reading response 3"] && page.content.value?.toDo == 6)
        // One that was due before today never counts.
        let earlier = try #require(page.content.value?.done.last)
        model.deadlineMarks.set(earlier, done: false, in: page.kept, using: model)
        await model.deadlineMarks.settle(earlier)
        #expect(page.content.value?.done.allSatisfy { $0.done == nil } == true && page.content.value?.toDo == 6)
        // Marked elsewhere: a refresh shows it, in its place.
        await mock.markDone(title: "Quiz 3 — Sampling", by: .submitted)
        await model.refresh()
        #expect(!open(model).contains("Quiz 3 — Sampling") && titles(page.content.value?.done).contains("Quiz 3 — Sampling"))
    }

    @Test("120 days on request; opened again it is 30, at once, from what was read")
    func moreDays() async throws {
        let (model, _, double) = try await opened()
        let page = model.deadlinesPage
        await double.hold.arm()
        let more = Task { await page.showMore(using: model) }
        await double.hold.waitUntilHeld()
        #expect(page.isLoadingMore && page.content.value?.days == 30)
        await double.hold.release()
        await more.value
        #expect(!page.isLoadingMore && page.content.value?.days == 120)
        #expect(open(model).last == "Final essay" && page.content.value?.toDo == 7)
        // A refresh reads as far as the page shows; once it is closed, not at all.
        await model.refresh()
        #expect(await double.seen.days == [30, 120, 120])
        page.close()
        await model.refresh()
        #expect(await double.seen.days.count == 3)
        await double.hold.arm()
        let again = Task { await page.open(using: model) }
        await double.hold.waitUntilHeld()
        #expect(page.content.value?.days == 30 && !page.isLoadingMore)
        #expect(open(model).last == "Exercise set 4" && page.content.value?.toDo == 6)
        await double.hold.release()
        await again.value
        #expect(await double.seen.days == [30, 120, 120, 30])
    }

    @Test("a read that fails leaves the rows and says so; more days can be asked for again")
    func failures() async throws {
        let failure = PageLampFailure(kind: .internal, message: "The database is locked.")
        let (model, _, double) = try await opened()
        let page = model.deadlinesPage
        await double.hold.arm(failing: failure)
        let more = Task { await page.showMore(using: model) }
        await double.hold.waitUntilHeld()
        await double.hold.release()
        await more.value
        #expect(page.failure == failure && page.content.value?.days == 30 && !page.isLoadingMore && !open(model).isEmpty)
        await page.showMore(using: model)
        #expect(page.failure == nil && page.content.value?.days == 120)
        // Nothing read yet: the page itself says so, and Try Again reads.
        let (other, _) = makeModel(scenario: .demo) { PageDouble(base: $0, hold: double.hold) }
        await other.refresh()
        await double.hold.arm(failing: failure)
        let opening = Task { await other.deadlinesPage.open(using: other) }
        await double.hold.waitUntilHeld()
        await double.hold.release()
        await opening.value
        #expect(other.deadlinesPage.content.failure == failure)
        await other.deadlinesPage.load(using: other)
        #expect(other.deadlinesPage.content.value?.toDo == 6)
    }

    @Test("a read that began earlier and ends later isn't shown; another data source starts from nothing")
    func lateReads() async throws {
        let (model, mock, double) = try await opened()
        let page = model.deadlinesPage
        await double.hold.arm()
        let slow = Task { await page.load(using: model) }
        await double.hold.waitUntilHeld()
        await mock.markDone(title: "Problem Set 2", by: .submitted)
        await model.refresh()
        #expect(!open(model).contains("Problem Set 2"))
        let shown = page.content
        await double.hold.release()
        await slow.value
        #expect(page.content == shown)
        // Another data source: its rows, and none ticked among the old ones.
        page.kept.keep(try #require(page.content.value?.open.first?.deadlines.first))
        await model.useMock(.empty)
        #expect(page.content.value?.isEmpty == true && page.kept.rows.isEmpty)
    }
}
