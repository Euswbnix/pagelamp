// The mock's exams ahead and calendar file (the Tauri mock's exams.ts and calendarExport.ts): from the
// calendars that proposals and the dates form put in force, with the facade's rules as far as they go.

import Foundation
import PageLampKit

extension MockService {
    public func examsAhead(withinDays: UInt32) async throws(PageLampFailure) -> [ExamAhead] {
        await respond("examsAhead")
        return exams(within: withinDays)
    }

    public func saveCalendarIcs(path: String, options: CalendarExportOptions) async throws(PageLampFailure) -> CalendarExport {
        await respond("saveCalendarIcs")
        let visible = db.courses.filter { !$0.course.hidden }
        let today = IsoDate.string(from: now(), calendar: calendar)
        let feeds = Set(db.sources.filter { $0.kind == .ical }.map(\.id))
        let chinese = options.locale == "zh-CN"
        var titles: [String] = []
        var (due, leftOut, exams, tasks): (UInt32, UInt32, UInt32, UInt32) = (0, 0, 0, 0)
        if options.deadlines {
            for row in deadlines(in: visible, daysAhead: 3650, daysBack: 0) where DeadlineCodes.canBeDone(row) && (row.done == nil || options.includeDone) {
                if feeds.contains(row.event.sourceId), !options.includeFeedEntries {
                    leftOut += 1
                } else {
                    titles.append([row.courseCode ?? row.courseName, row.event.title].compactMap(\.self).joined(separator: ": "))
                    due += 1
                }
            }
        }
        if options.exams {
            for exam in self.exams(within: .max) {
                let kind = switch exam.kind {
                case .finalExam: chinese ? "期末考试" : "Final exam"
                case .examPeriod: chinese ? "考试周" : "Exam period"
                case .examsEnd: chinese ? "考试结束" : "End of exams"
                }
                titles.append("\(exam.courseCode ?? exam.courseName): \(kind)")
                exams += 1
            }
        }
        if options.planTasks {
            for item in db.studyPlan?.plan.items ?? [] where item.date >= today && (!item.done || options.includeDone) {
                titles.append(item.title)
                tasks += 1
            }
        }
        let events = titles.map { "BEGIN:VEVENT\r\nSUMMARY:\($0)\r\nEND:VEVENT\r\n" }.joined()
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\(events)END:VCALENDAR\r\n"
        do {
            try Data(ics.utf8).write(to: URL(filePath: path), options: .atomic)
        } catch {
            throw PageLampFailure(kind: .internal, message: error.localizedDescription)
        }
        return CalendarExport(
            ics: ics, deadlines: due, exams: exams, planTasks: tasks, feedDeadlinesLeftOut: leftOut
        )
    }

    private func exams(within days: UInt32) -> [ExamAhead] {
        let today = IsoDate.string(from: now(), calendar: calendar)
        let order: [ExamAheadKind] = [.finalExam, .examPeriod, .examsEnd]
        return db.courses.filter { !$0.course.hidden && $0.course.enrollmentActive }
            .compactMap { exam(of: $0, today: today) }
            .filter { $0.daysLeft <= days }
            .sorted {
                ($0.daysLeft, order.firstIndex(of: $0.kind) ?? 0, $0.courseCode ?? $0.courseName)
                    < ($1.daysLeft, order.firstIndex(of: $1.kind) ?? 0, $1.courseCode ?? $1.courseName)
            }
    }

    /// The course's one row: its final exam from today on; without one its exam period until it ends. Where the
    /// student gave only the end of exams, that day alone; copied from another course, it is in doubt.
    private func exam(of course: MockCourse, today: String) -> ExamAhead? {
        let accepted = db.features.calendars.accepted[course.course.id]
        let term = course.timeline.term
        func row(_ kind: ExamAheadKind, _ start: String, _ end: String, inDoubt: Bool) -> ExamAhead? {
            guard end >= today else { return nil }
            let days = IsoDate.date(from: start, calendar: calendar).flatMap { first in
                calendar.dateComponents([.day], from: calendar.startOfDay(for: now()), to: first).day
            } ?? 0
            return ExamAhead(
                courseId: course.course.id, courseCode: course.course.code, courseName: course.course.name, kind: kind,
                startsOn: start, endsOn: end, daysLeft: UInt32(max(0, days)),
                state: start > today ? .upcoming : start == today ? .today : .running, inDoubt: inDoubt
            )
        }
        if let accepted, accepted.origin != .user {
            let inDoubt = accepted.inDoubt || accepted.stale
            if let day = accepted.calendar.finalExamOn { return row(.finalExam, day, day, inDoubt: inDoubt) }
            return accepted.calendar.examPeriod.flatMap { row(.examPeriod, $0.start, $0.end, inDoubt: inDoubt) }
        }
        guard term.ownCalendar else { return nil }
        if let day = term.finalExamOn { return row(.finalExam, day, day, inDoubt: false) }
        return term.examsEnd.flatMap { row(.examsEnd, $0, $0, inDoubt: term.copiedCalendar) }
    }
}
