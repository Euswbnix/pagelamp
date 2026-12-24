// The Deadlines page (the desktop's DeadlinesPage): every deadline of the courses that show, what is still
// to do by day, then what is past and not ticked, and what is done. Where a row stands is the core's
// (`place_deadlines`). While the page shows, a refresh reads it too, so everything changes at once.

import Foundation
import Observation
import PageLampKit

@Observable @MainActor
public final class DeadlinesPageModel {
    /// Days ahead at first, and with "Show the Next 120 Days".
    public nonisolated static let days: UInt32 = 30
    public nonisolated static let moreDays: UInt32 = 120
    /// How far back done and missed ones are listed.
    public nonisolated static let daysBack: UInt32 = 14

    public struct Content: Equatable, Sendable {
        /// The day the rows were placed for ("YYYY-MM-DD"), and how many days ahead they reach.
        public let today: String
        public let days: UInt32
        /// Still to do, by day, soonest first.
        public let open: [ThisWeekDigest.DayGroup]
        /// Due before today and not ticked, latest first.
        public let past: [Deadline]
        /// Done, latest first.
        public let done: [Deadline]
        /// How many are to do: one ticked just now isn't, though it keeps its place.
        public let toDo: Int

        /// Nothing in any of the lists.
        public var isEmpty: Bool { open.isEmpty && past.isEmpty && done.isEmpty }
    }

    public private(set) var content: CourseLoadable<Content> = .loading
    /// Each course's final exam or exam period in the next 30 days. Its failure leaves the deadlines alone.
    public private(set) var exams: CourseLoadable<[ExamAhead]> = .loading
    /// "Save as Calendar File…".
    @ObservationIgnored public let file = CalendarFileModel()
    /// Why the last read failed, while the rows from before it stand (`content` says so itself without any).
    public private(set) var failure: PageLampFailure?
    /// How many days ahead the student asked for; the rows may still be on their way.
    public private(set) var asked = DeadlinesPageModel.days
    /// Past and Not Ticked, and Done, are folded each time the page opens.
    public var showsPast = false
    public var showsDone = false
    /// The rows ticked since the page was opened keep their place. One object for good: the rows hold it.
    @ObservationIgnored public let kept = KeptDeadlines()

    /// Whether the page is on screen: only then does a refresh read it.
    @ObservationIgnored private(set) var isShown = false
    /// The rows as read, and how many ticks had been saved by then.
    @ObservationIgnored private var rows: (list: [Deadline], days: UInt32, saves: Int)?
    @ObservationIgnored private var reads = 0

    init() {}

    public var isLoadingMore: Bool { content.value.map { $0.days < asked } ?? false }

    /// The page opens: 30 days again, and what was ticked last time goes to its place at once, from what
    /// was read then; then it is read again.
    public func open(using model: AppModel) async {
        isShown = true
        asked = Self.days
        (showsPast, showsDone) = (false, false)
        kept.clear()
        if rows != nil { place(using: model) }
        await load(using: model)
    }

    public func close() {
        isShown = false
        file.reset()
    }

    public func showMore(using model: AppModel) async {
        guard asked < Self.moreDays else { return }
        asked = Self.moreDays
        await load(using: model)
    }

    /// Reads the page by itself (it opens, more days, Try Again).
    public func load(using model: AppModel) async {
        land(await read(using: model), using: model)
    }

    struct Read: Sendable {
        let number: Int
        let days: UInt32
        let saves: Int
        let result: Result<[Deadline], PageLampFailure>
        let exams: Result<[ExamAhead], PageLampFailure>
    }

    func read(using model: AppModel) async -> Read {
        reads += 1
        let (number, days, saves, service) = (reads, asked, model.deadlineMarks.saves, model.service)
        async let list = AppModel.load { () async throws(PageLampFailure) in
            try await service.listDeadlines(course: nil, daysAhead: days, daysBack: Self.daysBack)
        }
        async let exams = AppModel.load { () async throws(PageLampFailure) in try await service.examsAhead(withinDays: Self.days) }
        return await Read(number: number, days: days, saves: saves, result: list, exams: exams)
    }

    /// Shows what was read, unless a later read began meanwhile. A failure leaves the rows that are there:
    /// they were right a moment ago, but for what was ticked since (`DeadlineMarks.current`).
    func land(_ read: Read, using model: AppModel) {
        defer { place(using: model) }
        guard read.number == reads else { return }
        let exams: CourseLoadable<[ExamAhead]> = switch read.exams {
        case .success(let rows): .loaded(rows)
        case .failure(let failure): .failed(failure)
        }
        if self.exams != exams { self.exams = exams }
        switch read.result {
        case .success(let list):
            if failure != nil { failure = nil }
            rows = (list, read.days, read.saves)
        case .failure(let failure):
            guard let rows else {
                content = .failed(failure)
                return
            }
            // "Show the Next 120 Days" can be pressed again.
            asked = min(asked, rows.days)
            self.failure = failure
        }
    }

    /// Another data source.
    func reset() {
        reads += 1
        rows = nil
        failure = nil
        kept.clear()
        asked = Self.days
        content = .loading
        exams = .loading
        file.reset()
    }

    private func place(using model: AppModel) {
        guard let rows else { return }
        let (now, calendar) = (model.clock(), model.calendar)
        let current = model.deadlineMarks.current(rows.list, readAt: rows.saves)
        let places = placeDeadlines(rows: current, now: now, timeZone: calendar.timeZone.identifier, kept: kept.rows)
        let days = min(rows.days, asked)
        func list(_ positions: [UInt32]) -> [Int] {
            positions.map(Int.init).filter { (places.rows[$0].day ?? 0) <= Int64(days) }
        }
        var open: [ThisWeekDigest.DayGroup] = []
        for position in list(places.open) {
            guard let day = places.rows[position].day.map(Int.init), let at = places.rows[position].at else { continue }
            if open.last?.dayOffset != day {
                open.append(.init(dayOffset: day, day: calendar.startOfDay(for: at), deadlines: [], classes: []))
            }
            open[open.count - 1].deadlines.append(current[position])
        }
        let toDo = list(places.open + places.done).count { current[$0].done == nil && !places.rows[$0].over }
        let content = Content(
            today: IsoDate.string(from: now, calendar: calendar), days: days, open: open,
            past: list(places.past).map { current[$0] }, done: list(places.done).map { current[$0] }, toDo: toDo
        )
        if self.content.value != content { self.content = .loaded(content) }
    }
}
