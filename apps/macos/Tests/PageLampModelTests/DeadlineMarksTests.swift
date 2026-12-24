// Ticking deadlines off: at once in every list, saved one click after the other, back with a word when it
// couldn't be saved, and read again everywhere once it is. Where a list puts its rows is the core's, and
// tested there (views/places.rs).

import Foundation
import PageLampKit
import PageLampModel
import Synchronization
import Testing

/// Over the mock: the next mark held (or failing), what was sent, and the next read of the lists held once
/// it has read.
private struct MarksDouble: ForwardingService {
    actor Seen {
        private(set) var sent: [Bool] = []
        func send(_ done: Bool) { sent.append(done) }
    }

    let base: any PageLampService
    var hold = CallHold()
    var reads = CallHold()
    var seen = Seen()

    func setDeadlineDone(eventId: String, done: Bool) async throws(PageLampFailure) -> Deadline {
        await seen.send(done)
        if let failure = await hold.pass() { throw failure }
        return try await base.setDeadlineDone(eventId: eventId, done: done)
    }

    func listDeadlines(course: String?, daysAhead: UInt32, daysBack: UInt32) async throws(PageLampFailure) -> [Deadline] {
        let rows = try await base.listDeadlines(course: course, daysAhead: daysAhead, daysBack: daysBack)
        if course == nil, let failure = await reads.pass() { throw failure }
        return rows
    }
}

/// A clock the test moves.
private final class TestTime: Sendable {
    private let value = Mutex(TestClock.now)
    var now: Date { value.withLock { $0 } }
    func set(_ date: Date) { value.withLock { $0 = date } }
}

@Suite("Deadlines ticked off") @MainActor
struct DeadlineMarksTests {
    private func row(_ title: String, _ model: AppModel) throws -> Deadline {
        try #require(model.upcomingDeadlines.first { $0.event.title == title })
    }

    private func digest(_ model: AppModel, _ kept: KeptDeadlines) -> ThisWeekDigest {
        ThisWeekDigest(
            deadlines: model.upcomingDeadlines, plan: nil, now: TestClock.now, calendar: TestClock.calendar, kept: kept.rows
        )
    }

    @Test("a tick shows at once, everything is read again once it is saved, and the row keeps its place in this list only")
    func ticks() async throws {
        let double = MarksDouble(base: MockService(scenario: .demo, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now }))
        let (model, _) = makeModel(scenario: .demo) { _ in double }
        await model.refresh()
        let course = try #require(model.courses.first { $0.course.code == "DEMO101" })
        #expect(course.nextDeadline?.event.title == "Problem Set 2" && model.thisWeek.dueCount == 3)
        let essay = try row("Problem Set 2", model)
        let (kept, other) = (KeptDeadlines(), KeptDeadlines())
        await double.hold.arm()
        model.deadlineMarks.set(essay, done: true, in: kept, using: model)
        let tick = model.deadlineMarks.tick(essay)
        #expect(tick.isDone(essay) && tick.mark(of: essay)?.by == .student)
        await double.hold.waitUntilHeld()
        #expect(digest(model, kept).dueCount == 3)  // nothing else moves with the click
        await double.hold.release()
        await model.deadlineMarks.settle(essay)

        let saved = try row("Problem Set 2", model)
        #expect(saved.done?.by == .student && tick.isDone(saved) && tick.pending == nil)
        #expect(digest(model, kept).groups.flatMap(\.deadlines).contains { $0.event.id == essay.event.id })
        #expect(digest(model, kept).dueCount == 2)
        #expect(!digest(model, other).groups.flatMap(\.deadlines).contains { $0.event.id == essay.event.id })
        #expect(model.course(id: course.course.id)?.nextDeadline?.event.title == "Quiz 3 — Sampling")

        // Unticking is the undo.
        model.deadlineMarks.set(saved, done: false, in: kept, using: model)
        #expect(!tick.isDone(saved))
        await model.deadlineMarks.settle(saved)
        #expect(try row("Problem Set 2", model).done == nil && model.thisWeek.dueCount == 3)
        #expect(kept.rows == [KeptDeadline(eventId: essay.event.id, done: false)])
    }

    @Test("a tick that can't be saved goes back and says so; the next click tries again")
    func fails() async throws {
        let hold = CallHold()
        let (model, _) = makeModel(scenario: .demo) { MarksDouble(base: $0, hold: hold) }
        await model.refresh()
        let essay = try row("Problem Set 2", model)
        let tick = model.deadlineMarks.tick(essay)
        for count in 1 ... 2 {
            await hold.arm(failing: PageLampFailure(kind: .internal, message: "The database is locked."))
            model.deadlineMarks.set(essay, done: true, in: nil, using: model)
            #expect(tick.isDone(essay) && !tick.failed)
            await hold.waitUntilHeld()
            await hold.release()
            await model.deadlineMarks.settle(essay)
            #expect(!tick.isDone(essay) && tick.failed && tick.failures == count)
        }
        model.deadlineMarks.set(essay, done: true, in: nil, using: model)
        await model.deadlineMarks.settle(essay)
        #expect(tick.isDone(try row("Problem Set 2", model)) && !tick.failed)
    }

    @Test("quick clicks go one after the other: the last one counts, those between aren't sent")
    func quickClicks() async throws {
        let double = MarksDouble(base: MockService(scenario: .demo, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now }))
        let (model, _) = makeModel(scenario: .demo) { _ in double }
        await model.refresh()
        let essay = try row("Problem Set 2", model)
        await double.hold.arm()
        model.deadlineMarks.set(essay, done: true, in: nil, using: model)
        await double.hold.waitUntilHeld()
        model.deadlineMarks.set(essay, done: false, in: nil, using: model)
        model.deadlineMarks.set(essay, done: true, in: nil, using: model)
        model.deadlineMarks.set(essay, done: false, in: nil, using: model)
        #expect(!model.deadlineMarks.tick(essay).isDone(essay))
        // Nothing goes out while the first is on its way: two at once could arrive in either order.
        try? await Task.sleep(for: .milliseconds(30))
        #expect(await double.seen.sent == [true])
        await double.hold.release()
        await model.deadlineMarks.settle(essay)
        #expect(await double.seen.sent == [true, false])
        #expect(try row("Problem Set 2", model).done == nil)
        #expect(!model.deadlineMarks.tick(essay).isDone(essay))
    }

    @Test("the first of two quick clicks is saved and the second isn't: the row shows what is stored, and says so")
    func secondClickFails() async throws {
        let double = MarksDouble(base: MockService(scenario: .demo, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now }))
        let (model, _) = makeModel(scenario: .demo) { _ in double }
        await model.refresh()
        let essay = try row("Problem Set 2", model)
        let tick = model.deadlineMarks.tick(essay)
        await double.hold.arm()
        model.deadlineMarks.set(essay, done: true, in: nil, using: model)
        await double.hold.waitUntilHeld()
        model.deadlineMarks.set(essay, done: false, in: nil, using: model)
        await double.hold.arm(failing: PageLampFailure(kind: .internal, message: "The database is locked."))
        await double.hold.release()
        await double.hold.waitUntilHeld()
        await double.hold.release()
        await model.deadlineMarks.settle(essay)
        #expect(await double.seen.sent == [true, false])
        let shown = try row("Problem Set 2", model)
        #expect(shown.done?.by == .student && tick.isDone(shown) && tick.failed)
    }

    @Test("a read that began before the tick was saved doesn't untick it")
    func earlierRead() async throws {
        let double = MarksDouble(base: MockService(scenario: .demo, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now }))
        let (model, _) = makeModel(scenario: .demo) { _ in double }
        await model.refresh()
        let essay = try row("Problem Set 2", model)
        let tick = model.deadlineMarks.tick(essay)
        await double.hold.arm()
        model.deadlineMarks.set(essay, done: true, in: nil, using: model)
        await double.hold.waitUntilHeld()
        // A whole read while it is being saved: it has the row as it was.
        await model.refresh()
        #expect(try row("Problem Set 2", model).done == nil && tick.isDone(try row("Problem Set 2", model)))
        // Another begins, reads, and lands only once the tick is saved.
        await double.reads.arm()
        let early = Task { await model.refresh() }
        await double.reads.waitUntilHeld()
        await double.hold.release()
        #expect(await eventually {
            let stored = try? await double.base.listDeadlines(course: nil, daysAhead: 30, daysBack: 14)
            return stored?.first { $0.event.id == essay.event.id }?.done != nil
        })
        await double.reads.release()
        await early.value
        #expect(tick.isDone(try row("Problem Set 2", model)))
        await model.deadlineMarks.settle(essay)
        #expect(try row("Problem Set 2", model).done?.by == .student && tick.pending == nil)
    }

    @Test("what the course's site or another program marked is done here too, and can be opened again")
    func markedElsewhere() async throws {
        let (model, mock) = makeModel(scenario: .demo)
        await mock.markDone(title: "Problem Set 2", by: .submitted)
        await model.refresh()
        let essay = try row("Problem Set 2", model)
        let tick = model.deadlineMarks.tick(essay)
        #expect(tick.mark(of: essay)?.by == .submitted && model.thisWeek.dueCount == 2)
        #expect(!model.thisWeek.groups.flatMap(\.deadlines).contains { $0.event.id == essay.event.id })
        model.deadlineMarks.set(essay, done: false, in: nil, using: model)
        await model.deadlineMarks.settle(essay)
        #expect(try row("Problem Set 2", model).done == nil && model.thisWeek.dueCount == 3)
        // Marked again elsewhere: the next read shows it, no old click stands in its way.
        await mock.markDone(title: "Problem Set 2", by: .markedComplete)
        await model.refresh()
        #expect(tick.mark(of: try row("Problem Set 2", model))?.by == .markedComplete)
    }

    @Test("handed in, says Canvas: taken off in the course, put on again in This Week, with a sync landing in between")
    func handedInAndBack() async throws {
        let mock = MockService(scenario: .demo, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now })
        let double = MarksDouble(base: mock)
        let (model, _) = makeModel(scenario: .demo) { _ in double }
        await mock.markDone(title: "Problem Set 2", by: .submitted)
        await model.refresh()
        let course = try #require(model.courses.first { $0.course.code == "DEMO101" })
        let detail = CourseDetailModel(courseId: course.course.id)
        model.shownCourse = detail
        await detail.loadAll(using: model)
        /// The row as each list has it now.
        func rows() throws -> (course: Deadline, week: Deadline) {
            (try #require(detail.deadlines.value?.upcoming.first { $0.event.title == "Problem Set 2" }), try row("Problem Set 2", model))
        }
        let (week, section) = (KeptDeadlines(), KeptDeadlines())
        func listed() -> Bool { digest(model, week).groups.flatMap(\.deadlines).contains { $0.event.title == "Problem Set 2" } }
        var now = try rows()
        let tick = model.deadlineMarks.tick(now.course)
        #expect(tick === model.deadlineMarks.tick(now.week))
        #expect(tick.mark(of: now.course)?.by == .submitted && !listed())

        // Taken off; while that is being saved, a sync ends and everything is read as it was.
        await double.hold.arm()
        model.deadlineMarks.set(now.course, done: false, in: section, using: model)
        await double.hold.waitUntilHeld()
        await model.syncAll()
        now = try rows()
        #expect(now.course.done?.by == .submitted && now.week.done?.by == .submitted)  // what was read
        #expect(!tick.isDone(now.course) && !tick.isDone(now.week))  // what both lists show
        await double.hold.release()
        await model.deadlineMarks.settle(now.course)
        now = try rows()
        #expect(now.course.done == nil && now.week.done == nil && listed())
        // Another sync, in which Canvas says the same: the student's word stands.
        await model.syncAll()
        now = try rows()
        #expect(now.course.done == nil && now.week.done == nil && !tick.isDone(now.course) && listed())

        // Put on again in the other list, then off and on once more before it is saved.
        await double.hold.arm()
        model.deadlineMarks.set(now.week, done: true, in: week, using: model)
        await double.hold.waitUntilHeld()
        await model.syncAll()
        now = try rows()
        #expect(tick.isDone(now.course) && tick.isDone(now.week) && listed())  // it keeps its place in This Week
        model.deadlineMarks.set(now.week, done: false, in: week, using: model)
        model.deadlineMarks.set(now.course, done: true, in: section, using: model)
        await double.hold.release()
        await model.deadlineMarks.settle(now.course)
        // It follows Canvas again, so Canvas is who says so.
        now = try rows()
        #expect(now.course.done?.by == .submitted && now.week.done?.by == .submitted && listed())
        #expect(tick.pending == nil && tick.mark(of: now.course)?.by == .submitted)
        #expect(await double.seen.sent == [false, true, true])
        #expect(digest(model, week).dueCount == 2 && model.thisWeek.dueCount == 2)
        #expect(week.rows == [KeptDeadline(eventId: now.week.event.id, done: false)])
    }

    @Test("a window that stays open over midnight reads the new day: what is over moves, ticks stay as they were")
    func midnight() async throws {
        let time = TestTime()
        let center = NotificationCenter()
        let (model, _) = makeModel(scenario: .demo, notificationCenter: center, clock: { time.now })
        // Sunday 2026-09-27, 23:59:30: Problem Set 2 was due half a minute ago, and is still to do.
        time.set(TestClock.at(2, 23).addingTimeInterval(59 * 60 + 30))
        await model.start()
        let course = try #require(model.courses.first { $0.course.code == "DEMO101" })
        let detail = CourseDetailModel(courseId: course.course.id)
        model.shownCourse = detail
        await detail.loadAll(using: model)
        func titles(_ list: [Deadline]?) -> [String] { (list ?? []).map(\.event.title) }
        #expect(titles(detail.deadlines.value?.upcoming) == ["Problem Set 2", "Quiz 3 — Sampling", "Midterm test"])
        #expect(detail.deadlines.value?.today == "2026-09-27" && model.thisWeek.groups.first?.dayOffset == 0)
        #expect(model.thisWeek.groups.first?.deadlines.first?.event.title == "Problem Set 2" && model.thisWeek.nextUp == nil)
        let quiz = try row("Quiz 3 — Sampling", model)
        model.deadlineMarks.set(quiz, done: true, in: nil, using: model)
        await model.deadlineMarks.settle(quiz)

        time.set(TestClock.at(3, 0).addingTimeInterval(60))
        center.post(name: .NSCalendarDayChanged, object: nil)
        #expect(await until { detail.deadlines.value?.today == "2026-09-28" })
        #expect(titles(detail.deadlines.value?.upcoming) == ["Quiz 3 — Sampling", "Midterm test"])
        #expect(titles(detail.deadlines.value?.past).first == "Problem Set 2")
        let shown = try #require(detail.deadlines.value?.upcoming.first)
        #expect(model.deadlineMarks.tick(shown).mark(of: shown)?.by == .student)
        #expect(!model.thisWeek.groups.flatMap(\.deadlines).contains { ["Problem Set 2", "Quiz 3 — Sampling"].contains($0.event.title) })
        // Over, but still to be ticked: a day late is when that counts.
        let late = try #require(detail.deadlines.value?.past.first)
        model.deadlineMarks.set(late, done: true, in: nil, using: model)
        await model.deadlineMarks.settle(late)
        #expect(detail.deadlines.value?.past.first?.done?.by == .student)
    }

    @Test("another data source starts without the ticks of the one before, saved, failed or on their way")
    func anotherSource() async throws {
        let hold = CallHold()
        let (model, _) = makeModel(scenario: .demo) { MarksDouble(base: $0, hold: hold) }
        await model.refresh()
        let (essay, quiz) = (try row("Problem Set 2", model), try row("Quiz 3 — Sampling", model))
        await hold.arm(failing: PageLampFailure(kind: .internal, message: "The database is locked."))
        model.deadlineMarks.set(quiz, done: true, in: nil, using: model)
        await hold.waitUntilHeld()
        await hold.release()
        await model.deadlineMarks.settle(quiz)
        await hold.arm()
        model.deadlineMarks.set(essay, done: true, in: nil, using: model)
        await hold.waitUntilHeld()
        #expect(model.deadlineMarks.tick(quiz).failed && model.deadlineMarks.tick(essay).isDone(essay))
        await model.useMock(.demo)
        for title in ["Problem Set 2", "Quiz 3 — Sampling"] {
            let again = try row(title, model)
            #expect(!model.deadlineMarks.tick(again).isDone(again) && !model.deadlineMarks.tick(again).failed)
        }
        await hold.release()
    }

    @Test("every mark has its words, in both languages; a class can't be ticked")
    func words() throws {
        for language in [AppLanguage.english, .simplifiedChinese] {
            let l10n = makeModel(language: language).0.l10n
            for by in DoneBy.allCases {
                let text = l10n("common.doneBy.\(DeadlineCodes.name(by))")
                #expect(!text.isEmpty && !text.contains("doneBy"))
            }
        }
        #expect(!DeadlineCodes.canBeDone(deadline("Lecture", .classEvent, day: 1, hour: 9)))
        #expect(DeadlineCodes.canBeDone(deadline("Quiz", .quizDue, day: 1, hour: 9)))
    }

    @Test("the menu bar lists a deadline without a course among the others, by when it is due")
    func menuBarWithoutCourse() async throws {
        let (_, mock) = makeModel(scenario: .demo)
        let digest = try await mock.weeklyDigest()
        let eye = deadline("Eye exam", .exam, day: 1, hour: 9)
        let week = MenuBarWeek(
            digest: WeeklyDigest(generatedAt: digest.generatedAt, courses: digest.courses, unlinkedDeadlines: [eye], plan: nil), now: TestClock.now
        )
        #expect(week.dueSoon.first?.deadline.event.title == "Eye exam" && week.dueSoon.first?.courseId == nil)
        #expect(week.dueWithin24h == 1)
        #expect(MenuBarWeek(digest: digest, now: TestClock.now).dueWithin24h == 0)
    }
}
