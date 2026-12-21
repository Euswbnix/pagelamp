// The course dates form's fields while the student edits them (M-B1). Every rule is the core's
// (`dates_form_*`): what the fields start from, what Save offers and does, what it asks for
// first, and the dates it sends. This type only holds what is typed, in a shape SwiftUI can bind
// to (the core's records are immutable), and hands it to those calls.

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class CourseDatesDraft {
    /// A break's row. `id` keeps a row's controls (and focus) when another one is removed.
    public struct BreakRow: Identifiable, Equatable, Sendable {
        public let id: Int
        public var kind: BreakKind
        public var start: String?
        public var end: String?
        public var numbered: Bool
        public var label: String

        init(id: Int, _ row: DatesFormBreak) {
            self.id = id
            kind = row.kind
            start = row.start
            end = row.end
            numbered = row.numbered
            label = row.label
        }

        var record: DatesFormBreak {
            DatesFormBreak(kind: kind, start: start, end: end, numbered: numbered, label: label)
        }
    }

    /// The course's timeline the form is over (its term, its clues): the one it opened over,
    /// then the course's as it is read again while the dates stay the same.
    public private(set) var timeline: CourseTimeline
    /// A proposal the form edits instead of the course's dates (M-B2); nil for the course's own.
    public let proposal: DatesFormProposal?
    /// What the fields started as: "changed" and the numbers left as they were are measured
    /// against it.
    public let initial: DatesFormFields

    public var firstClass: String?
    /// The first week's number: 1, 0 ("Week 0"), or another the dates came with.
    public private(set) var firstWeekNumber: UInt32
    public var lastClass: String?
    public var examsEnd: String?
    public var finalExamOn: String?
    public private(set) var breaks: [BreakRow]
    public var hasSecondPart: Bool
    public var secondFirstClass: String?
    public var secondLastClass: String?
    public var restartNumbering: Bool
    /// The number the second part's first week came with (not a field of the form).
    private let secondWeekNumber: UInt32?
    private var nextBreakId: Int

    /// The other courses of the session ("Also use these dates in"); nil while not listed or
    /// when the listing failed (`sessionFailed`).
    public private(set) var session: SessionCourses?
    public private(set) var sessionFailed = false
    /// The courses ticked, by id. What the student chose stays when the listing is read again.
    public var chosen: Set<String> = []
    /// The courses listed before: one listed for the first time comes with its default.
    private var seen: Set<String> = []

    public init(timeline: CourseTimeline, proposal: DatesFormProposal? = nil) {
        self.timeline = timeline
        self.proposal = proposal
        let fields = datesFormFields(term: timeline.term, proposal: proposal)
        initial = fields
        firstClass = fields.firstClass
        firstWeekNumber = fields.firstWeekNumber
        lastClass = fields.lastClass
        examsEnd = fields.examsEnd
        finalExamOn = fields.finalExamOn
        breaks = fields.breaks.enumerated().map { BreakRow(id: $0.offset, $0.element) }
        hasSecondPart = fields.hasSecondPart
        secondFirstClass = fields.secondFirstClass
        secondLastClass = fields.secondLastClass
        restartNumbering = fields.restartNumbering
        secondWeekNumber = fields.secondWeekNumber
        nextBreakId = fields.breaks.count
    }

    /// The form again over other dates in force (`timeline`: saved here, a sync, a Clear or an
    /// Undo elsewhere), as the desktop's starts again from them: a break that is still there keeps
    /// its row (and the focus in it), and the courses listed and ticked stay.
    public convenience init(timeline: CourseTimeline, following old: CourseDatesDraft) {
        self.init(timeline: timeline, proposal: old.proposal)
        var free = old.breaks
        var next = old.nextBreakId
        breaks = breaks.map { row in
            if let at = free.firstIndex(where: { $0.start == row.start && $0.end == row.end }) {
                return BreakRow(id: free.remove(at: at).id, row.record)
            }
            defer { next += 1 }
            return BreakRow(id: next, row.record)
        }
        nextBreakId = next
        chosen = old.chosen
        seen = old.seen
        session = old.session
        sessionFailed = old.sessionFailed
    }

    /// The course read again with the same dates: what the form says of them follows it (a
    /// doubt, whether they are the student's own).
    func reread(_ timeline: CourseTimeline) {
        self.timeline = timeline
    }

    /// What the sheet watches for the student's edits: one draft's fields. Another draft (the
    /// form started again from the dates in force) is no edit of theirs.
    public struct Edit: Equatable {
        let draft: ObjectIdentifier
        let fields: DatesFormFields

        /// Whether going from `old` to this is the student's edit.
        public func isEdit(after old: Edit) -> Bool {
            draft == old.draft && fields != old.fields
        }
    }

    public var edit: Edit { Edit(draft: ObjectIdentifier(self), fields: fields) }

    /// The fields as the core takes them.
    public var fields: DatesFormFields {
        DatesFormFields(
            firstClass: firstClass, firstWeekNumber: firstWeekNumber, lastClass: lastClass,
            examsEnd: examsEnd, finalExamOn: finalExamOn, breaks: breaks.map(\.record),
            hasSecondPart: hasSecondPart, secondFirstClass: secondFirstClass,
            secondLastClass: secondLastClass, restartNumbering: restartNumbering,
            secondWeekNumber: secondWeekNumber
        )
    }

    /// What the form says and offers now.
    public var status: DatesFormStatus {
        datesFormStatus(timeline: timeline, proposal: proposal, fields: fields, initial: initial, others: others)
    }

    /// What Save does with the fields now, or what it asks for first.
    public func submit() -> DatesFormPlan {
        datesFormSubmit(timeline: timeline, proposal: proposal, fields: fields, initial: initial, others: others)
    }

    /// "The first week of classes is Week 0".
    public var weekZero: Bool {
        get { firstWeekNumber == 0 }
        set { firstWeekNumber = datesFormWeekZero(initial: initial, weekZero: newValue) }
    }

    /// Week 0 is offered at once where the dates came with one; else under More options.
    public var showsWeekZero: Bool { initial.firstWeekNumber == 0 }

    /// "Add a break": a new row, its days still to be set. Returns its id (its first field
    /// takes the focus).
    @discardableResult
    public func addBreak() -> Int {
        let id = nextBreakId
        nextBreakId += 1
        breaks.append(BreakRow(id: id, datesFormNewBreak()))
        return id
    }

    public func removeBreak(id: Int) {
        breaks.removeAll { $0.id == id }
    }

    /// Edits one row (the view binds each control through this).
    public func updateBreak(id: Int, _ change: (inout BreakRow) -> Void) {
        guard let index = breaks.firstIndex(where: { $0.id == id }) else { return }
        change(&breaks[index])
    }

    // ----- the other courses of the session -----

    /// A listing just read: a course listed for the first time comes ticked as the core says
    /// (never from a listing kept from before, which may predate a save or an Undo).
    public func listed(_ courses: SessionCourses) {
        for course in courses.courses where !seen.contains(course.courseId) {
            seen.insert(course.courseId)
            if datesFormTickedAtFirst(course: course) { chosen.insert(course.courseId) }
        }
        session = courses
        sessionFailed = false
    }

    /// The listing failed: these dates stay in this course.
    public func listingFailed() {
        sessionFailed = true
    }

    /// The courses the dates go to on Save: none while the listing failed, while the dates
    /// start late, for a proposal, or for a course with a calendar of its own.
    public var ticked: [SessionCourse] {
        guard proposal == nil, !sessionFailed, let session, !session.startsLate else { return [] }
        return session.courses.filter { chosen.contains($0.courseId) && datesFormCanTick(course: $0) }
    }

    public func canTick(_ course: SessionCourse) -> Bool {
        datesFormCanTick(course: course)
    }

    /// The courses that got the dates are unticked: nothing is left to give them.
    public func untick(_ courseIds: [String]) {
        chosen.subtract(courseIds)
    }

    /// After an Undo: these courses come with their default again from the next listing read
    /// (ticked when they have no dates of their own any more).
    public func offerAgain(_ courseIds: [String]) {
        seen.subtract(courseIds)
        chosen.subtract(courseIds)
    }

    private var others: DatesFormOthers {
        DatesFormOthers(ticked: UInt32(ticked.count), copyRefused: session?.copyRefused ?? false)
    }
}
