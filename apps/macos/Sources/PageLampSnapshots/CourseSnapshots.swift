// The course detail page in its states (spec §3.2, §3.9: S7, S9, S11, S12, S14) for the snapshot
// catalogue, beside an open inspector at the default window size and at the minimum window; plus
// the read-only inspector's contents. States the demo data lacks come from a `FixtureService`.

import SwiftUI
import PageLamp
import PageLampKit
import PageLampModel

enum CourseSnapshots {
    /// The detail column beside an open inspector at the main window's default size.
    static let pageWidth = WindowMetrics.mainWidth - WindowMetrics.sidebarIdeal - WindowMetrics.inspectorIdeal
    /// The detail column of the 760 pt minimum window with the sidebar and the inspector open.
    static let narrowWidth = WindowMetrics.mainMinWidth - WindowMetrics.sidebarMin - WindowMetrics.inspectorMin

    /// One state of the page.
    struct Case {
        var name: String
        var code: String
        var section: CourseSection = .week
        var selectedWeek: UInt32?
        var setup = SnapshotSetup()
        /// Also render the read-only inspector.
        var inspector = false
        /// The course keeps first and last days from version 0.1, never confirmed.
        var legacyDates = false
        var done = false
        /// Ticked off as the page shows it.
        var ticks: String?
        /// The dates form saved a last day of classes and gave the dates to the other courses.
        var givenDates = false
        /// The student answered the questions of the course's proposal.
        var choices = false
        var width = pageWidth
    }

    static let cases: [Case] = [
        // The current week, lit: every material status, modules, announcements.
        Case(name: "DEMO101-week", code: "DEMO101", inspector: true),
        // Stepped back two weeks: the lamp is out, "2 weeks ago".
        Case(name: "DEMO101-week2", code: "DEMO101", selectedWeek: 2),
        Case(name: "DEMO101-deadlines", code: "DEMO101", section: .deadlines),
        // A tick that couldn't be saved: it went back, and says so.
        Case(
            name: "DEMO101-deadlines-notsaved", code: "DEMO101", section: .deadlines,
            setup: SnapshotSetup(service: { mock, _, _ in UnsavedMarks(base: mock) }), ticks: "Problem Set 2"
        ),
        // One the student ticked off, one Canvas says was handed in.
        Case(name: "DEMO101-deadlines-done", code: "DEMO101", section: .deadlines, done: true),
        Case(name: "DEMO101-deadlines-done-narrow", code: "DEMO101", section: .deadlines, done: true, width: narrowWidth),
        Case(name: "DEMO101-timeline", code: "DEMO101", section: .timeline),
        // "Check this course's dates": dates kept from version 0.1.
        Case(name: "DEMO101-timeline-check", code: "DEMO101", section: .timeline, legacyDates: true),
        // The dates proposed for a course: with choices (two answered), without, and in force but stale.
        Case(name: "DEMO101-timeline-proposal", code: "DEMO101", section: .timeline, setup: SnapshotSetup(scenario: .proposals)),
        Case(name: "DEMO101-timeline-proposal-chosen", code: "DEMO101", section: .timeline, setup: SnapshotSetup(scenario: .proposals), choices: true),
        Case(name: "DEMO101-timeline-proposal-narrow", code: "DEMO101", section: .timeline, setup: SnapshotSetup(scenario: .proposals), width: narrowWidth),
        Case(name: "DEMO205-timeline-proposal", code: "DEMO205", section: .timeline, setup: SnapshotSetup(scenario: .proposals)),
        Case(name: "DEMO310-timeline-stale", code: "DEMO310", section: .timeline, setup: SnapshotSetup(scenario: .proposals)),
        // After the dates form gave the dates to the other courses: the line with Undo.
        Case(name: "DEMO101-timeline-given", code: "DEMO101", section: .timeline, givenDates: true),
        // S7: the Canvas token expired (the header's Replace Token… is bordered: the capsule's fix
        // bubble holds the tint while it shows); policy not set; blocked file.
        Case(name: "DEMO205-week-expired", code: "DEMO205", setup: SnapshotSetup(scenario: .expired), inspector: true),
        // S9 + S11: No AI, week unknown (Set Term Dates… wins the arbiter).
        Case(name: "DEMO310-week-noai", code: "DEMO310", inspector: true),
        Case(name: "DEMO310-timeline", code: "DEMO310", section: .timeline),
        // AI access is off.
        Case(name: "DEMO101-week-off", code: "DEMO101", setup: fixture { FixtureService(base: $0, aiAccessOff: true) }, inspector: true),
        // S11: outside the term dates.
        Case(name: "DEMO205-week-outside", code: "DEMO205", setup: fixture { FixtureService(base: $0, outsideTerm: true) }),
        // Hidden past course with no deadlines (S12 empties).
        Case(name: "DEMO099-deadlines-empty", code: "DEMO099", section: .deadlines, inspector: true),
        // S12: a week without materials.
        Case(name: "DEMO205-week-empty", code: "DEMO205", selectedWeek: 1, setup: fixture { FixtureService(base: $0, emptyWeek: true) }),
        // S14: sections that couldn't load; a folder source that failed.
        Case(
            name: "DEMO101-week-errors", code: "DEMO101",
            setup: fixture(scenario: .error) { FixtureService(base: $0, failing: [.week, .overview]) }
        ),
        Case(
            name: "DEMO101-deadlines-error", code: "DEMO101", section: .deadlines,
            setup: fixture { FixtureService(base: $0, failing: [.courseDeadlines]) }
        ),
        // The minimum window with the inspector open: rows switch to their compact layout.
        Case(name: "DEMO101-week-narrow", code: "DEMO101", width: narrowWidth),
        Case(name: "DEMO101-deadlines-narrow", code: "DEMO101", section: .deadlines, width: narrowWidth),
        Case(name: "DEMO099-timeline-narrow", code: "DEMO099", section: .timeline, width: narrowWidth),
    ]

    /// The states as `course-<case>` pages, and `course-<case>-inspector` where asked; then the
    /// dates form.
    static var pages: [SnapshotPage] {
        casePages + datesPages
    }

    /// The dates form (a sheet): as it opens, prefilled and with the other courses of the
    /// session; and filled in with a break that lacks its last day, Save pressed.
    private static var datesPages: [SnapshotPage] {
        [
            SnapshotPage(name: "course-DEMO101-dates", width: CourseDatesSheet.width, minHeight: 0) { model in
                guard let dates = await openDates("DEMO101", model), let draft = dates.draft else {
                    return AnyView(EmptyView())
                }
                return AnyView(CourseDatesSheet(dates: dates, draft: draft, undoManager: nil))
            },
            SnapshotPage(name: "course-DEMO101-dates-asks", width: CourseDatesSheet.width, minHeight: 0) { model in
                guard let dates = await openDates("DEMO101", model), let draft = dates.draft,
                      let first = draft.firstClass else { return AnyView(EmptyView()) }
                let day = { (days: Int) in shifted(first, days, model.calendar) }
                draft.lastClass = day(81)
                draft.hasSecondPart = true
                draft.secondFirstClass = day(126)
                draft.secondLastClass = day(207)
                draft.examsEnd = day(222)
                let id = draft.addBreak()
                draft.updateBreak(id: id) { row in
                    row.start = day(49)
                    row.label = "Reading Week"
                }
                await dates.save(using: model, undoManager: nil)
                return AnyView(CourseDatesSheet(dates: dates, draft: draft, undoManager: nil))
            },
            // "Edit…" on a proposal's card: its dates, its own title and Save, no other courses.
            SnapshotPage(name: "course-DEMO101-dates-proposal", width: CourseDatesSheet.width, minHeight: 0, setup: SnapshotSetup(scenario: .proposals)) { model in
                guard let summary = model.courses.first(where: { $0.course.code == "DEMO101" }) else { return AnyView(EmptyView()) }
                let detail = CourseDetailModel(courseId: summary.course.id)
                await detail.loadAll(using: model)
                guard let card = detail.proposals.cards.first else { return AnyView(EmptyView()) }
                detail.editProposal(card, in: model)
                guard let draft = detail.dates.draft else { return AnyView(EmptyView()) }
                return AnyView(CourseDatesSheet(dates: detail.dates, draft: draft, undoManager: nil))
            },
        ]
    }

    /// The dates form of the course `code`, opened.
    private static func openDates(_ code: String, _ model: AppModel) async -> CourseDatesModel? {
        guard let summary = model.courses.first(where: { $0.course.code == code }) else { return nil }
        let dates = CourseDatesModel(courseId: summary.course.id)
        await dates.openForm(using: model)
        return dates
    }

    /// `day` ("YYYY-MM-DD") moved by `days`.
    private static func shifted(_ day: String, _ days: Int, _ calendar: Calendar) -> String {
        guard let date = IsoDate.date(from: day, calendar: calendar),
              let moved = calendar.date(byAdding: .day, value: days, to: date) else { return day }
        return IsoDate.string(from: moved, calendar: calendar)
    }

    private static var casePages: [SnapshotPage] {
        cases.flatMap { item in
            var pages = [
                SnapshotPage(name: "course-\(item.name)", width: item.width, setup: item.setup) { model in
                    guard let (summary, detail) = await load(item, model) else { return AnyView(EmptyView()) }
                    return AnyView(CourseDetailPage(summary: summary, detail: detail))
                },
            ]
            if item.inspector {
                pages.append(SnapshotPage(name: "course-\(item.name)-inspector", width: WindowMetrics.inspectorIdeal, setup: item.setup) { model in
                    guard let (summary, detail) = await load(item, model) else { return AnyView(EmptyView()) }
                    // ImageRenderer can't draw a Form: the same sections in a plain stack.
                    return AnyView(CourseInspectorForm(summary: summary, detail: detail, layout: .stack))
                })
            }
            return pages
        }
    }

    /// A mock scenario with some answers replaced.
    private static func fixture(
        scenario: MockScenario = .demo, _ wrap: @escaping @Sendable (MockService) -> FixtureService
    ) -> SnapshotSetup {
        SnapshotSetup(scenario: scenario, service: { mock, _, _ in wrap(mock) })
    }

    /// Opens the case's course like the page does: learn its weeks, step like the toolbar, then
    /// load every part.
    private static func load(_ item: Case, _ model: AppModel) async -> (CourseSummary, CourseDetailModel)? {
        if item.legacyDates, let mock = model.service as? MockService,
           let start = model.courses.first(where: { $0.course.code == item.code })?.course.termStart {
            try? await mock.keepLegacyDates(course: item.code, start: start, end: nil)
            await model.refresh()
        }
        if item.done, let mock = model.service as? MockService {
            await mock.markDone(title: "Problem Set 2", by: .student)
            await mock.markDone(title: "Reading response 3", by: .submitted)
            await model.refresh()
        }
        guard let summary = model.courses.first(where: { $0.course.code == item.code }) else { return nil }
        let ui = model.ui(for: summary.course.id)
        _ = try? await model.weekMaterials(for: summary.course.id)
        ui.section = item.section
        ui.selectedWeek = item.selectedWeek
        let detail = CourseDetailModel(courseId: summary.course.id)
        if item.givenDates {
            await detail.dates.openForm(using: model)
            if let draft = detail.dates.draft, let first = draft.firstClass {
                draft.lastClass = shifted(first, 81, model.calendar)
                await detail.dates.save(using: model, undoManager: nil)
            }
        }
        // What the save left (the course list was read again).
        let current = model.courses.first { $0.course.code == item.code } ?? summary
        await detail.loadAll(using: model)
        if item.choices, let card = detail.proposals.cards.first {
            for question in card.card.questions where question.options.count > 1 {
                card.choose(question.options[1].answer, for: question, using: model)
            }
            while card.checking { try? await Task.sleep(for: .milliseconds(5)) }
        }
        if let title = item.ticks, let row = detail.deadlines.value?.upcoming.first(where: { $0.event.title == title }) {
            model.deadlineMarks.set(row, done: true, in: nil, using: model)
            await model.deadlineMarks.settle(row)
        }
        return (current, detail)
    }
}

/// No tick can be saved.
private struct UnsavedMarks: ForwardingService {
    let base: any PageLampService

    func setDeadlineDone(eventId: String, done: Bool) async throws(PageLampFailure) -> Deadline {
        throw PageLampFailure(kind: .internal, message: "The database is locked.")
    }
}
