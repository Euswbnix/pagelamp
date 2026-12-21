// The course's dates as the student sets them (M-B): "Check this course's dates" for dates kept
// from version 0.1. Every rule is the core's: this model calls it and reads the course again.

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
        await model.refresh()
        return true
    }
}
