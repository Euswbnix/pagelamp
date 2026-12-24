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
    /// Counts the confirmations that failed: VoiceOver hears the same failure again.
    public private(set) var confirmFailures = 0

    /// The form's fields while its sheet is shown; nil when it is closed.
    public private(set) var draft: CourseDatesDraft?
    /// The proposal whose dates the form edits ("Edit…" on its card); nil: the course's own dates.
    public private(set) var editedProposal: Int64?
    /// The course's timeline is being read for the form. The form may show already, over the
    /// course list's dates; Save and Clear wait until the read is done.
    public private(set) var opening = false
    /// Why the form couldn't be read to open (said on the course page).
    public private(set) var openFailure: PageLampFailure?
    /// Counts the failures to open: VoiceOver hears the same one again.
    public private(set) var openFailures = 0
    /// A Save or a Clear is on its way: the form takes one at a time.
    public private(set) var saving = false
    /// What the form says is wrong before sending anything (`calendar.form2.<name>`).
    public private(set) var problem: DatesFormProblem?
    /// For `needsBreakDates`: the row and which of its fields.
    public private(set) var halfBreak: DatesFormHalfBreak?
    /// The save (or clear) failed: nothing was given to the other courses.
    public private(set) var saveFailure: PageLampFailure?
    /// The dates are saved here, but giving them to the other courses failed: said while the
    /// dates in force are those it was said for, and (the sheet checks) while they are the
    /// student's own.
    public private(set) var applyFailure: PageLampFailure?
    /// Counts what the form said (a problem, a failure): VoiceOver hears the same words again and
    /// the focus goes back to a date still missing.
    public private(set) var formSaid = 0
    /// What the last Save or Undo did, for the course page's line (nil once dismissed).
    public private(set) var outcome: DatesOutcome?
    /// Counts the outcomes said: VoiceOver hears the same one again.
    public private(set) var outcomeSaid = 0
    /// An Undo of a copy is on its way.
    public private(set) var undoing = false

    /// The dates in force (as the form's fields) that `applyFailure` was said for.
    @ObservationIgnored private var applyFailedFor: DatesFormFields?
    /// The read that opens the form: Cancel, or leaving the course, stops it.
    @ObservationIgnored private var openTask: Task<Void, Never>?
    @ObservationIgnored private var openSerial = 0
    /// The dates in force changed while a Save or a Clear was on its way: followed once it's done.
    @ObservationIgnored private var followLater = false

    private let proposals: CourseProposalsModel

    /// `proposals`: the page's, whose dates the form can edit (tests of the form alone leave it out).
    public init(courseId: String, proposals: CourseProposalsModel? = nil) {
        self.courseId = courseId
        self.proposals = proposals ?? CourseProposalsModel(courseId: courseId)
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
            confirmFailures += 1
            return false
        }
        model.datesUndo.datesChanged([courseId])
        await model.refresh()
        return true
    }

    // MARK: - The form

    /// "Set Term Dates…", "Edit Dates…": shows the form at once over the course's timeline as
    /// the course list has it (read with it moments ago), reads the course's timeline, and
    /// follows it if it differs (as when the dates in force change); then lists the other
    /// courses of the session. Without the course in the list, the form shows once the read is
    /// in. One read at a time, none while saving, and no Save or Clear before it is done (the
    /// student saves over dates they have seen); `closeForm` or `cancelOpen` stops it. A failed
    /// read keeps the form open over the course list's dates, and without them leaves it closed
    /// (`openFailure`).
    public func showForm(using model: AppModel) {
        guard draft == nil, !opening, !saving else { return }
        clearMessages()
        openFailure = nil
        if let timeline = model.course(id: courseId)?.timeline {
            draft = CourseDatesDraft(timeline: timeline)
        }
        startRead(using: model)
    }

    /// "Edit…" on a proposal's card: the form over the proposal's dates with the student's answers
    /// in them (`over`), at once. What is typed is the student's own from then on: neither a change
    /// of the dates in force nor of the proposal starts it again.
    public func showForm(editing proposal: Int64, over form: DatesFormProposal, using model: AppModel) {
        guard draft == nil, !opening, !saving, let timeline = model.course(id: courseId)?.timeline else { return }
        clearMessages()
        openFailure = nil
        editedProposal = proposal
        draft = CourseDatesDraft(timeline: timeline, proposal: form)
    }

    /// `showForm`, until the form shows with the courses listed (tests, snapshots).
    public func openForm(using model: AppModel) async {
        showForm(using: model)
        await openTask?.value
    }

    /// The student left the course: a read still on its way opens nothing, and a form shown
    /// before it goes with it.
    public func cancelOpen() {
        if opening { draft = nil }
        openTask?.cancel()
        openTask = nil
        openSerial += 1
        opening = false
    }

    /// Closes the form without saving. The proposal it edited is read again: it stayed as it was
    /// while the form was open.
    public func closeForm(using model: AppModel? = nil) {
        guard !saving else { return }
        cancelOpen()
        draft = nil
        clearMessages()
        guard editedProposal != nil else { return }
        editedProposal = nil
        if let model { Task { await model.refresh() } }
    }

    /// The student changed the fields: what was said about them no longer holds.
    public func fieldsChanged() {
        clearMessages()
    }

    /// The dates in force changed while the form is open (a sync, a Clear or an Undo elsewhere,
    /// the CLI): as the desktop's, the form starts again from them. A break still there keeps its
    /// row; what was wrong with the dates typed before goes with them; a failed copy is said on
    /// while the dates are those it was said for. The same dates: only what the form says of them
    /// follows. While saving, it waits until the save is done. While the form's own read runs, that
    /// one starts again: begun before the change, it could bring the dates of before.
    public func follow(_ timeline: CourseTimeline, using model: AppModel) async {
        guard let draft, editedProposal == nil else { return }
        guard !saving else {
            followLater = true
            return
        }
        if opening { startRead(using: model) }
        await restart(draft, over: timeline, using: model)
    }

    /// Save: what the core's plan says, in its order (save or confirm here, then give the dates
    /// to the courses ticked). The form closes when all of it went through; it stays with the
    /// message when something didn't. Undo of what was given is registered on `undoManager`
    /// (the main window's). Nothing before the form's read is done (`opening`).
    public func save(using model: AppModel, undoManager: UndoManager?) async {
        guard let draft, !saving, !opening else { return }
        clearMessages()
        let plan = draft.submit()
        if let problem = plan.problem {
            self.problem = problem
            halfBreak = plan.halfBreak
            formSaid += 1
            return
        }
        if let proposal = editedProposal {
            if let dates = plan.dates { await save(dates, over: proposal, using: model) }
            return
        }
        guard plan.dates != nil || plan.confirm || plan.apply else { return }
        saving = true
        defer {
            saving = false
            catchUp(using: model)
        }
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
            formSaid += 1
            return
        }
        if saved { model.datesUndo.datesChanged([courseId]) }
        guard !targets.isEmpty else {
            say(.saved([]))
            await finish(using: model)
            return
        }
        let report: ApplyDatesReport
        do throws(PageLampFailure) {
            report = try await model.service.applyCourseDatesTo(from: courseId, to: targets.map(\.courseId))
        } catch {
            await copyFailed(error, from: draft, using: model)
            return
        }
        let names = Dictionary(targets.map { ($0.courseId, $0.code ?? $0.name) }, uniquingKeysWith: { first, _ in first })
        model.datesUndo.datesChanged(Set(report.applied))
        let given = DatesOutcome.Given(report: report, names: names, undoId: model.datesUndo.nextId)
        if !report.applied.isEmpty {
            registerUndo(given, on: undoManager, using: model)
            say(.given(given))
        } else if saved {
            // As the desktop: "Saved" when the dates were saved here, then why each course was
            // left out.
            say(.saved(given.skipped))
        } else {
            // Nothing saved and no course got them: why, unless the facade named no course.
            say(given.skipped.isEmpty ? nil : .notGiven(given.skipped))
        }
        draft.untick(report.applied)
        await finish(using: model)
    }

    /// Save of a proposal's form: the dates as the student's own, changed or not. Also where the
    /// proposal was decided elsewhere while they typed: then they are saved without it.
    private func save(_ dates: CourseDatesInput, over proposal: Int64, using model: AppModel) async {
        saving = true
        defer { saving = false }
        do throws(PageLampFailure) {
            do throws(PageLampFailure) {
                _ = try await model.service.saveProposalDates(proposalId: proposal, dates: dates)
            } catch {
                guard error.kind == .notFound else { throw error }
                _ = try await model.service.setCourseDates(course: courseId, dates: dates)
            }
        } catch {
            saveFailure = error
            formSaid += 1
            return
        }
        model.datesUndo.datesChanged([courseId])
        editedProposal = nil
        // The card goes and the page says so at once, whatever becomes of the read after it.
        proposals.settle(proposal)
        say(.proposalAccepted)
        await finish(using: model)
    }

    /// A line about a proposal, for the page (Accept, Dismiss).
    func said(_ outcome: DatesOutcome) {
        say(outcome)
    }

    /// "Clear my dates": back to the dates PageLamp finds. Closes the form. Nothing before the
    /// form's read is done (`opening`).
    public func clear(using model: AppModel) async {
        guard draft != nil, editedProposal == nil, !saving, !opening else { return }
        clearMessages()
        saving = true
        defer {
            saving = false
            catchUp(using: model)
        }
        do throws(PageLampFailure) {
            _ = try await model.service.setCourseDates(course: courseId, dates: nil)
        } catch {
            saveFailure = error
            formSaid += 1
            return
        }
        model.datesUndo.datesChanged([courseId])
        say(.cleared)
        await finish(using: model)
    }

    /// The course page's line about the last Save or Undo goes.
    public func dismissOutcome() {
        outcome = nil
    }

    /// The line saying the form couldn't open goes.
    public func dismissOpenFailure() {
        openFailure = nil
    }

    /// Undo of a copy: the courses go back as they were, except one whose dates changed since
    /// (the facade leaves it). The page's Undo button and Edit ▸ Undo both run it, once: a second
    /// click, or the button and ⌘Z, finds it gone.
    public func undo(_ given: DatesOutcome.Given, using model: AppModel) async {
        guard model.datesUndo.isLive(given.undoId) else { return }
        model.datesUndo.datesChanged(Set(given.applied))
        undoing = true
        defer { undoing = false }
        let restored: [String]
        do throws(PageLampFailure) {
            restored = try await model.service.restoreCourseDates(replaced: given.replaced)
        } catch {
            say(.undoFailed)
            await model.refresh()
            return
        }
        let left = given.replaced.map(\.courseId).filter { !restored.contains($0) }
        draft?.offerAgain(restored)
        // The line comes with the pages: the courses read again first.
        await model.refresh()
        say(restored.isEmpty && left.isEmpty
            ? nil
            : .undone(restored: restored.count, left: left.map { given.names[$0] ?? $0 }))
        if let draft { await list(draft, using: model) }
    }

    // MARK: - Private

    private func clearMessages() {
        problem = nil
        halfBreak = nil
        saveFailure = nil
        applyFailure = nil
        applyFailedFor = nil
    }

    /// A new line for the page (nil: none); said again by VoiceOver even when the same.
    private func say(_ outcome: DatesOutcome?) {
        self.outcome = outcome
        if outcome != nil { outcomeSaid += 1 }
    }

    /// Reads the course's timeline for the form; a read still on its way doesn't count any more.
    private func startRead(using model: AppModel) {
        openTask?.cancel()
        opening = true
        openSerial += 1
        let serial = openSerial
        openTask = Task { await read(serial, using: model) }
    }

    /// The read `startRead` started, unless the form was closed or the read started again since.
    private func read(_ serial: Int, using model: AppModel) async {
        let read: Result<CourseTimeline, PageLampFailure>
        do throws(PageLampFailure) {
            read = .success(try await model.service.courseTimeline(course: courseId))
        } catch {
            read = .failure(error)
        }
        guard serial == openSerial, !Task.isCancelled else { return }
        opening = false
        openTask = nil
        switch read {
        case .failure(let error):
            if let shown = draft {
                // Open over the course list's dates: it stays (Save says what the facade refuses).
                await list(shown, using: model)
            } else {
                openFailure = error
                openFailures += 1
            }
        case .success(let timeline):
            guard let shown = draft else {
                let draft = CourseDatesDraft(timeline: timeline)
                self.draft = draft
                await list(draft, using: model)
                return
            }
            if datesFormFields(term: timeline.term, proposal: shown.proposal) != shown.initial {
                await restart(shown, over: timeline, using: model)
                return
            } else {
                shown.reread(timeline)
            }
            await list(shown, using: model)
        }
    }

    /// Everything went through: the form closes and the course is read again.
    private func finish(using model: AppModel) async {
        draft = nil
        await model.refresh()
    }

    /// The dates are saved but not given on: the form starts again from the dates now in force,
    /// with the courses still ticked and the message (while those dates hold), so Save can give
    /// them again.
    private func copyFailed(_ error: PageLampFailure, from draft: CourseDatesDraft, using model: AppModel) async {
        await model.refresh()
        let timeline: CourseTimeline?
        do throws(PageLampFailure) {
            timeline = try await model.service.courseTimeline(course: courseId)
        } catch {
            // The course list just read has it too.
            timeline = model.course(id: courseId)?.timeline
        }
        applyFailure = error
        formSaid += 1
        guard let timeline, self.draft === draft else { return }
        applyFailedFor = datesFormFields(term: timeline.term, proposal: draft.proposal)
        await restart(draft, over: timeline, using: model)
    }

    /// `follow`: the form again from `timeline`'s dates when they differ from those it started
    /// from, else the same form over it.
    private func restart(_ draft: CourseDatesDraft, over timeline: CourseTimeline, using model: AppModel) async {
        let fields = datesFormFields(term: timeline.term, proposal: draft.proposal)
        guard fields != draft.initial else {
            draft.reread(timeline)
            return
        }
        let again = CourseDatesDraft(timeline: timeline, following: draft)
        self.draft = again
        problem = nil
        halfBreak = nil
        saveFailure = nil
        if applyFailedFor != fields {
            applyFailure = nil
            applyFailedFor = nil
        }
        await list(again, using: model)
    }

    /// A change of the dates in force that came during a Save or a Clear: followed now, from the
    /// course list as last read, if the form is still open.
    private func catchUp(using model: AppModel) {
        guard followLater else { return }
        followLater = false
        guard draft != nil, let timeline = model.course(id: courseId)?.timeline else { return }
        Task { await follow(timeline, using: model) }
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

/// What the last Save, Clear or Undo did, as the course page says it.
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
    /// A proposal was accepted (also after "Edit…"), or dismissed.
    case proposalAccepted
    case proposalDismissed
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

/// The Undo of each copy of dates: the course page's button, and Edit ▸ Undo on the main
/// window's UndoManager. An Undo goes once the dates of any of its courses change again, from any
/// course page or from outside (a proposal accepted, the CLI): it would restore over newer dates.
@Observable @MainActor
public final class DatesUndoRegistry {
    /// One Undo: the courses it puts back.
    final class Entry {
        let id: Int
        let courses: Set<String>
        weak var manager: UndoManager?
        /// Its courses' terms as the course list first read them after the copy.
        var terms: [String: TermResolution]?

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

    /// Registers `undo` under `name` ("Apply Dates to 3 Courses": the menu says "Undo …"), in a
    /// group of its own: it is registered after an await, outside the event's group.
    func register(courses: Set<String>, on manager: UndoManager?, name: String, undo: @escaping @MainActor () -> Void) {
        let entry = Entry(id: nextId, courses: courses, manager: manager)
        nextId += 1
        entries.append(entry)
        guard let manager else { return }
        manager.beginUndoGrouping()
        // The Undo itself drops the entry (`CourseDatesModel.undo`): run twice, it runs once.
        manager.registerUndo(withTarget: entry) { _ in
            MainActor.assumeIsolated { undo() }
        }
        manager.setActionName(name)
        manager.endUndoGrouping()
    }

    /// Whether the Undo with this id can still run.
    public func isLive(_ id: Int) -> Bool {
        entries.contains { $0.id == id }
    }

    /// The dates of `courses` changed: an Undo that would put any of them back goes.
    public func datesChanged(_ courses: Set<String>) {
        drop(entries.filter { !$0.courses.isDisjoint(with: courses) })
    }

    /// The course list was read again: an Undo goes once the term of one of its courses is no
    /// longer the one the list first read after the copy (changed from outside: a proposal
    /// accepted, the CLI, a sync). The facade would leave such a course; the menu no longer
    /// offers it.
    public func coursesRead(_ courses: [CourseSummary]) {
        let read = Dictionary(courses.map { ($0.course.id, $0.timeline.term) }, uniquingKeysWith: { first, _ in first })
        var stale: [Entry] = []
        for entry in entries {
            let terms = entry.courses.reduce(into: [String: TermResolution]()) { $0[$1] = read[$1] }
            if let before = entry.terms {
                if before != terms { stale.append(entry) }
            } else {
                entry.terms = terms
            }
        }
        drop(stale)
    }

    /// The courses each Undo still registered puts back (tests).
    public var registered: [Set<String>] { entries.map(\.courses) }

    private func drop(_ stale: [Entry]) {
        guard !stale.isEmpty else { return }
        for entry in stale {
            entry.manager?.removeAllActions(withTarget: entry)
        }
        entries.removeAll { entry in stale.contains { $0 === entry } }
    }
}
