// "This Week" grouping, ported from apps/desktop/src/features/courses/lib/thisWeek.ts: the M1
// fallback until the facade has `this_week(…)` (spec §2.8, §13 #2). The menu bar extra and
// reminders will read the same digest.

import Foundation
import PageLampKit

/// Deadlines and classes grouped by local calendar day, plus what the This Week page derives
/// from them (counts, the "Next up" deadline, today's plan).
public struct ThisWeekDigest: Equatable, Sendable {
    /// One calendar day.
    public struct DayGroup: Equatable, Sendable, Identifiable {
        /// Calendar days from today: 0 = today, 1 = tomorrow.
        public var dayOffset: Int
        /// Midnight of that day (for the heading).
        public var day: Date
        /// Things that can be done (assignments, quizzes, exams, to-dos), soonest first.
        public var deadlines: [Deadline]
        /// Class meetings and other events: shown, but quieter than deadlines.
        public var classes: [Deadline]

        public var id: Int { dayOffset }
    }

    /// Calendar days covered: today and the following `days - 1` days.
    public static let days = 7
    /// What to ask the core for: one extra day, trimmed back to whole calendar days here (the
    /// core's window is "now + N × 24 h", which reaches into an eighth day).
    public static let fetchDaysAhead: UInt32 = UInt32(days + 1)
    /// With yesterday: what was due earlier today is still to do.
    public static let fetchDaysBack: UInt32 = 1

    public var groups: [DayGroup]
    /// Real deadlines in the window (class meetings don't count).
    public var dueCount: Int
    public var classCount: Int
    /// The earliest real deadline due within the next 24 hours (spec §6.5), if any.
    public var nextUp: Deadline?
    /// Plan items for today, in plan order.
    public var planToday: [StudyPlanItem]
    /// Plan items for today and the next two days (the page shows these; the rest folds away).
    public var planSoon: [StudyPlanItem]

    /// When a deadline is due, or when an event starts.
    public static func time(of deadline: Deadline) -> Date? {
        deadline.event.dueAt ?? deadline.event.startsAt
    }

    /// Whole calendar days from `now` to `date` in `calendar` (tomorrow = 1), for the words of a day.
    public static func dayOffset(of date: Date, from now: Date, calendar: Calendar) -> Int {
        let from = calendar.startOfDay(for: now)
        let to = calendar.startOfDay(for: date)
        return calendar.dateComponents([.day], from: from, to: to).day ?? 0
    }

    /// Where the core puts each row at `now` in `calendar`: its day, whether it is over and whether it
    /// can be done (`place_deadlines`, for every list alike).
    static func places(_ rows: [Deadline], kept: [KeptDeadline] = [], now: Date, calendar: Calendar) -> DeadlinePlaces {
        placeDeadlines(rows: rows, now: now, timeZone: calendar.timeZone.identifier, kept: kept)
    }

    /// Groups rows by local calendar day, soonest first. Those without a time are dropped; with `days`
    /// set only today and the following `days - 1` calendar days are kept, and with `toDo` only what
    /// isn't over nor shown as done.
    static func groupByDay(
        _ rows: [Deadline], places: DeadlinePlaces, calendar: Calendar, days: Int? = nil, toDo: Bool = false
    ) -> [DayGroup] {
        let timed = zip(rows, places.rows).enumerated()
            .compactMap { offset, row -> (offset: Int, deadline: Deadline, place: DeadlinePlace, at: Date, day: Int)? in
                guard let at = row.1.at, let day = row.1.day.map(Int.init) else { return nil }
                if let days, day < 0 || day >= days { return nil }
                if toDo, row.1.over || row.1.shownDone { return nil }
                return (offset, row.0, row.1, at, day)
            }
            // Stable: equal times keep their input order (like Array.prototype.sort).
            .sorted { $0.at == $1.at ? $0.offset < $1.offset : $0.at < $1.at }
        var groups: [Int: DayGroup] = [:]
        for row in timed {
            var group = groups[row.day] ?? DayGroup(dayOffset: row.day, day: calendar.startOfDay(for: row.at), deadlines: [], classes: [])
            if row.place.canBeDone { group.deadlines.append(row.deadline) } else { group.classes.append(row.deadline) }
            groups[row.day] = group
        }
        return groups.values.sorted { $0.dayOffset < $1.dayOffset }
    }

    public static func groupByDay(_ rows: [Deadline], now: Date, calendar: Calendar, days: Int? = nil) -> [DayGroup] {
        groupByDay(rows, places: places(rows, now: now, calendar: calendar), calendar: calendar, days: days)
    }

    /// How many deadlines in the groups are still to do: no classes, and none that is done though it
    /// keeps its place.
    public static func countDue(_ groups: [DayGroup]) -> Int {
        groups.reduce(0) { $0 + $1.deadlines.count { $0.done == nil } }
    }

    /// - Parameter kept: the rows ticked in this list since it was opened (`KeptDeadlines`).
    public init(
        deadlines: [Deadline],
        plan: StoredStudyPlan?,
        now: Date,
        calendar: Calendar,
        days: Int = ThisWeekDigest.days,
        kept: [KeptDeadline] = []
    ) {
        let places = Self.places(deadlines, kept: kept, now: now, calendar: calendar)
        groups = Self.groupByDay(deadlines, places: places, calendar: calendar, days: days, toDo: true)
        dueCount = Self.countDue(groups)
        classCount = groups.reduce(0) { $0 + $1.classes.count }
        let horizon = now.addingTimeInterval(24 * 60 * 60)
        nextUp = groups
            .flatMap(\.deadlines)
            .first { deadline in
                guard deadline.done == nil, let time = Self.time(of: deadline) else { return false }
                return time >= now && time <= horizon
            }
        let today = IsoDate.string(from: now, calendar: calendar)
        let soon = Set((0 ... 2).compactMap { offset in
            calendar.date(byAdding: .day, value: offset, to: calendar.startOfDay(for: now))
                .map { IsoDate.string(from: $0, calendar: calendar) }
        })
        let items = plan?.plan.items ?? []
        planToday = items.filter { $0.date == today }
        planSoon = items.filter { soon.contains($0.date) }
    }
}
