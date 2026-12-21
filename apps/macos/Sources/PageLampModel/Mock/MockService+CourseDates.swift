// The course dates calls (M-B): saving the dates form, the other courses of the session, copying
// dates to them and undoing that. Like the facade's answers in shape, not its rules: the mock
// keeps the student's dates as given, counts no weeks from them, and leaves the course's week as
// the fixture has it.

import Foundation
import PageLampKit

extension MockService {
    public func sessionCourses(course reference: String) async throws(PageLampFailure) -> SessionCourses {
        await respond("sessionCourses")
        let course = db.courses[try courseIndex(reference)]
        // The mock's session: the other courses of the same enrollment state (current or past).
        let others = db.courses.filter {
            $0.course.id != course.course.id && $0.course.enrollmentActive == course.course.enrollmentActive
        }
        return SessionCourses(
            session: "20269", campus: 1, courses: others.map(Self.sessionCourse)
        )
    }

    public func applyCourseDatesTo(from: String, to: [String]) async throws(PageLampFailure) -> ApplyDatesReport {
        await respond("applyCourseDatesTo")
        let source = db.courses[try courseIndex(from)]
        let term = source.timeline.term
        guard term.studentStart != nil || term.ownCalendar else {
            return ApplyDatesReport(
                applied: [], skipped: to.map { SkippedCourse(courseId: $0, reason: .noDates) }, replaced: []
            )
        }
        var applied: [String] = []
        var skipped: [SkippedCourse] = []
        var replaced: [ReplacedDates] = []
        for id in to {
            guard let index = db.courses.firstIndex(where: { $0.course.id == id }) else {
                skipped.append(SkippedCourse(courseId: id, reason: .unknownCourse))
                continue
            }
            let before = db.courses[index].timeline.term
            if id == source.course.id {
                skipped.append(SkippedCourse(courseId: id, reason: .fromCourse))
            } else if before.ownCalendar && !before.copiedCalendar {
                skipped.append(SkippedCourse(courseId: id, reason: .ownCalendar))
            } else {
                replaced.append(ReplacedDates(
                    courseId: id, start: before.studentStart, end: before.studentEnd,
                    legacy: !before.studentDatesConfirmed, copiedFrom: before.copiedCalendar ? from : nil,
                    given: GivenDates(from: source.course.id, start: term.studentStart, end: term.studentEnd, calendarId: nil)
                ))
                db.courses[index].timeline = db.courses[index].timeline.replacing(term: term.copied())
                applied.append(id)
            }
        }
        return ApplyDatesReport(applied: applied, skipped: skipped, replaced: replaced)
    }

    public func restoreCourseDates(replaced: [ReplacedDates]) async throws(PageLampFailure) -> [String] {
        await respond("restoreCourseDates")
        var restored: [String] = []
        for item in replaced {
            guard let index = db.courses.firstIndex(where: { $0.course.id == item.courseId }) else { continue }
            let now = db.courses[index].timeline.term
            // Like the facade: dates changed since the copy stay.
            guard now.studentStart == item.given?.start, now.studentEnd == item.given?.end else {
                continue
            }
            let course = db.courses[index].course
            let term = MockCalendar.term(for: course, calendar: calendar, studentStart: item.start, studentEnd: item.end)
            // Dates kept from version 0.1 go back unconfirmed, as they were.
            db.courses[index].timeline = db.courses[index].timeline.replacing(term: item.legacy ? term.unconfirmed() : term)
            restored.append(item.courseId)
        }
        return restored
    }

    /// `setCourseDates`: the dates as the student's calendar, or (nil) back to the synced ones.
    func savedDates(_ index: Int, _ dates: CourseDatesInput?) {
        let course = db.courses[index].course
        let term = dates.map { db.courses[index].timeline.term.saving($0, calendar: calendar) }
            ?? MockCalendar.term(for: course, calendar: calendar)
        db.courses[index].timeline = db.courses[index].timeline.replacing(term: term)
    }

    /// `confirmCourseDates`: dates kept from version 0.1 become the student's confirmed ones.
    func confirmedDates(_ index: Int) {
        let term = db.courses[index].timeline.term
        guard !term.studentDatesConfirmed else { return }
        db.courses[index].timeline = db.courses[index].timeline.replacing(term: MockCalendar.term(
            for: db.courses[index].course, calendar: calendar,
            studentStart: term.studentStart, studentEnd: term.studentEnd
        ))
    }

    /// Gives a course first and last days kept from version 0.1 that the student never confirmed
    /// (the "Check this course's dates" prompt; tests and snapshots).
    public func keepLegacyDates(course reference: String, start: String, end: String?) throws(PageLampFailure) {
        let index = try courseIndex(reference)
        let course = db.courses[index].course
        let kept = MockCalendar.term(for: course, calendar: calendar, studentStart: start, studentEnd: end)
        db.courses[index].timeline = db.courses[index].timeline.replacing(term: kept.unconfirmed())
    }

    private static func sessionCourse(_ course: MockCourse) -> SessionCourse {
        let term = course.timeline.term
        return SessionCourse(
            courseId: course.course.id, name: course.course.name, code: course.course.code,
            hidden: course.course.hidden, ownDates: term.studentStart != nil || term.studentEnd != nil,
            studentStart: term.studentStart, studentEnd: term.studentEnd,
            ownCalendar: term.ownCalendar && !term.copiedCalendar,
            weekOneMonday: term.weekOneMonday, anchor: term.anchor
        )
    }
}

extension MockCalendar {
    /// A course's term as the mock resolves it: the synced first and last day (Canvas's term, a
    /// folder's course.toml), with the student's own first and last day over them when given.
    static func term(
        for course: Course, calendar: Calendar, studentStart: String? = nil, studentEnd: String? = nil
    ) -> TermResolution {
        let first = studentStart ?? course.termStart
        guard let first else { return unresolvedTerm }
        let last = studentEnd ?? course.termEnd
        let own = studentStart != nil || studentEnd != nil
        let anchor: TermAnchorSource = own
            ? .studentConfirmed
            : course.sourceId.hasPrefix("canvas:") ? .lmsTerm : .folderConfig
        return TermResolution(
            weekOneMonday: monday(of: first, calendar: calendar),
            teaching: [TeachingSegment(firstClass: first, lastClass: last, firstWeekNumber: 1)],
            breaks: [], examsEnd: nil, anchor: anchor, anchorConfidence: own ? .high : .medium,
            anchorOrigin: own ? .user : nil, aiLabel: nil, outerFrame: nil, notUsed: [],
            studentStart: studentStart, studentEnd: studentEnd
        )
    }

    /// The Monday of the week `day` is in ("YYYY-MM-DD").
    static func monday(of day: String, calendar: Calendar) -> String {
        guard let date = IsoDate.date(from: day, calendar: calendar) else { return day }
        let weekday = calendar.component(.weekday, from: date)
        let back = (weekday + 5) % 7
        let monday = calendar.date(byAdding: .day, value: -back, to: date) ?? date
        return IsoDate.string(from: monday, calendar: calendar)
    }
}

extension TermResolution {
    /// The dates form's dates as the student's calendar (the mock keeps them as given).
    func saving(_ dates: CourseDatesInput, calendar: Calendar) -> TermResolution {
        var teaching: [TeachingSegment] = []
        if let first = dates.firstClass {
            teaching.append(TeachingSegment(
                firstClass: first, lastClass: dates.lastClass, firstWeekNumber: dates.firstWeekNumber ?? 1
            ))
        }
        if let second = dates.secondSegment {
            let continued = (teaching.first?.firstWeekNumber ?? 1) + 13
            teaching.append(TeachingSegment(
                firstClass: second.firstClass, lastClass: second.lastClass,
                firstWeekNumber: second.firstWeekNumber ?? (second.restartNumbering ? 1 : continued)
            ))
        }
        let finalExam = dates.noFinalExam ? nil : (dates.finalExamOn ?? finalExamOn)
        return TermResolution(
            weekOneMonday: dates.firstClass.map { MockCalendar.monday(of: $0, calendar: calendar) },
            teaching: teaching,
            breaks: dates.breaks.map {
                CalendarBreak(kind: $0.kind, span: DateSpan(start: $0.start, end: $0.end), numbered: $0.numbered, label: $0.label ?? "")
            },
            examsEnd: dates.examsEnd, finalExamOn: finalExam, anchor: .studentConfirmed, anchorConfidence: .high,
            anchorOrigin: .user, aiLabel: nil, outerFrame: nil, notUsed: [],
            studentStart: dates.firstClass, studentEnd: teaching.last?.lastClass,
            studentDatesConfirmed: true, ownCalendar: true, copiedCalendar: false
        )
    }

    /// The same dates, kept from version 0.1 and never confirmed.
    func unconfirmed() -> TermResolution {
        TermResolution(
            weekOneMonday: weekOneMonday, teaching: teaching, breaks: breaks, examsEnd: examsEnd,
            finalExamOn: finalExamOn, anchor: anchor, anchorConfidence: anchorConfidence,
            anchorOrigin: .legacy, aiLabel: aiLabel, outerFrame: outerFrame, notUsed: notUsed,
            studentStart: studentStart, studentEnd: studentEnd,
            studentDatesConfirmed: false, ownCalendar: false, copiedCalendar: false
        )
    }

    /// These dates as another course of the session gets them.
    func copied() -> TermResolution {
        TermResolution(
            weekOneMonday: weekOneMonday, teaching: teaching, breaks: breaks, examsEnd: examsEnd,
            finalExamOn: nil, anchor: .studentConfirmed, anchorConfidence: anchorConfidence,
            anchorOrigin: anchorOrigin, aiLabel: nil, outerFrame: outerFrame, notUsed: [],
            studentStart: studentStart, studentEnd: studentEnd,
            // A calendar is copied whole (and stays the other course's until saved there); else
            // the first and last day of classes.
            studentDatesConfirmed: true, ownCalendar: ownCalendar, copiedCalendar: ownCalendar
        )
    }
}

extension CourseTimeline {
    /// The same timeline with another term (records are immutable); the clue naming the dates
    /// used, and the Monday of week 1, follow it.
    func replacing(term: TermResolution) -> CourseTimeline {
        CourseTimeline(
            asOf: asOf, currentWeek: currentWeek, confidence: confidence, evidence: evidence,
            currentModuleIds: currentModuleIds, outsideTerm: outsideTerm, phase: phase,
            phaseConfidence: phaseConfidence, startsOn: startsOn, defaultWeek: defaultWeek,
            breakAfterWeek: breakAfterWeek, lastTeachingWeek: lastTeachingWeek,
            currentBreakKind: currentBreakKind, notesWeek: notesWeek, term: term, calendar: calendar,
            evidenceItems: MockCalendar.evidence(evidenceItems, for: term)
        )
    }
}

extension MockCalendar {
    /// The clues that name where the dates come from (one per timeline).
    static let datesClues: Set<String> = [
        "student_dates", "legacy_dates", "dates_copied_from", "lms_term_dates", "lms_course_dates",
        "folder_dates", "no_course_dates",
    ]

    /// `items` with the clue naming `term`'s dates in front and week 1's Monday from `term`.
    static func evidence(_ items: [EvidenceItem], for term: TermResolution) -> [EvidenceItem] {
        func item(_ code: String, _ params: KeyValuePairs<String, String>) -> EvidenceItem {
            EvidenceItem(code: code, params: params.map { EvidenceParam(key: $0.key, value: $0.value) })
        }
        let rest = items.filter { !datesClues.contains($0.code) }.map { clue in
            guard clue.code == "week_from_dates", let monday = term.weekOneMonday else { return clue }
            return EvidenceItem(code: clue.code, params: clue.params.map {
                $0.key == "monday" ? EvidenceParam(key: "monday", value: monday) : $0
            })
        }
        guard let first = term.teaching.first else { return [item("no_course_dates", [:])] + rest }
        // No last day: no "end" (the clue's words without one).
        let span: KeyValuePairs<String, String> = if let end = term.teaching.last?.lastClass {
            ["start": first.firstClass, "end": end]
        } else {
            ["start": first.firstClass]
        }
        let dates: EvidenceItem = switch term.anchor {
        case .studentConfirmed where !term.studentDatesConfirmed:
            item("legacy_dates", span)
        case .studentConfirmed:
            item("student_dates", span)
        case .lmsTerm:
            EvidenceItem(
                code: "lms_term_dates",
                params: [EvidenceParam(key: "term_name", value: "Demo Term")]
                    + span.map { EvidenceParam(key: $0.key, value: $0.value) }
            )
        default:
            item("folder_dates", span)
        }
        return [dates] + rest
    }
}
