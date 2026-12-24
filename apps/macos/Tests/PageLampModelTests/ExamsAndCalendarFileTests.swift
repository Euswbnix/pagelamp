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

    func calendarIcs(options: CalendarExportOptions) async throws(PageLampFailure) -> CalendarExport {
        await seen.ask(options)
        let export = try await base.calendarIcs(options: options)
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

        await double.exams.arm(failing: failure)
        let refresh = Task { await model.refresh() }
        await double.exams.waitUntilHeld()
        await double.exams.release()
        await refresh.value
        #expect(page.exams.failure == failure && page.content.value?.toDo == 6 && page.failure == nil)
        await page.load(using: model)
        #expect(page.exams.value == rows)
        // Another data source has none of them.
        await model.useMock(.empty)
        #expect(page.exams.value?.isEmpty == true)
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

    @Test("the file is asked for in the app's language, without the feed's deadlines; the page says what is in it")
    func file() async throws {
        let (model, mock, double) = try await opened()
        try await give(mock, "DEMO205", exam: "2026-10-07")
        let file = model.deadlinesPage.file
        #expect(model.canSaveCalendarFile)
        await file.save(using: model)
        guard case .asking(let export) = file.state else { Issue.record("no panel"); return }
        #expect(!model.canSaveCalendarFile && file.saved == nil && export.ics.hasPrefix("BEGIN:VCALENDAR\r\n"))
        #expect(export.exams == 1 && export.ics.contains("DEMO205: Final exam"))
        // Closed without saving: as before.
        file.cancelled()
        #expect(file.state == .idle && file.saved == nil && model.canSaveCalendarFile)

        await file.save(using: model)
        file.written(.success(URL(filePath: "/tmp/PageLamp.ics")))
        #expect(file.state == .idle && file.saved == export)
        let text = CalendarFileText(l10n: model.l10n)
        #expect(export.deadlines == 0 && export.feedDeadlinesLeftOut == 6 && export.planTasks > 1)
        #expect(text.saved(export) == "Saved: 1 exam and \(export.planTasks) plan tasks.")
        #expect(text.leftOut(export) == "6 deadlines were left out, because your calendar feed has them already.")

        // With them, only when asked; the panel closed leaves what the last file said.
        await file.save(withFeed: true, using: model)
        guard case .asking(let whole) = file.state else { Issue.record("no panel"); return }
        #expect(whole.deadlines == 6 && whole.feedDeadlinesLeftOut == 0 && text.leftOut(whole) == nil)
        file.cancelled()
        #expect(file.saved == export)
        let options = await double.seen.options
        #expect(options.map(\.includeFeedEntries) == [false, false, true])
        #expect(options.allSatisfy { $0.locale == "en" && $0.deadlines && $0.exams && $0.planTasks && !$0.includeDone })
        // Gone with the page.
        model.deadlinesPage.close()
        #expect(file.saved == nil)

        let (chinese, _, asked) = try await opened(language: .simplifiedChinese)
        await chinese.deadlinesPage.file.save(using: chinese)
        #expect(await asked.seen.options.map(\.locale) == ["zh-CN"])
        #expect(text.saved(CalendarExport(ics: "", deadlines: 0, exams: 0, planTasks: 0)) == "Saved, but the file is empty.")
    }

    @Test("a file that can't be made or written says so, and Try Again asks for the same; one that comes too late asks nothing")
    func fileFails() async throws {
        let (model, _, double) = try await opened()
        let file = model.deadlinesPage.file
        await double.file.arm(failing: failure)
        let first = Task { await file.save(withFeed: true, using: model) }
        await double.file.waitUntilHeld()
        #expect(file.state == .preparing && !model.canSaveCalendarFile)
        // A second click meanwhile asks for nothing.
        await file.save(using: model)
        await double.file.release()
        await first.value
        #expect(file.state == .idle && file.failure == failure)
        await file.tryAgain(using: model)
        #expect(await double.seen.options.map(\.includeFeedEntries) == [true, true])
        file.written(.failure(CocoaError(.fileWriteNoPermission)))
        #expect(file.state == .idle && file.failure?.kind == .internal && file.saved == nil)
        await file.tryAgain(using: model)
        file.written(.success(URL(filePath: "/tmp/PageLamp.ics")))
        #expect(file.failure == nil && file.saved != nil)

        await double.file.arm()
        let late = Task { await file.save(using: model) }
        await double.file.waitUntilHeld()
        model.deadlinesPage.close()
        await double.file.release()
        await late.value
        #expect(file.state == .idle && file.saved == nil)
    }

    @Test("the system can write the file on a thread of its own, byte for byte as an .ics")
    func document() async {
        let written = await Task.detached {
            (CalendarDocument(ics: "BEGIN:VCALENDAR\r\nSUMMARY:期末考试\r\n").data, CalendarDocument.readableContentTypes)
        }.value
        #expect(String(data: written.0, encoding: .utf8) == "BEGIN:VCALENDAR\r\nSUMMARY:期末考试\r\n")
        #expect(written.1.map(\.preferredFilenameExtension) == ["ics"])
    }

    @Test("the menu's command opens the page and asks")
    func command() async throws {
        let (model, _) = makeModel(scenario: .demo)
        await model.refresh()
        await model.perform(.saveCalendarFile) {}
        #expect(model.destination == .deadlines)
        #expect(await until { if case .asking = model.deadlinesPage.file.state { true } else { false } })
    }
}
