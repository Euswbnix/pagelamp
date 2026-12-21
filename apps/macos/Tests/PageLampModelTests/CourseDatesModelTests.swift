// The course dates the student sets (M-B): the check of dates kept from version 0.1, and the
// mock's same-session answers the dates form relies on.

import Foundation
import Testing
import PageLampKit
@testable import PageLampModel

@MainActor
private func summary(_ model: AppModel, _ code: String) throws -> CourseSummary {
    try #require(model.courses.first { $0.course.code == code })
}

@MainActor
@Suite("Course dates")
struct CourseDatesModelTests {
    @Test("dates kept from 0.1 ask to be checked once; confirming them ends it")
    func checkLegacyDates() async throws {
        let (model, mock) = makeModel()
        await model.refresh()
        let course = try summary(model, "DEMO101")
        #expect(!CourseDatesModel.asksToCheck(course.timeline.term))

        try await mock.keepLegacyDates(course: "DEMO101", start: "2026-09-08", end: "2026-12-04")
        await model.refresh()
        #expect(CourseDatesModel.asksToCheck(try summary(model, "DEMO101").timeline.term))

        let dates = CourseDatesModel(courseId: course.course.id)
        #expect(await dates.confirmDates(using: model))
        #expect(dates.confirmFailure == nil)
        let confirmed = try summary(model, "DEMO101").timeline.term
        #expect(!CourseDatesModel.asksToCheck(confirmed))
        #expect(confirmed.studentStart == "2026-09-08")
        #expect(confirmed.studentEnd == "2026-12-04")
    }

    @Test("a calendar of the course's own never asks: those dates don't count its weeks")
    func ownCalendarNeverAsks() {
        let term = TermResolution(
            weekOneMonday: "2026-09-07", teaching: [], breaks: [], examsEnd: nil, anchor: .studentConfirmed,
            anchorConfidence: .high, anchorOrigin: .scan, aiLabel: nil, outerFrame: nil, notUsed: [],
            studentStart: "2026-09-08", studentEnd: nil, studentDatesConfirmed: false, ownCalendar: true
        )
        #expect(!CourseDatesModel.asksToCheck(term))
    }

    @Test("a failed confirmation says why and keeps the prompt")
    func confirmFails() async throws {
        let (model, _) = makeModel()
        await model.refresh()
        let dates = CourseDatesModel(courseId: "no-such-course")
        #expect(!(await dates.confirmDates(using: model)))
        #expect(dates.confirmFailure?.kind == .notFound)
        #expect(!dates.confirming)
    }

    @Test("the mock's session: the other current courses; a copy gives them the dates and undo takes them back")
    func sessionCopyAndUndo() async throws {
        let (model, mock) = makeModel()
        await model.refresh()
        let from = try summary(model, "DEMO101").course.id
        let to = try summary(model, "DEMO205").course.id
        let session = try await mock.sessionCourses(course: from)
        #expect(session.courses.contains { $0.courseId == to })
        #expect(!session.courses.contains { $0.courseId == from })

        // Only the student's own dates are given.
        let refused = try await mock.applyCourseDatesTo(from: from, to: [to])
        #expect(refused.applied.isEmpty)
        #expect(refused.skipped.map(\.reason) == [.noDates])

        _ = try await mock.setCourseDates(course: from, dates: CourseDatesInput(
            firstClass: "2026-09-08", firstWeekNumber: 1, lastClass: "2026-12-04", examsEnd: nil,
            finalExamOn: nil, noFinalExam: false, breaks: [], secondSegment: nil
        ))
        let report = try await mock.applyCourseDatesTo(from: from, to: [to])
        #expect(report.applied == [to])
        await model.refresh()
        #expect(try summary(model, "DEMO205").timeline.term.studentStart == "2026-09-08")

        #expect(try await mock.restoreCourseDates(replaced: report.replaced) == [to])
        await model.refresh()
        #expect(try summary(model, "DEMO205").timeline.term.studentStart == nil)
    }
}
