// Exams ahead and "Save as Calendar File…" on the Deadlines page: what is read when, what a failure leaves
// alone, and what the page says about a file.

import Foundation
@testable import PageLamp
import PageLampKit
@testable import PageLampModel
import Testing

/// Over the mock: the next read of the exams, and the next file, held or failing.
private struct ExamsDouble: ForwardingService {
    actor Seen {
        private(set) var options: [CalendarExportOptions] = []
        func ask(_ option: CalendarExportOptions) { options.append(option) }
    }

    let base: any PageLampService
    var exams = CallHold()
    var file = CallHold()
    var seen = Seen()

    func examsAhead(withinDays: UInt32) async throws(PageLampFailure) -> [ExamAhead] {
        let rows = try await base.examsAhead(withinDays: withinDays)
        if let failure = await exams.pass() { throw failure }
        return rows
    }

    func saveCalendarIcs(path: String, options: CalendarExportOptions) async throws(PageLampFailure) -> CalendarExport {
        await seen.ask(options)
        let export = try await base.saveCalendarIcs(path: path, options: options)
        if let failure = await file.pass() { throw failure }
        return export
    }
}

@Suite("Exams ahead and the calendar file") @MainActor
struct ExamsAndCalendarFileTests {
    private let failure = PageLampFailure(kind: .internal, message: "The database is locked.")

    private func opened(language: AppLanguage = .english) async throws -> (AppModel, MockService, ExamsDouble) {
        let mock = MockService(scenario: .demo, timing: .instant, calendar: TestClock.calendar, now: { TestClock.now })
        let double = ExamsDouble(base: mock)
        let (model, _) = makeModel(scenario: .demo, language: language) { _ in double }
        await model.refresh()
        await model.deadlinesPage.open(using: model)
        return (model, mock, double)
    }

    private func give(_ mock: MockService, _ code: String, exam: String? = nil, end: String? = nil) async throws {
        let course = try #require(try await mock.listCourses().first { $0.course.code == code })
        _ = try await mock.setCourseDates(course: course.course.id, dates: CourseDatesInput(
            firstClass: "2026-09-08", lastClass: "2026-10-02", examsEnd: end, finalExamOn: exam, breaks: [], secondSegment: nil
        ))
    }

    @Test("a course's exam stands there once its dates have one; a refresh reads them; a failure leaves the deadlines alone")
    func exams() async throws {
        let (model, mock, double) = try await opened()
        let page = model.deadlinesPage
        #expect(page.exams.value?.isEmpty == true)
        try await give(mock, "DEMO205", exam: "2026-10-07")
        try await give(mock, "DEMO101", end: "2026-10-05")
        await model.refresh()
        let rows = try #require(page.exams.value)
        #expect(rows.map(\.courseCode) == ["DEMO101", "DEMO205"] && rows.map(\.daysLeft) == [10, 12])
        #expect(rows.last?.kind == .finalExam)

        // What changed among the deadlines is shown all the same.
        await mock.markDone(title: "Problem Set 2", by: .submitted)
        await double.exams.arm(failing: failure)
        let refresh = Task { await model.refresh() }
        await double.exams.waitUntilHeld()
        await double.exams.release()
        await refresh.value
        #expect(page.exams.failure == failure && page.content.value?.toDo == 5 && page.failure == nil)
        await page.load(using: model)
        #expect(page.exams.value == rows)
        // Another data source has none of them.
        page.close()
        await model.useMock(.empty)
        #expect(page.exams == .loading)
    }

    @Test("the words of an exam, in both languages")
    func words() {
        func exam(_ kind: ExamAheadKind, _ start: String, _ end: String, _ days: UInt32, _ state: ExamAheadState) -> ExamAhead {
            ExamAhead(courseId: "a", courseCode: "DEMO101", courseName: "Intro", kind: kind, startsOn: start, endsOn: end, daysLeft: days, state: state, inDoubt: false)
        }
        let final = exam(.finalExam, "2026-10-07", "2026-10-07", 12, .upcoming)
        let period = exam(.examPeriod, "2026-09-20", "2026-10-02", 0, .running)
        let english = ExamText(l10n: L10n(locale: Locale(identifier: "en_CA"), table: .app), calendar: TestClock.calendar)
        #expect(english.left(final) == "In 12 days" && english.when(final) == "Wed, Oct 7" && english.kind(final) == "Final exam")
        #expect(english.left(period) == "Runs now" && english.when(period).contains("Sep 20") && english.when(period).contains("Oct 2"))
        #expect(english.left(exam(.examsEnd, "2026-09-25", "2026-09-25", 0, .today)) == "Today")
        #expect(english.left(exam(.finalExam, "2026-09-26", "2026-09-26", 1, .upcoming)) == "Tomorrow")
        #expect(english.spoken(final) == "Final exam, DEMO101. In 12 days, Wed, Oct 7.")
        let chinese = ExamText(l10n: L10n(locale: Locale(identifier: "zh-Hans_CN"), table: .app), calendar: TestClock.calendar)
        #expect(chinese.left(final) == "12天后" && chinese.left(period) == "正在进行" && chinese.kind(period) == "考试周")
    }

    /// The page's panel answers with `url`.
    private func answer(_ model: AppModel, _ url: URL?) async {
        guard case .asking(let panel) = model.deadlinesPage.file.state else { Issue.record("no panel"); return }
        await model.deadlinesPage.file.chose(url, panel: panel, using: model)
    }

    /// A file of its own in a folder of its own, gone afterwards.
    private func target() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appending(path: "PageLampTests \(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appending(path: "课程 100%.ics")
    }

    @Test("the file is written where the student says, in the app's language, without the feed's deadlines; the page says what is in it")
    func file() async throws {
        let (model, mock, double) = try await opened()
        let url = try target()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        try await give(mock, "DEMO205", exam: "2026-10-07")
        let file = model.deadlinesPage.file
        #expect(model.canSaveCalendarFile)
        file.save()
        #expect(!model.canSaveCalendarFile)
        // Closed without saving: nothing is asked for, nothing changes.
        await answer(model, nil)
        #expect(file.state == .idle && file.saved == nil && model.canSaveCalendarFile)
        #expect(await double.seen.options.isEmpty)

        file.save()
        await answer(model, url)
        let export = try #require(file.saved)
        let written = try String(contentsOf: url, encoding: .utf8)
        #expect(file.state == .idle && written == export.ics && written.hasPrefix("BEGIN:VCALENDAR\r\n") && written.contains("DEMO205: Final exam"))
        let text = CalendarFileText(l10n: model.l10n)
        #expect(export.exams == 1 && export.deadlines == 0 && export.feedDeadlinesLeftOut == 6 && export.planTasks > 1)
        #expect(text.saved(export) == "Saved: 1 exam and \(export.planTasks) plan tasks.")
        #expect(text.leftOut(export) == "6 deadlines were left out, because your calendar feed has them already.")

        // With them, only when asked; a panel that is closed leaves what the last file said.
        file.save(withFeed: true)
        await answer(model, nil)
        #expect(file.saved == export)
        file.save(withFeed: true)
        await answer(model, url)
        let whole = try #require(file.saved)
        #expect(whole.deadlines == 6 && whole.feedDeadlinesLeftOut == 0 && text.leftOut(whole) == nil)
        let options = await double.seen.options
        #expect(options.map(\.includeFeedEntries) == [false, true])
        #expect(options.allSatisfy { $0.locale == "en" && $0.deadlines && $0.exams && $0.planTasks && !$0.includeDone })
        // Gone with the page.
        model.deadlinesPage.close()
        #expect(file.saved == nil)

        let (chinese, _, asked) = try await opened(language: .simplifiedChinese)
        chinese.deadlinesPage.file.save()
        await answer(chinese, url)
        #expect(await asked.seen.options.map(\.locale) == ["zh-CN"])
        #expect(text.saved(CalendarExport(ics: "", deadlines: 0, exams: 0, planTasks: 0)) == "Saved, but the file is empty.")
    }

    @Test("a file that can't be written says so, and Try Again asks for the same; an answer that comes too late changes nothing")
    func fileFails() async throws {
        let (model, _, double) = try await opened()
        let url = try target()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let file = model.deadlinesPage.file
        file.save(withFeed: true)
        await answer(model, URL(filePath: "/no such folder/PageLamp.ics"))
        #expect(file.state == .idle && file.failure?.kind == .internal && file.saved == nil && model.canSaveCalendarFile)
        file.tryAgain()
        await double.file.arm(failing: failure)
        guard case .asking(let panel) = file.state else { Issue.record("no panel"); return }
        let saving = Task { await file.chose(url, panel: panel, using: model) }
        await double.file.waitUntilHeld()
        // A second click meanwhile asks for nothing.
        file.save()
        #expect(file.state == .saving && !model.canSaveCalendarFile)
        await double.file.release()
        await saving.value
        #expect(file.failure == failure && file.state == .idle)
        #expect(await double.seen.options.map(\.includeFeedEntries) == [true, true])
        file.tryAgain()
        await answer(model, url)
        #expect(file.failure == nil && file.saved != nil)

        // The page is left while the panel is up, or while the file is being written.
        file.save()
        guard case .asking(let old) = file.state else { Issue.record("no panel"); return }
        model.deadlinesPage.close()
        #expect(file.state == .idle)
        file.save()
        await file.chose(url, panel: old, using: model)
        #expect(file.state == .asking(old + 1))
        await double.file.arm()
        let late = Task { await answer(model, url) }
        await double.file.waitUntilHeld()
        model.deadlinesPage.close()
        await double.file.release()
        await late.value
        #expect(file.state == .idle && file.saved == nil)
    }

    @Test("the panel offers PageLamp.ics, and only calendar files")
    func panel() {
        let panel = CalendarSavePanel.make()
        #expect(panel.nameFieldStringValue == "PageLamp.ics" && panel.canCreateDirectories)
        #expect(panel.allowedContentTypes.map(\.preferredFilenameExtension) == ["ics"])
    }

    @Test("the menu's command opens the page and asks")
    func command() async throws {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        await model.perform(.saveCalendarFile) {}
        #expect(model.destination == .deadlines && model.deadlinesPage.file.state == .asking(1))
    }
}
