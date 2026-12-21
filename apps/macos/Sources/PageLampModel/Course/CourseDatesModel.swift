// The course's dates as the student sets them (M-B): "Check this course's dates" for dates kept
// from version 0.1, and the dates form (a sheet): Save, Clear my dates, and giving the dates to
// the other courses of the session with Undo. Every rule is the core's (`dates_form_*`, the
// facade's calls): this model runs the plan Save returns and reads the course again.

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class CourseDatesModel {
    public let courseId: String
    /// "These dates are right" is on its way.
    public private(set) var confirming = false
    /// Why the last confirmation failed; cleared by the next try.
    public private(set) var confirmFailure: PageLampFailure?

    /// The form's fields while its sheet is shown; nil when it is closed.
    public private(set) var draft: CourseDatesDraft?
    /// The form is being read (the course's timeline) before it shows.
    public private(set) var opening = false
    /// A Save or a Clear is on its way: the form takes one at a time.
    public private(set) var saving = false
    /// What the form says is wrong before sending anything (`calendar.form2.<name>`).
    public private(set) var problem: DatesFormProblem?
    /// For `needsBreakDates`: the row and which of its fields.
    public private(set) var halfBreak: DatesFormHalfBreak?
    /// The save (or clear) failed: nothing was given to the other courses.
    public private(set) var saveFailure: PageLampFailure?
    /// The dates are saved here, but giving them to the other courses failed.
    public private(set) var applyFailure: PageLampFailure?
    /// What the last Save or Undo did, for the Timeline's line (nil once dismissed).
    public private(set) var outcome: DatesOutcome?

    public init(courseId: String) {
        self.courseId = courseId
    }

    /// Whether the course asks the student to check its dates: dates kept from version 0.1 never
    /// confirmed, and no calendar of its own (those dates don't count its weeks then).
    public static func asksToCheck(_ term: TermResolution) -> Bool {
        !term.studentDatesConfirmed && !term.ownCalendar
    }

    /// "These dates are right": confirms the dates kept from version 0.1, then reads the course
    /// list again (the prompt goes with the mark). False when it failed (`confirmFailure`).
    public func confirmDates(using model: AppModel) async -> Bool {
        guard !confirming else { return false }
        confirming = true
        confirmFailure = nil
        defer { confirming = false }
        do throws(PageLampFailure) {
            _ = try await model.service.confirmCourseDates(course: courseId)
        } catch {
            confirmFailure = error
            return false
        }
        model.datesUndo.datesChanged([courseId])
        await model.refresh()
        return true
    }

    // MARK: - The form

    /// Shows the form over the course's timeline as it is now, then lists the other courses of
    /// the session. A failure to read the course leaves the form closed (`saveFailure` says why).
    public func openForm(using model: AppModel) async {
        guard draft == nil, !opening else { return }
        opening = true
        defer { opening = false }
        clearMessages()
        let timeline: CourseTimeline
        do throws(PageLampFailure) {
            timeline = try await model.service.courseTimeline(course: courseId)
        } catch {
            saveFailure = error
            return
        }
        let draft = CourseDatesDraft(timeline: timeline)
        self.draft = draft
        await list(draft, using: model)
    }

    /// Closes the form without saving.
    public func closeForm() {
        guard !saving else { return }
        draft = nil
        clearMessages()
    }

    /// The fields changed: what was said about them no longer holds.
    public func fieldsChanged() {
        clearMessages()
    }

    /// Save: what the core's plan says, in its order (save or confirm here, then give the dates
    /// to the courses ticked). The form closes when all of it went through; it stays with the
    /// message when something didn't. Undo of what was given is registered on `undoManager`
    /// (the main window's).
    public func save(using model: AppModel, undoManager: UndoManager?) async {
        guard let draft, !saving else { return }
        clearMessages()
        let plan = draft.submit()
        if let problem = plan.problem {
            self.problem = problem
            halfBreak = plan.halfBreak
            return
        }
        guard plan.dates != nil || plan.confirm || plan.apply else { return }
        saving = true
        defer { saving = false }
        let targets = plan.apply ? draft.ticked : []
        let saved = plan.dates != nil || plan.confirm
        do throws(PageLampFailure) {
            if let dates = plan.dates {
                _ = try await model.service.setCourseDates(course: courseId, dates: dates)
            } else if plan.confirm {
                _ = try await model.service.confirmCourseDates(course: courseId)
            }
        } catch {
            saveFailure = error
            return
        }
        if saved { model.datesUndo.datesChanged([courseId]) }
        guard !targets.isEmpty else {
            outcome = .saved([])
            await finish(using: model)
            return
        }
        let report: ApplyDatesReport
        do throws(PageLampFailure) {
            report = try await model.service.applyCourseDatesTo(from: courseId, to: targets.map(\.courseId))
        } catch {
            applyFailure = error
            await reopen(keeping: draft, using: model)
            return
        }
        let names = Dictionary(targets.map { ($0.courseId, $0.code ?? $0.name) }, uniquingKeysWith: { first, _ in first })
        model.datesUndo.datesChanged(Set(report.applied))
        let given = DatesOutcome.Given(report: report, names: names, undoId: model.datesUndo.nextId)
        if !report.applied.isEmpty {
            registerUndo(given, on: undoManager, using: model)
            outcome = .given(given)
        } else {
            // As the desktop: "Saved" when the dates were saved here, then why each course was
            // left out.
            outcome = saved ? .saved(given.skipped) : .notGiven(given.skipped)
        }
        draft.untick(report.applied)
        await finish(using: model)
    }

    /// "Clear my dates": back to the dates PageLamp finds. Closes the form.
    public func clear(using model: AppModel) async {
        guard draft != nil, !saving else { return }
        clearMessages()
        saving = true
        defer { saving = false }
        do throws(PageLampFailure) {
            _ = try await model.service.setCourseDates(course: courseId, dates: nil)
        } catch {
            saveFailure = error
            return
        }
        model.datesUndo.datesChanged([courseId])
        outcome = .cleared
        await finish(using: model)
    }

    /// The Timeline's line about the last Save or Undo goes.
    public func dismissOutcome() {
        outcome = nil
    }

    /// Undo of a copy: the courses go back as they were, except one whose dates changed since
    /// (the facade leaves it). The Timeline's Undo button and Edit ▸ Undo both run it.
    public func undo(_ given: DatesOutcome.Given, using model: AppModel) async {
        // Once: the other way in to it goes too.
        model.datesUndo.datesChanged(Set(given.applied))
        let restored: [String]
        do throws(PageLampFailure) {
            restored = try await model.service.restoreCourseDates(replaced: given.replaced)
        } catch {
            outcome = .undoFailed
            await model.refresh()
            return
        }
        let left = given.replaced.map(\.courseId).filter { !restored.contains($0) }
        draft?.offerAgain(restored)
        // The line comes with the pages: the courses read again first.
        await model.refresh()
        outcome = .undone(restored: restored.count, left: left.map { given.names[$0] ?? $0 })
        if let draft { await list(draft, using: model) }
    }

    // MARK: - Private

    private func clearMessages() {
        problem = nil
        halfBreak = nil
        saveFailure = nil
        applyFailure = nil
    }

    /// Everything went through: the form closes and the course is read again.
    private func finish(using model: AppModel) async {
        draft = nil
        await model.refresh()
    }

    /// The dates are saved but not given on: the form shows them as saved now, with the courses
    /// still ticked and the message, so Save can give them again.
    private func reopen(keeping old: CourseDatesDraft, using model: AppModel) async {
        await model.refresh()
        let timeline: CourseTimeline
        do throws(PageLampFailure) {
            timeline = try await model.service.courseTimeline(course: courseId)
        } catch {
            return
        }
        let draft = CourseDatesDraft(timeline: timeline, keeping: old)
        self.draft = draft
        await list(draft, using: model)
    }

    /// Lists the other courses of the session for `draft` (if it is still the form's).
    private func list(_ draft: CourseDatesDraft, using model: AppModel) async {
        do throws(PageLampFailure) {
            let courses = try await model.service.sessionCourses(course: courseId)
            guard self.draft === draft else { return }
            draft.listed(courses)
        } catch {
            guard self.draft === draft else { return }
            draft.listingFailed()
        }
    }

    private func registerUndo(_ given: DatesOutcome.Given, on manager: UndoManager?, using model: AppModel) {
        let name = model.menuL10n.plural("mac.course.dates.undoApply", count: given.applied.count)
        model.datesUndo.register(courses: Set(given.applied), on: manager, name: name) { [weak self, weak model] in
            guard let self, let model else { return }
            Task { await self.undo(given, using: model) }
        }
    }
}

/// What the last Save, Clear or Undo did, as the Timeline says it.
public enum DatesOutcome: Equatable, Sendable {
    /// What a copy did: the courses that got the dates, by name, and those skipped with why.
    public struct Given: Equatable, Sendable {
        /// A reason and the courses it kept the dates from, in the facade's order.
        public struct Skipped: Equatable, Sendable {
            public let reason: ApplySkipReason
            public let courses: [String]
        }

        public let applied: [String]
        public let replaced: [ReplacedDates]
        public let skipped: [Skipped]
        /// Course id → code (or name), for the lines.
        public let names: [String: String]
        /// Its Undo in `DatesUndoRegistry`: offered while `isLive`.
        public let undoId: Int

        init(report: ApplyDatesReport, names: [String: String], undoId: Int) {
            self.undoId = undoId
            applied = report.applied
            replaced = report.replaced
            self.names = names
            var skipped: [Skipped] = []
            for item in report.skipped {
                guard let name = names[item.courseId] else { continue }
                if let index = skipped.firstIndex(where: { $0.reason == item.reason }) {
                    skipped[index] = Skipped(reason: item.reason, courses: skipped[index].courses + [name])
                } else {
                    skipped.append(Skipped(reason: item.reason, courses: [name]))
                }
            }
            self.skipped = skipped
        }
    }

    /// Saved here, given to no other course: none ticked, or each left out (why, per reason).
    case saved([Given.Skipped])
    /// Saved here and given to other courses: Undo is offered.
    case given(Given)
    /// Nothing saved here and no course got the dates: why, per reason.
    case notGiven([Given.Skipped])
    case cleared
    /// Undo: how many courses are back, and those left as they are (by name).
    case undone(restored: Int, left: [String])
    case undoFailed
}

/// The Undo of each copy of dates: the Timeline's button, and Edit ▸ Undo on the main window's
/// UndoManager. An Undo goes once the dates of any of its courses change again, from any course
/// page: it would restore over newer dates.
@Observable @MainActor
public final class DatesUndoRegistry {
    /// One Undo: the courses it puts back.
    final class Entry {
        let id: Int
        let courses: Set<String>
        weak var manager: UndoManager?

        init(id: Int, courses: Set<String>, manager: UndoManager?) {
            self.id = id
            self.courses = courses
            self.manager = manager
        }
    }

    private var entries: [Entry] = []
    /// The id the next Undo gets.
    public private(set) var nextId = 0

    public init() {}

    /// Registers `undo` under `name` ("Apply Dates to 3 Courses": the menu says "Undo …").
    func register(courses: Set<String>, on manager: UndoManager?, name: String, undo: @escaping @MainActor () -> Void) {
        let entry = Entry(id: nextId, courses: courses, manager: manager)
        nextId += 1
        entries.append(entry)
        guard let manager else { return }
        manager.registerUndo(withTarget: entry) { [weak self] entry in
            MainActor.assumeIsolated {
                self?.entries.removeAll { $0 === entry }
                undo()
            }
        }
        manager.setActionName(name)
    }

    /// Whether the Undo with this id can still run.
    public func isLive(_ id: Int) -> Bool {
        entries.contains { $0.id == id }
    }

    /// The dates of `courses` changed: an Undo that would put any of them back goes.
    public func datesChanged(_ courses: Set<String>) {
        let stale = entries.filter { !$0.courses.isDisjoint(with: courses) }
        for entry in stale {
            entry.manager?.removeAllActions(withTarget: entry)
        }
        entries.removeAll { entry in stale.contains { $0 === entry } }
    }

    /// The courses each Undo still registered puts back (tests).
    public var registered: [Set<String>] { entries.map(\.courses) }
}
