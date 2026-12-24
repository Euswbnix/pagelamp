// The course detail page's data (spec §2.8, §3.2; M1 read-only): the overview (recent
// announcements), the displayed week's materials and the course's deadlines, each its own result
// so one failure never blanks the page (S14 section errors). They are read together and land in
// one change: a refresh reads them with the course list (`AppModel.shownCourse`), so a sync or a
// Save draws the page once, not once per answer.
//
// The page's section and week live in `CourseUIState` (AppModel, kept for the session); this
// model lives as long as the page does.

import Foundation
import Observation
import PageLampKit

/// One part of a page that loads on its own.
public enum CourseLoadable<Value: Sendable & Equatable>: Equatable, Sendable {
    case loading
    case loaded(Value)
    case failed(PageLampFailure)

    public var value: Value? {
        if case .loaded(let value) = self { return value }
        return nil
    }

    public var failure: PageLampFailure? {
        if case .failed(let failure) = self { return failure }
        return nil
    }
}

/// The inspector's sections (spec §2.6), in order. Cross-links ("AI Policy…", "Set Term
/// Dates…") open the inspector scrolled to one of them.
public enum CourseInspectorSection: String, CaseIterable, Hashable, Sendable {
    case aiPolicy
    /// Whether the course's materials may be shared with an AI service (where Explain is on).
    case materialSharing
    case courseMaterials
    case termDates
    case course
}

@Observable @MainActor
public final class CourseDetailModel {
    /// A request to show the inspector at a section. `serial` makes a repeated request for the
    /// same section observable (the student scrolled away and clicked again).
    public struct InspectorRequest: Equatable, Sendable {
        public let section: CourseInspectorSection
        public let serial: Int
    }

    public let courseId: String
    /// `course_overview`: recent announcements (the rest of the page uses the summary).
    public private(set) var overview: CourseLoadable<CourseOverview> = .loading
    /// `week_materials` of the displayed week. While another week loads, this keeps the previous
    /// one (shown dimmed) and `isLoadingWeek` is true.
    public private(set) var week: CourseLoadable<WeekMaterials> = .loading
    public private(set) var isLoadingWeek = false
    /// `list_deadlines(course, 14, 7)`, split into coming up and recently past.
    public private(set) var deadlines: CourseLoadable<CourseDeadlines> = .loading
    public private(set) var inspectorRequest: InspectorRequest?
    /// The Explain section (M3) while the student is on the course: kept across section switches
    /// (a run goes on), dropped when they leave.
    public private(set) var explain: ExplainModel?
    /// The course's dates as the student sets them (the dates form, and the page's line about it).
    public let dates: CourseDatesModel
    /// The dates proposed for the course, waiting on its Timeline (`course_calendar`).
    public let proposals: CourseProposalsModel
    @ObservationIgnored private var explainService = -1

    @ObservationIgnored private var weekGeneration = 0
    @ObservationIgnored private var overviewGeneration = 0
    @ObservationIgnored private var deadlinesGeneration = 0
    @ObservationIgnored private var calendarGeneration = 0
    /// The course list's summary the overview and deadlines on screen were read with: the page
    /// reads them again when it changes.
    @ObservationIgnored private var partsFor: CourseSummary?

    public init(courseId: String) {
        self.courseId = courseId
        self.proposals = CourseProposalsModel(courseId: courseId)
        self.dates = CourseDatesModel(courseId: courseId, proposals: proposals)
    }

    /// What one read of the page's parts found, for `land`. Each part keeps the generation it was
    /// read in: a part another read overtook since (the student stepped on, the data changed
    /// again) doesn't land.
    public struct Parts: Sendable {
        fileprivate var overview: (generation: Int, result: CourseLoadable<CourseOverview>)?
        fileprivate var deadlines: (generation: Int, result: CourseLoadable<CourseDeadlines>)?
        fileprivate var week: (generation: Int, result: CourseLoadable<WeekMaterials>)?
        fileprivate var calendar: (generation: Int, result: CourseLoadable<CourseCalendarView>)?
    }

    /// The page's task (the course's summary and the displayed week): reads what is out of date
    /// and lands it at once. Nothing when a refresh read the parts with this summary already;
    /// only the week for another week.
    public func load(for summary: CourseSummary, using model: AppModel) async {
        let requested = model.ui(for: courseId).selectedWeek
        let weekShown = week.value.map { $0.requestedWeek == requested } ?? false
        let data = summary != partsFor
        guard data || !weekShown else { return }
        let parts = await readParts(overviewAndDeadlines: data, using: model)
        land(parts, summary: summary, using: model)
    }

    /// Loads everything the page shows (snapshots and tests).
    public func loadAll(using model: AppModel) async {
        let parts = await readParts(overviewAndDeadlines: true, using: model)
        land(parts, summary: model.course(id: courseId), using: model)
    }

    /// Reads the parts (the week the course's `CourseUIState` selects, nil = the current week)
    /// without changing what is shown, except that a week other than the one on screen dims it
    /// while it loads.
    public func readParts(overviewAndDeadlines: Bool = true, using model: AppModel) async -> Parts {
        weekGeneration += 1
        let weekGeneration = self.weekGeneration
        // Only another week dims the one on screen: dimming for a reload of the same week
        // re-rendered the page twice for nothing.
        let requested = model.ui(for: courseId).selectedWeek
        if week.value?.requestedWeek != requested || week.value == nil { isLoadingWeek = true }
        guard overviewAndDeadlines else {
            return Parts(week: (weekGeneration, await readWeek(requested, using: model)))
        }
        overviewGeneration += 1
        deadlinesGeneration += 1
        calendarGeneration += 1
        let generations = (overview: overviewGeneration, deadlines: deadlinesGeneration, calendar: calendarGeneration)
        async let week = readWeek(requested, using: model)
        async let overview = readOverview(using: model)
        async let deadlines = readDeadlines(using: model)
        async let calendar = readCalendar(using: model)
        let read = await (week, overview, deadlines, calendar)
        return Parts(
            overview: (generations.overview, read.1),
            deadlines: (generations.deadlines, read.2),
            week: (weekGeneration, read.0),
            calendar: (generations.calendar, read.3)
        )
    }

    /// Shows what `parts` read, all in this one change, except the parts read again since.
    /// `summary`: the course list's summary they go with (nil: the course is gone).
    public func land(_ parts: Parts, summary: CourseSummary?, using model: AppModel) {
        if let read = parts.week, read.generation == weekGeneration {
            if let shown = read.result.value {
                model.ui(for: courseId).update(availableWeeks: shown.availableWeeks, currentWeek: shown.timeline.currentWeek)
            }
            week = read.result
            isLoadingWeek = false
        }
        var landed = false
        if let read = parts.overview, read.generation == overviewGeneration {
            overview = read.result
            landed = true
        }
        if let read = parts.deadlines, read.generation == deadlinesGeneration {
            deadlines = read.result
            landed = true
        }
        if let read = parts.calendar, read.generation == calendarGeneration {
            proposals.land(read.result, editing: dates.editedProposal, using: model)
        }
        if landed { partsFor = summary }
    }

    /// The week again (Try Again on its error).
    public func loadWeek(using model: AppModel) async {
        let parts = await readParts(overviewAndDeadlines: false, using: model)
        land(parts, summary: nil, using: model)
    }

    /// The overview again (Try Again on its error).
    public func loadOverview(using model: AppModel) async {
        overviewGeneration += 1
        let generation = overviewGeneration
        let result = await readOverview(using: model)
        guard generation == overviewGeneration else { return }
        overview = result
    }

    /// The deadlines again (Try Again on their error).
    public func loadDeadlines(using model: AppModel) async {
        deadlinesGeneration += 1
        let generation = deadlinesGeneration
        let result = await readDeadlines(using: model)
        guard generation == deadlinesGeneration else { return }
        deadlines = result
    }

    /// The proposed dates again (Try Again on their error).
    public func loadProposals(using model: AppModel) async {
        calendarGeneration += 1
        let generation = calendarGeneration
        let result = await readCalendar(using: model)
        guard generation == calendarGeneration else { return }
        proposals.land(result, editing: dates.editedProposal, using: model)
    }

    private func readWeek(_ requested: UInt32?, using model: AppModel) async -> CourseLoadable<WeekMaterials> {
        let service = model.service
        let courseId = self.courseId
        do throws(PageLampFailure) {
            return .loaded(try await service.weekMaterials(course: courseId, week: requested))
        } catch {
            return .failed(error)
        }
    }

    private func readOverview(using model: AppModel) async -> CourseLoadable<CourseOverview> {
        let service = model.service
        let courseId = self.courseId
        do throws(PageLampFailure) {
            return .loaded(try await service.courseOverview(course: courseId))
        } catch {
            return .failed(error)
        }
    }

    private func readDeadlines(using model: AppModel) async -> CourseLoadable<CourseDeadlines> {
        let service = model.service
        let courseId = self.courseId
        do throws(PageLampFailure) {
            let list = try await service.listDeadlines(
                course: courseId,
                daysAhead: CourseDeadlines.daysAhead,
                daysBack: CourseDeadlines.daysBack
            )
            return .loaded(CourseDeadlines(list, now: model.clock(), calendar: model.calendar))
        } catch {
            return .failed(error)
        }
    }

    private func readCalendar(using model: AppModel) async -> CourseLoadable<CourseCalendarView> {
        let service = model.service
        let courseId = self.courseId
        do throws(PageLampFailure) {
            return .loaded(try await service.courseCalendar(course: courseId))
        } catch {
            return .failed(error)
        }
    }

    /// The Explain section's model, made on first use (and again for a new service: Debug ▸
    /// Data Source, the live facade opening).
    public func explainModel(using model: AppModel) -> ExplainModel {
        if let explain, explainService == model.serviceGeneration { return explain }
        explain?.leave()
        let fresh = ExplainModel(courseId: courseId, service: model.service)
        explain = fresh
        explainService = model.serviceGeneration
        return fresh
    }

    /// The student left the course: a run in flight stops, and the section starts afresh next
    /// time (like the Tauri app's tab).
    public func leaveExplain() {
        explain?.leave()
        explain = nil
    }

    /// "Set Term Dates…" (the menu, the Timeline, the week, "Check this course's dates", the
    /// inspector's Term Dates): the dates form, as a sheet.
    public func showDatesForm(in model: AppModel) {
        dates.showForm(using: model)
    }

    /// "Edit…" on a proposal's card: the dates form over the proposal, with the answers in it.
    public func editProposal(_ card: ProposalCardModel, in model: AppModel) {
        guard card.work == nil else { return }
        dates.showForm(editing: card.id, over: card.card.form, using: model)
    }

    /// Accept on a proposal's card; the page's line says so.
    public func acceptProposal(_ card: ProposalCardModel, in model: AppModel) async {
        await proposals.accept(card, using: model) { dates.said(.proposalAccepted) }
    }

    public func dismissProposal(_ card: ProposalCardModel, in model: AppModel) async {
        await proposals.dismiss(card, using: model) { dates.said(.proposalDismissed) }
    }

    /// "AI Policy…", the AI status line: opens the inspector at `section`.
    public func showInspector(_ section: CourseInspectorSection, in model: AppModel) {
        model.inspectorShown = true
        inspectorRequest = InspectorRequest(section: section, serial: (inspectorRequest?.serial ?? 0) + 1)
    }
}

/// A course's deadlines as the Deadlines section shows them (spec §3.2, W3a): class meetings
/// are calendar events, not deadlines, so they are left out.
public struct CourseDeadlines: Equatable, Sendable {
    /// "Coming up": due today, also earlier today, and in the next 14 days.
    public static let daysAhead: UInt32 = 14
    /// "Recently past": due in the last 7 days.
    public static let daysBack: UInt32 = 7

    /// The day they were placed for ("YYYY-MM-DD"): the rows say "Today" and "Tomorrow" of it.
    public let today: String
    /// Soonest first.
    public let upcoming: [Deadline]
    /// Most recent first.
    public let past: [Deadline]

    /// Done ones stay in their place, ticked.
    public init(_ deadlines: [Deadline], now: Date, calendar: Calendar) {
        today = IsoDate.string(from: now, calendar: calendar)
        let rows = deadlines.filter { $0.event.kind != .classEvent }
        let dated = zip(rows, ThisWeekDigest.places(rows, now: now, calendar: calendar).rows)
            .compactMap { row, place in place.at.map { (row: row, place: place, at: $0) } }
            .sorted { $0.at < $1.at }
        upcoming = dated.filter { !$0.place.over }.map(\.row)
        past = dated.filter(\.place.over).reversed().map(\.row)
    }

    /// When a deadline is due (or an event starts).
    public static func when(_ deadline: Deadline) -> Date? {
        deadline.event.dueAt ?? deadline.event.startsAt
    }
}
