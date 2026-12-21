// The performance probe's dates mode (M-B1): the course dates sheet opened from Set Term Dates…
// and closed with Cancel, then Save with a copy to the other courses of the session (the course
// page's line comes in) and that line's Undo. Mock data only; does nothing unless
// PAGELAMP_PERF_PROBE=dates.

import AppKit
import SwiftUI
import PageLampKit
import PageLampModel

extension PerfProbe {
    /// The course page's model while the dates mode runs (the window's, which shows the sheet).
    private static weak var courseDetail: CourseDetailModel?

    /// The course page registers its model when it shows a course; kept only for the dates mode.
    static func register(courseDetail detail: CourseDetailModel) {
        guard ProcessInfo.processInfo.environment["PAGELAMP_PERF_PROBE"]?.split(separator: ",").contains("dates") == true else { return }
        courseDetail = detail
    }

    func runDates(model: AppModel, view: NSView, toggles: Int) async -> [String: Any] {
        guard case .mock = model.dataMode, let course = model.courses.first(where: { $0.course.code == "DEMO101" }) else {
            return ["error": "needs mock data with DEMO101"]
        }
        model.inspectorShown = false
        model.destination = .course(course.course.id)
        model.ui(for: course.course.id).section = .timeline
        await sleep(1.5)
        guard let detail = Self.courseDetail, detail.courseId == course.course.id else {
            return ["error": "the course page didn't register"]
        }
        let dates = detail.dates
        var opened: [[String: Double]] = []
        var closed: [[String: Double]] = []
        for _ in 0..<toggles {
            // The read and the listing (the mock's latency) come before the sheet: 1.2 s.
            opened.append(await measure(for: 1.2, watchWindows: true) { dates.showForm(using: model) })
            for _ in 0..<50 where dates.draft?.session == nil { await sleep(0.1) }
            closed.append(await measure(watchWindows: true) { dates.closeForm() })
        }
        var saved: [[String: Double]] = []
        var undone: [[String: Double]] = []
        var saveTrace: [String: [String]] = [:]
        let undoManager = view.window?.undoManager
        for round in 0..<toggles {
            dates.showForm(using: model)
            for _ in 0..<50 where dates.draft?.session == nil { await sleep(0.1) }
            guard let draft = dates.draft, let first = draft.firstClass,
                  let day = IsoDate.date(from: first, calendar: model.calendar),
                  let last = model.calendar.date(byAdding: .day, value: 81 + round % 2, to: day) else { break }
            // Another last day each round: Save saves here, then gives the dates on.
            draft.lastClass = IsoDate.string(from: last, calendar: model.calendar)
            await sleep(0.5)
            if round == toggles - 1 { Self.trace = []; Self.traceStart = CACurrentMediaTime() }
            // The sheet goes as Save is clicked: its close is the system's, read in the window server.
            saved.append(await measure(for: 1.5, watchWindows: true) { Task { await dates.save(using: model, undoManager: undoManager) } })
            if round == toggles - 1 { Self.traceStart = nil; saveTrace = ["bodies": Self.trace, "stalls": Self.lastStalls] }
            for _ in 0..<50 where dates.saving { await sleep(0.1) }
            guard case .given(let given) = dates.outcome else { continue }
            undone.append(await measure(for: 1.2) { Task { await dates.undo(given, using: model) } })
            for _ in 0..<50 where dates.undoing { await sleep(0.1) }
        }
        return [
            "open": Self.summarise(opened), "close": Self.summarise(closed),
            "saveWithCopy": Self.summarise(saved), "undo": Self.summarise(undone),
            "saveTrace": saveTrace,
        ]
    }
}
