// The Deadlines page in its states for the snapshot catalogue: as it opens, with one ticked and one Canvas
// says was handed in (Past and Done unfolded), narrow, nothing for 30 days, no sources.

import SwiftUI
import PageLamp
import PageLampKit
import PageLampModel

enum DeadlinesSnapshots {
    /// The detail column at the minimum window with the inspector open.
    private static let narrowWidth: CGFloat = 400

    /// The detail column of the minimum window.
    private static let minWidth = WindowMetrics.mainMinWidth - WindowMetrics.sidebarIdeal

    static let pages: [SnapshotPage] = [
        SnapshotPage(name: "deadlines", width: SnapshotCatalog.detailWidth) { model in await page(model) },
        SnapshotPage(name: "deadlines-done", width: SnapshotCatalog.detailWidth) { model in await page(model, marked: true) },
        SnapshotPage(name: "deadlines-done-narrow", width: narrowWidth) { model in await page(model, marked: true) },
        SnapshotPage(name: "deadlines-done-min", width: minWidth) { model in await page(model, marked: true) },
        // The exams ahead above them, one in doubt; a calendar file was saved without the feed's deadlines.
        SnapshotPage(name: "deadlines-exams", width: SnapshotCatalog.detailWidth, setup: exams) { model in await page(model) },
        SnapshotPage(name: "deadlines-exams-min", width: minWidth, setup: exams) { model in await page(model, saves: true) },
        SnapshotPage(name: "deadlines-exams-narrow", width: narrowWidth, setup: exams) { model in await page(model) },
        SnapshotPage(name: "deadlines-file", width: SnapshotCatalog.detailWidth) { model in await page(model, saves: true) },
        SnapshotPage(name: "deadlines-exams-failed", width: SnapshotCatalog.detailWidth, setup: SnapshotSetup(service: { mock, _, _ in Exams(base: mock, rows: nil) })) { model in
            await page(model)
        },
        SnapshotPage(name: "deadlines-nothing", width: SnapshotCatalog.detailWidth, setup: SnapshotSetup(service: { mock, _, _ in NoDeadlines(base: mock) })) { model in
            await page(model)
        },
        SnapshotPage(name: "deadlines-empty", width: SnapshotCatalog.detailWidth, minHeight: 560, setup: SnapshotSetup(scenario: .empty)) { model in await page(model) },
    ]

    private static let exams = SnapshotSetup(service: { mock, now, calendar in
        func day(_ days: Int) -> String {
            let date = calendar.date(byAdding: .day, value: days, to: now) ?? now
            let parts = calendar.dateComponents([.year, .month, .day], from: date)
            return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
        }
        func exam(_ code: String, _ kind: ExamAheadKind, _ start: Int, _ end: Int, inDoubt: Bool = false) -> ExamAhead {
            ExamAhead(
                courseId: code, courseCode: code, courseName: code, kind: kind, startsOn: day(start), endsOn: day(end),
                daysLeft: UInt32(max(0, start)), state: start > 0 ? .upcoming : start == 0 ? .today : .running, inDoubt: inDoubt
            )
        }
        return Exams(base: mock, rows: [exam("DEMO310", .examPeriod, -2, 6), exam("DEMO101", .finalExam, 12, 12), exam("DEMO205", .examsEnd, 21, 21, inDoubt: true)])
    })

    /// `marked`: one the student ticked off before the page was opened and one Canvas says was handed in;
    /// the folded lists are open.
    private static func page(_ model: AppModel, marked: Bool = false, saves: Bool = false) async -> AnyView {
        model.destination = .deadlines
        if marked, let mock = model.service as? MockService {
            await mock.markDone(title: "Problem Set 2", by: .student)
            await mock.markDone(title: "Quiz 3 — Sampling", by: .submitted)
        }
        await model.deadlinesPage.open(using: model)
        (model.deadlinesPage.showsPast, model.deadlinesPage.showsDone) = (marked, marked)
        if saves {
            let target = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).ics")
            defer { try? FileManager.default.removeItem(at: target) }
            model.deadlinesPage.file.save()
            if case .asking(let panel) = model.deadlinesPage.file.state { await model.deadlinesPage.file.chose(target, panel: panel, using: model) }
        }
        return AnyView(DeadlinesPage())
    }
}

/// Nothing is due, in any course.
private struct NoDeadlines: ForwardingService {
    let base: any PageLampService

    func listDeadlines(course: String?, daysAhead: UInt32, daysBack: UInt32) async throws(PageLampFailure) -> [Deadline] { [] }
}

/// These exams ahead; nil: they can't be read.
private struct Exams: ForwardingService {
    let base: any PageLampService
    let rows: [ExamAhead]?

    func examsAhead(withinDays: UInt32) async throws(PageLampFailure) -> [ExamAhead] {
        guard let rows else { throw PageLampFailure(kind: .internal, message: "The database is locked.") }
        return rows
    }
}
