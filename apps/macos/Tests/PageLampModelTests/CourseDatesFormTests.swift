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

/// An undo manager whose registrations land without an event loop.
@MainActor
private func undoManager() -> UndoManager {
    let manager = UndoManager()
    manager.groupsByEvent = false
    return manager
}

@MainActor
private func saving(_ dates: CourseDatesModel, _ model: AppModel, undo: UndoManager) async {
    undo.beginUndoGrouping()
    await dates.save(using: model, undoManager: undo)
    undo.endUndoGrouping()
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
        await saving(dates, model, undo: undo)
        guard case .given(let given) = dates.outcome else {
            Issue.record("expected the dates given, got \(String(describing: dates.outcome))")
            return
        }
        #expect(given.applied.contains(other.course.id))
        #expect(given.names[other.course.id] == "DEMO205")
        #expect(model.datesUndo.isLive(given.undoId))
        #expect(undo.canUndo)
        #expect(undo.undoActionName == "Apply Dates to \(given.applied.count) Course\(given.applied.count == 1 ? "" : "s")")
        #expect(try course(model, "DEMO205").timeline.term.studentEnd == plus(first, 81))

        undo.undo()
        #expect(await until { if case .undone = dates.outcome { true } else { false } })
        #expect(dates.outcome == .undone(restored: given.applied.count, left: []))
        #expect(!model.datesUndo.isLive(given.undoId))
        #expect(try course(model, "DEMO205").timeline.term.studentStart == nil)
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
        await saving(dates, model, undo: undo)
        guard case .given(let given) = dates.outcome else {
            Issue.record("expected the dates given")
            return
        }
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
        // No group opened: an empty one would count as something to undo.
        let undo = undoManager()
        await dates.save(using: model, undoManager: undo)
        let names = ticked.map { $0.code ?? $0.name }
        #expect(dates.outcome == .saved([.init(reason: .notSameSession, courses: names)]))
        #expect(dates.draft == nil)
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
}
