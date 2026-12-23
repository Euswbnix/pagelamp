// The dates form on the Mac (M-B1): the sheet's model over the mock. The rules themselves are
// the core's (`dates_form_*`, tested in pagelamp-app); these check that the shell runs what they
// return: open, Save, the copy to the other courses, its Undo (button and Edit ▸ Undo) and when
// that Undo goes. On the fixed clock.

import Foundation
import Testing
import PageLampKit
@testable import PageLampModel

@MainActor
private func course(_ model: AppModel, _ code: String) throws -> CourseSummary {
    try #require(model.courses.first { $0.course.code == code })
}

/// `day` moved by `days`, as "YYYY-MM-DD".
private func plus(_ day: String, _ days: Int) -> String {
    let calendar = TestClock.calendar
    let date = IsoDate.date(from: day, calendar: calendar) ?? TestClock.now
    return IsoDate.string(from: calendar.date(byAdding: .day, value: days, to: date) ?? date, calendar: calendar)
}

/// A service whose copy to other courses fails.
private struct FailingCopy: ForwardingService {
    let base: any PageLampService

    func applyCourseDatesTo(from: String, to: [String]) async throws(PageLampFailure) -> ApplyDatesReport {
        throw PageLampFailure(kind: .internal, message: "database is locked")
    }
}

/// A service whose copy leaves every course out: no longer of this term.
private struct SkippingCopy: ForwardingService {
    let base: any PageLampService

    func applyCourseDatesTo(from: String, to: [String]) async throws(PageLampFailure) -> ApplyDatesReport {
        ApplyDatesReport(
            applied: [], skipped: to.map { SkippedCourse(courseId: $0, reason: .notSameSession) }, replaced: []
        )
    }
}

/// A copy that names no course at all.
private struct EmptyCopy: ForwardingService {
    let base: any PageLampService

    func applyCourseDatesTo(from: String, to: [String]) async throws(PageLampFailure) -> ApplyDatesReport {
        ApplyDatesReport(applied: [], skipped: [], replaced: [])
    }
}

/// A copy that gives the dates but leaves nothing to put back.
private struct NothingToPutBack: ForwardingService {
    let base: any PageLampService

    func applyCourseDatesTo(from: String, to: [String]) async throws(PageLampFailure) -> ApplyDatesReport {
        ApplyDatesReport(applied: to, skipped: [], replaced: [])
    }
}

/// The calls a test service forwarded, by name.
private actor Calls {
    private var counts: [String: Int] = [:]

    func add(_ name: String) -> Int {
        counts[name, default: 0] += 1
        return counts[name] ?? 0
    }

    func count(_ name: String) -> Int { counts[name] ?? 0 }
}

/// Counts the saves, copies and restores; with `copyFailsOnce`, the first copy fails.
private struct Counting: ForwardingService {
    let base: any PageLampService
    let calls: Calls
    var copyFailsOnce = false

    func setCourseDates(course: String, dates: CourseDatesInput?) async throws(PageLampFailure) -> CourseCalendarView {
        _ = await calls.add("setCourseDates")
        return try await base.setCourseDates(course: course, dates: dates)
    }

    func applyCourseDatesTo(from: String, to: [String]) async throws(PageLampFailure) -> ApplyDatesReport {
        let count = await calls.add("applyCourseDatesTo")
        if copyFailsOnce, count == 1 { throw PageLampFailure(kind: .internal, message: "database is locked") }
        return try await base.applyCourseDatesTo(from: from, to: to)
    }

    func restoreCourseDates(replaced: [ReplacedDates]) async throws(PageLampFailure) -> [String] {
        _ = await calls.add("restoreCourseDates")
        return try await base.restoreCourseDates(replaced: replaced)
    }
}

/// An undo manager whose registrations land without an event loop: an action counts only in a
/// group closed around it (the registry opens its own).
@MainActor
private func undoManager() -> UndoManager {
    let manager = UndoManager()
    manager.groupsByEvent = false
    return manager
}

/// `timeline` with its first week numbered `firstWeek` (dates that came with a Week 0, a 3).
private func numbered(_ timeline: CourseTimeline, firstWeek: UInt32) -> CourseTimeline {
    let term = timeline.term
    return timeline.replacing(term: TermResolution(
        weekOneMonday: term.weekOneMonday,
        teaching: term.teaching.map {
            TeachingSegment(firstClass: $0.firstClass, lastClass: $0.lastClass, firstWeekNumber: firstWeek)
        },
        breaks: term.breaks, examsEnd: term.examsEnd, anchor: term.anchor,
        anchorConfidence: term.anchorConfidence, anchorOrigin: term.anchorOrigin, aiLabel: term.aiLabel,
        outerFrame: term.outerFrame, notUsed: term.notUsed,
        studentStart: term.studentStart, studentEnd: term.studentEnd
    ))
}

/// What the copy gave, or a recorded issue.
@MainActor
private func givenOutcome(_ dates: CourseDatesModel) -> DatesOutcome.Given? {
    guard case .given(let given) = dates.outcome else {
        Issue.record("expected the dates given, got \(String(describing: dates.outcome))")
        return nil
    }
    return given
}

@MainActor
@Suite("The course dates form")
struct CourseDatesFormTests {
    @Test("opens over the core's prefill; Save waits for a change, then saves here and closes")
    func savesHere() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let summary = try course(model, "DEMO101")
        let dates = CourseDatesModel(courseId: summary.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        let first = try #require(summary.timeline.term.teaching.first?.firstClass)
        #expect(draft.firstClass == first)
        #expect(draft.initial.firstClass == first)
        #expect(!draft.status.canSave)
        #expect(draft.session != nil)

        draft.chosen = []
        draft.lastClass = plus(first, 81)
        #expect(draft.status.canSave && draft.status.savesDates && !draft.status.applies)
        await dates.save(using: model, undoManager: nil)
        #expect(dates.outcome == .saved([]))
        #expect(dates.draft == nil)
        let term = try course(model, "DEMO101").timeline.term
        #expect(term.ownCalendar)
        #expect(term.studentEnd == plus(first, 81))
    }

    @Test("asks for what is missing before sending anything, and drops it once the fields change")
    func asksFirst() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let dates = CourseDatesModel(courseId: try course(model, "DEMO101").course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.firstClass = nil
        draft.lastClass = plus("2026-09-25", 30)
        await dates.save(using: model, undoManager: nil)
        #expect(dates.problem == .needsFirst)
        #expect(datesFormProblemName(problem: .needsFirst) == "needsFirst")
        #expect(dates.draft === draft)
        #expect(dates.outcome == nil)
        #expect(!(try course(model, "DEMO101").timeline.term.ownCalendar))

        let id = draft.addBreak()
        draft.firstClass = "2026-09-25"
        draft.updateBreak(id: id) { $0.start = plus("2026-09-25", 7) }
        await dates.save(using: model, undoManager: nil)
        #expect(dates.problem == .needsBreakDates)
        #expect(dates.halfBreak == DatesFormHalfBreak(index: 0, startMissing: false))
        dates.fieldsChanged()
        #expect(dates.problem == nil)
    }

    @Test("gives the dates to the courses ticked, with Undo named in Edit ▸ Undo; Undo puts them back")
    func givesAndUndoes() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let from = try course(model, "DEMO101")
        let other = try course(model, "DEMO205")
        let dates = CourseDatesModel(courseId: from.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        // Listed for the first time with no dates of its own: ticked.
        #expect(draft.chosen.contains(other.course.id))
        let first = try #require(draft.firstClass)
        draft.lastClass = plus(first, 81)
        #expect(draft.status.applies)

        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        guard let given = givenOutcome(dates) else { return }
        // The session's two other courses, neither with dates of its own.
        #expect(Set(given.applied) == [other.course.id, try course(model, "DEMO310").course.id])
        #expect(given.names[other.course.id] == "DEMO205")
        #expect(model.datesUndo.isLive(given.undoId))
        #expect(undo.canUndo)
        #expect(undo.undoActionName == "Apply Dates to 2 Courses")
        #expect(try course(model, "DEMO205").timeline.term.studentEnd == plus(first, 81))

        undo.undo()
        #expect(await until { if case .undone = dates.outcome { true } else { false } })
        #expect(dates.outcome == .undone(restored: 2, left: []))
        #expect(!model.datesUndo.isLive(given.undoId))
        let term = try course(model, "DEMO205").timeline.term
        #expect(term.studentStart == nil && term.studentEnd == nil)
    }

    @Test("Undo of a copy to one course puts back the dates it had of its own; the menu says Course")
    func undoesOne() async throws {
        let (model, mock) = makeModel()
        await model.refresh()
        let from = try course(model, "DEMO101")
        let other = try course(model, "DEMO205")
        // DEMO205's own first and last day: kept from version 0.1, then confirmed.
        let start = try #require(other.course.termStart)
        let end = plus(start, 70)
        try await mock.keepLegacyDates(course: "DEMO205", start: start, end: end)
        _ = try await model.service.confirmCourseDates(course: other.course.id)
        await model.refresh()
        let dates = CourseDatesModel(courseId: from.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        // With dates of its own it comes unticked; the student ticks it alone.
        #expect(!draft.chosen.contains(other.course.id))
        draft.chosen = [other.course.id]
        let first = try #require(draft.firstClass)
        draft.lastClass = plus(first, 81)

        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        guard let given = givenOutcome(dates) else { return }
        #expect(given.applied == [other.course.id])
        #expect(undo.canUndo)
        #expect(undo.undoActionName == "Apply Dates to 1 Course")
        #expect(try course(model, "DEMO205").timeline.term.studentEnd == plus(first, 81))

        undo.undo()
        #expect(await until { if case .undone = dates.outcome { true } else { false } })
        #expect(dates.outcome == .undone(restored: 1, left: []))
        let term = try course(model, "DEMO205").timeline.term
        #expect(term.studentStart == start && term.studentEnd == end)
        #expect(term.studentDatesConfirmed)
    }

    @Test("Undo puts back dates kept from version 0.1 as they were: still to be checked")
    func undoesLegacyDates() async throws {
        let (model, mock) = makeModel()
        await model.refresh()
        let from = try course(model, "DEMO101")
        let other = try course(model, "DEMO310")
        // Its first day kept from version 0.1 (the fixture's DEMO310 has none of its own).
        let start = try #require(from.timeline.term.teaching.first?.firstClass)
        try await mock.keepLegacyDates(course: "DEMO310", start: start, end: nil)
        await model.refresh()
        #expect(CourseDatesModel.asksToCheck(try course(model, "DEMO310").timeline.term))
        let dates = CourseDatesModel(courseId: from.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.chosen.insert(other.course.id)
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        await dates.save(using: model, undoManager: nil)
        guard let given = givenOutcome(dates) else { return }
        #expect(given.applied.contains(other.course.id))
        #expect(!CourseDatesModel.asksToCheck(try course(model, "DEMO310").timeline.term))

        // The page's Undo button.
        await dates.undo(given, using: model)
        #expect(dates.outcome == .undone(restored: given.applied.count, left: []))
        let term = try course(model, "DEMO310").timeline.term
        #expect(term.studentStart == start && term.studentEnd == nil)
        #expect(!term.studentDatesConfirmed)
        #expect(CourseDatesModel.asksToCheck(term))
    }

    @Test("Undo runs once: a second click, or the button and Edit ▸ Undo, finds it gone")
    func undoesOnce() async throws {
        let calls = Calls()
        let (model, _) = makeModel(wrap: { Counting(base: $0, calls: calls) })
        await model.refresh()
        let dates = CourseDatesModel(courseId: try course(model, "DEMO101").course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        guard let given = givenOutcome(dates) else { return }

        let click = Task { await dates.undo(given, using: model) }
        let again = Task { await dates.undo(given, using: model) }
        await click.value
        await again.value
        // Edit ▸ Undo went with the first.
        #expect(!undo.canUndo)
        #expect(await calls.count("restoreCourseDates") == 1)
        #expect(dates.outcome == .undone(restored: given.applied.count, left: []))
        #expect(!dates.undoing)
    }

    @Test("an Undo goes once the dates of one of its courses change again")
    func undoGoesAfterLaterChange() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let from = try course(model, "DEMO101")
        let other = try course(model, "DEMO205")
        let dates = CourseDatesModel(courseId: from.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        guard let given = givenOutcome(dates) else { return }
        #expect(undo.canUndo)

        // The other course's dates are saved on its own page.
        let there = CourseDatesModel(courseId: other.course.id)
        await there.openForm(using: model)
        let theirs = try #require(there.draft)
        theirs.chosen = []
        theirs.lastClass = plus(try #require(theirs.firstClass), 74)
        await there.save(using: model, undoManager: nil)
        #expect(there.outcome == .saved([]))
        #expect(!model.datesUndo.isLive(given.undoId))
        #expect(!undo.canUndo)
        #expect(model.datesUndo.registered.isEmpty)
    }

    @Test("an Undo goes once one of its courses' dates change from outside (a proposal, the CLI)")
    func undoGoesAfterOutsideChange() async throws {
        let (model, mock) = makeModel()
        await model.refresh()
        let dates = CourseDatesModel(courseId: try course(model, "DEMO101").course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        guard let given = givenOutcome(dates) else { return }
        // Read again with nothing changed: still offered.
        await model.refresh()
        #expect(model.datesUndo.isLive(given.undoId))
        #expect(undo.canUndo)

        let other = try course(model, "DEMO205")
        try await mock.keepLegacyDates(course: "DEMO205", start: try #require(other.course.termStart), end: nil)
        await model.refresh()
        #expect(!model.datesUndo.isLive(given.undoId))
        #expect(!undo.canUndo)
    }

    @Test("a failed copy keeps the dates saved here and the form open, ticked, to give them again")
    func copyFails() async throws {
        let (model, _) = makeModel(wrap: { FailingCopy(base: $0) })
        await model.refresh()
        let from = try course(model, "DEMO101")
        let dates = CourseDatesModel(courseId: from.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        let ticked = draft.chosen
        #expect(!ticked.isEmpty)
        let last = plus(try #require(draft.firstClass), 81)
        draft.lastClass = last
        await dates.save(using: model, undoManager: nil)
        #expect(dates.applyFailure?.message == "database is locked")
        #expect(dates.outcome == nil)
        let again = try #require(dates.draft)
        #expect(again !== draft)
        #expect(again.chosen == ticked)
        #expect(again.initial.lastClass == last)
        // Nothing to save here any more: Save gives them on.
        let status = again.status
        #expect(status.canSave && status.applies && !status.savesDates && status.ownDates)
        #expect(try course(model, "DEMO101").timeline.term.studentEnd == last)
        // The course read again with the same dates: the same form, still saying it.
        await dates.follow(try course(model, "DEMO101").timeline, using: model)
        #expect(dates.draft === again)
        #expect(dates.applyFailure != nil)
    }

    @Test("a failed copy is said on when the form starts again from what was saved; Save again only gives the dates on")
    func copyFailsThenRetries() async throws {
        let calls = Calls()
        let (model, _) = makeModel(wrap: { Counting(base: $0, calls: calls, copyFailsOnce: true) })
        await model.refresh()
        let dates = CourseDatesModel(courseId: try course(model, "DEMO101").course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        let first = try #require(draft.firstClass)
        draft.lastClass = plus(first, 81)
        draft.hasSecondPart = true
        draft.secondFirstClass = plus(first, 126)
        draft.secondLastClass = plus(first, 207)
        await dates.save(using: model, undoManager: nil)
        #expect(dates.applyFailure?.message == "database is locked")
        let again = try #require(dates.draft)
        // Saved, the dates come back with the second part's week number: other fields, in another
        // draft, which the sheet doesn't take for the student's edit.
        #expect(again.fields != draft.fields)
        #expect(!again.edit.isEdit(after: draft.edit))
        again.restartNumbering = true
        let edited = again.edit
        again.restartNumbering = false
        #expect(again.edit.isEdit(after: edited))
        #expect(await calls.count("setCourseDates") == 1)

        await dates.save(using: model, undoManager: nil)
        #expect(await calls.count("setCourseDates") == 1)
        #expect(await calls.count("applyCourseDatesTo") == 2)
        #expect(givenOutcome(dates) != nil)
        #expect(dates.draft == nil)
        #expect(dates.applyFailure == nil)
    }

    @Test("the open form follows the dates in force: other ones start it again, a break still there keeps its row")
    func followsDatesInForce() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let id = try course(model, "DEMO101").course.id
        let first = try #require(try course(model, "DEMO101").timeline.term.teaching.first?.firstClass)
        // The student's dates, with a break.
        let mine = CourseDatesModel(courseId: id)
        await mine.openForm(using: model)
        let saved = try #require(mine.draft)
        saved.chosen = []
        saved.lastClass = plus(first, 81)
        let row = saved.addBreak()
        saved.updateBreak(id: row) {
            $0.start = plus(first, 49)
            $0.end = plus(first, 53)
        }
        await mine.save(using: model, undoManager: nil)
        #expect(mine.outcome == .saved([]))

        let dates = CourseDatesModel(courseId: id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        let kept = try #require(draft.breaks.first?.id)
        draft.addBreak()
        await dates.save(using: model, undoManager: nil)
        #expect(dates.problem == .needsBreakDates)
        // The same dates read again: the same form, saying the same.
        await dates.follow(try course(model, "DEMO101").timeline, using: model)
        #expect(dates.draft === draft)
        #expect(dates.problem == .needsBreakDates)

        // Elsewhere (another window, the CLI): a later last day.
        let there = CourseDatesModel(courseId: id)
        await there.openForm(using: model)
        let theirs = try #require(there.draft)
        theirs.chosen = []
        theirs.lastClass = plus(first, 88)
        await there.save(using: model, undoManager: nil)
        await dates.follow(try course(model, "DEMO101").timeline, using: model)
        let again = try #require(dates.draft)
        #expect(again !== draft)
        #expect(again.initial.lastClass == plus(first, 88))
        #expect(again.lastClass == plus(first, 88))
        // The break still there keeps its row; the one being added goes with the dates typed.
        #expect(again.breaks.map(\.id) == [kept])
        #expect(dates.problem == nil)
        #expect(again.session != nil)
    }

    @Test("says nothing when the copy named no course, or Undo had nothing to put back")
    func saysNothingForNothing() async throws {
        let (model, _) = makeModel(wrap: { EmptyCopy(base: $0) })
        await model.refresh()
        let id = try course(model, "DEMO101").course.id
        let dates = CourseDatesModel(courseId: id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.chosen = []
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        await dates.save(using: model, undoManager: nil)
        // The student's own dates now: Save only gives them on.
        await dates.openForm(using: model)
        let again = try #require(dates.draft)
        #expect(!again.ticked.isEmpty)
        #expect(!again.status.savesDates && again.status.applies)
        await dates.save(using: model, undoManager: nil)
        #expect(dates.outcome == nil)
        #expect(dates.draft == nil)

        let (other, _) = makeModel(wrap: { NothingToPutBack(base: $0) })
        await other.refresh()
        let there = CourseDatesModel(courseId: try course(other, "DEMO101").course.id)
        await there.openForm(using: other)
        let theirs = try #require(there.draft)
        theirs.lastClass = plus(try #require(theirs.firstClass), 81)
        await there.save(using: other, undoManager: nil)
        guard let given = givenOutcome(there) else { return }
        await there.undo(given, using: other)
        #expect(there.outcome == nil)
    }

    @Test("saved here and given to none: says Saved, then why each course was left out, with no Undo")
    func savedNoneGiven() async throws {
        let (model, _) = makeModel(wrap: { SkippingCopy(base: $0) })
        await model.refresh()
        let from = try course(model, "DEMO101")
        let dates = CourseDatesModel(courseId: from.course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        let ticked = draft.ticked
        #expect(!ticked.isEmpty)
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        let names = ticked.map { $0.code ?? $0.name }
        #expect(dates.outcome == .saved([.init(reason: .notSameSession, courses: names)]))
        #expect(dates.draft == nil)
        // The registry closes a group round what it registers: nothing was.
        #expect(!undo.canUndo)
        #expect(model.datesUndo.registered.isEmpty)
    }

    @Test("Clear my dates goes back to the dates PageLamp finds")
    func clears() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let id = try course(model, "DEMO101").course.id
        let dates = CourseDatesModel(courseId: id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        draft.chosen = []
        draft.lastClass = plus(try #require(draft.firstClass), 81)
        await dates.save(using: model, undoManager: nil)
        await dates.openForm(using: model)
        #expect(dates.draft?.status.ownDates == true)
        await dates.clear(using: model)
        #expect(dates.outcome == .cleared)
        #expect(dates.draft == nil)
        #expect(!(try course(model, "DEMO101").timeline.term.ownCalendar))
    }

    @Test("Week 0 ticked and unticked goes back to the number the dates came with")
    func weekZero() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let dates = CourseDatesModel(courseId: try course(model, "DEMO101").course.id)
        await dates.openForm(using: model)
        let draft = try #require(dates.draft)
        #expect(!draft.showsWeekZero)
        draft.weekZero = true
        #expect(draft.status.changed)
        draft.weekZero = false
        #expect(!draft.status.changed)
    }

    @Test("Week 0 unticked over dates whose first week is 3 gives 3 back, over a Week 0 gives 1")
    func weekZeroNumbers() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let timeline = try course(model, "DEMO101").timeline

        let third = CourseDatesDraft(timeline: numbered(timeline, firstWeek: 3))
        #expect(third.firstWeekNumber == 3 && !third.showsWeekZero && !third.weekZero)
        third.weekZero = true
        #expect(third.firstWeekNumber == 0 && third.status.changed)
        third.weekZero = false
        #expect(third.firstWeekNumber == 3 && !third.status.changed)

        let zero = CourseDatesDraft(timeline: numbered(timeline, firstWeek: 0))
        #expect(zero.firstWeekNumber == 0 && zero.showsWeekZero && zero.weekZero)
        zero.weekZero = false
        #expect(zero.firstWeekNumber == 1 && zero.status.changed)
        zero.weekZero = true
        #expect(zero.firstWeekNumber == 0 && !zero.status.changed)
    }

    // MARK: Opening at once

    @Test("opens at once over the course list's dates; the course's read, the same, changes nothing")
    func opensAtOnce() async throws {
        let hold = CallHold()
        let (model, _) = makeModel { HeldTimeline(base: $0, hold: hold) }
        await model.refresh()
        let summary = try course(model, "DEMO101")
        let dates = CourseDatesModel(courseId: summary.course.id)
        await hold.arm()
        let opening = Task { await dates.openForm(using: model) }
        await hold.waitUntilHeld()
        // The sheet shows before the course's own read is in.
        let shown = try #require(dates.draft)
        #expect(shown.firstClass == summary.timeline.term.teaching.first?.firstClass)
        #expect(shown.session == nil)
        await hold.release()
        await opening.value
        // The same dates: the same form, now with the other courses of the term.
        #expect(dates.draft === shown)
        #expect(shown.session != nil)
    }

    @Test("a read that brings other dates starts the form again over them")
    func followsTheRead() async throws {
        let hold = CallHold()
        let (model, mock) = makeModel { HeldTimeline(base: $0, hold: hold) }
        await model.refresh()
        let summary = try course(model, "DEMO101")
        let first = try #require(summary.timeline.term.teaching.first?.firstClass)
        // The dates change elsewhere (the CLI) after the course list was read.
        _ = try await mock.setCourseDates(course: summary.course.id, dates: CourseDatesInput(
            firstClass: plus(first, -7), firstWeekNumber: 1, lastClass: plus(first, 80), examsEnd: nil,
            finalExamOn: nil, noFinalExam: false, breaks: [], secondSegment: nil
        ))
        let dates = CourseDatesModel(courseId: summary.course.id)
        await hold.arm()
        let opening = Task { await dates.openForm(using: model) }
        await hold.waitUntilHeld()
        let shown = try #require(dates.draft)
        #expect(shown.firstClass == first)
        await hold.release()
        await opening.value
        let again = try #require(dates.draft)
        #expect(again !== shown)
        #expect(again.firstClass == plus(first, -7))
        #expect(again.session != nil)
    }

    @Test("leaving the course while the read runs takes the form with it; a failed read keeps it")
    func leavingAndFailing() async throws {
        let hold = CallHold()
        let (model, _) = makeModel { HeldTimeline(base: $0, hold: hold) }
        await model.refresh()
        let summary = try course(model, "DEMO101")
        let dates = CourseDatesModel(courseId: summary.course.id)
        await hold.arm()
        let left = Task { await dates.openForm(using: model) }
        await hold.waitUntilHeld()
        #expect(dates.draft != nil)
        dates.cancelOpen()
        #expect(dates.draft == nil)
        await hold.release()
        await left.value
        #expect(dates.draft == nil)
        #expect(dates.openFailure == nil)

        // A read that fails: the form stays over the course list's dates, with the courses listed.
        await hold.arm(failing: PageLampFailure(kind: .internal, message: "database locked"))
        let failing = Task { await dates.openForm(using: model) }
        await hold.waitUntilHeld()
        let shown = try #require(dates.draft)
        await hold.release()
        await failing.value
        #expect(dates.draft === shown)
        #expect(shown.session != nil)
        #expect(dates.openFailure == nil)
    }

    @Test("Save and Clear wait for the form's read, also when it fails; saved after it, the form stays closed", arguments: [false, true])
    func savesAfterTheRead(fails: Bool) async throws {
        let hold = CallHold()
        let (model, mock) = makeModel { HeldTimeline(base: $0, hold: hold) }
        await model.refresh()
        let dates = CourseDatesModel(courseId: try course(model, "DEMO101").course.id)
        await hold.arm(failing: fails ? PageLampFailure(kind: .internal, message: "database locked") : nil)
        let opening = Task { await dates.openForm(using: model) }
        await hold.waitUntilHeld()
        let shown = try #require(dates.draft)
        let changed = plus(try #require(shown.firstClass), 7)
        shown.firstClass = changed

        // The read isn't in: neither sends anything, and the form stays as it is.
        #expect(dates.opening)
        await dates.save(using: model, undoManager: nil)
        await dates.clear(using: model)
        #expect(dates.draft === shown)
        #expect(dates.outcome == nil)
        #expect(await mock.callCount("setCourseDates") == 0)

        // It is (or it failed): Save goes through and the form stays closed.
        await hold.release()
        await opening.value
        #expect(!dates.opening)
        #expect(dates.draft === shown)
        #expect(shown.firstClass == changed)
        shown.chosen = []  // these dates stay here
        await dates.save(using: model, undoManager: nil)
        #expect(await mock.callCount("setCourseDates") == 1)
        #expect(dates.outcome == .saved([]))
        for _ in 0 ..< 20 { await Task.yield() }
        #expect(dates.draft == nil)
        #expect(!dates.opening)
    }

    @Test("dates that change while the form's read runs win over what that read brings")
    func changeDuringTheRead() async throws {
        let hold = CallHold()
        let (model, mock) = makeModel { HeldTimeline(base: $0, hold: hold) }
        await model.refresh()
        let summary = try course(model, "DEMO101")
        let first = try #require(summary.timeline.term.teaching.first?.firstClass)
        let dates = CourseDatesModel(courseId: summary.course.id)
        await hold.arm()
        let opening = Task { await dates.openForm(using: model) }
        // The read has the dates of now, and is on its way with them …
        await hold.waitUntilHeld()
        // … when they change elsewhere, and a refresh brings the new ones to the page.
        _ = try await mock.setCourseDates(course: summary.course.id, dates: CourseDatesInput(
            firstClass: plus(first, -7), firstWeekNumber: 1, lastClass: plus(first, 80), examsEnd: nil,
            finalExamOn: nil, noFinalExam: false, breaks: [], secondSegment: nil
        ))
        await model.refresh()
        await dates.follow(try course(model, "DEMO101").timeline, using: model)
        #expect(dates.draft?.firstClass == plus(first, -7))
        // The read started again; the older one's answer changes nothing.
        #expect(await until { !dates.opening })
        await hold.release()
        await opening.value
        for _ in 0 ..< 20 { await Task.yield() }
        #expect(dates.draft?.firstClass == plus(first, -7))
        #expect(dates.draft?.session != nil)
    }
}

/// The mock, with the course's timeline held after it was read (`hold`), or failing as it is armed.
private struct HeldTimeline: ForwardingService {
    let base: any PageLampService
    let hold: CallHold

    func courseTimeline(course: String) async throws(PageLampFailure) -> CourseTimeline {
        let timeline = try await base.courseTimeline(course: course)
        if let failure = await hold.pass() { throw failure }
        return timeline
    }
}
