// The course dates in words (the desktop's evidence.ts, DatesUsed and DatesNotUsed cases).

import Foundation
import Testing
import PageLampKit
@testable import PageLampModel

private let en = L10n(locale: Locale(identifier: "en_US"), table: .app)
private let zh = L10n(locale: Locale(identifier: "zh-Hans_CN"), table: .app)

private func words(_ l10n: L10n = en) -> CourseDatesText {
    CourseDatesText(l10n: l10n, calendar: TestClock.calendar)
}

private func item(_ code: String, _ params: KeyValuePairs<String, String> = [:]) -> EvidenceItem {
    EvidenceItem(code: code, params: params.map { EvidenceParam(key: $0.key, value: $0.value) })
}

private func term(
    anchor: TermAnchorSource,
    teaching: [TeachingSegment] = [],
    breaks: [CalendarBreak] = [],
    examsEnd: String? = nil,
    origin: CalendarOrigin? = nil,
    aiLabel: AiLabel? = nil,
    studentEnd: String? = nil
) -> TermResolution {
    TermResolution(
        weekOneMonday: teaching.first.map { _ in "2026-09-07" }, teaching: teaching, breaks: breaks,
        examsEnd: examsEnd, anchor: anchor, anchorConfidence: .high, anchorOrigin: origin, aiLabel: aiLabel,
        outerFrame: nil, notUsed: [], studentStart: nil, studentEnd: studentEnd
    )
}

private let fall = TeachingSegment(firstClass: "2026-09-08", lastClass: "2026-12-04", firstWeekNumber: 1)
private let readingWeek = CalendarBreak(
    kind: .readingWeek, span: DateSpan(start: "2026-10-26", end: "2026-10-30"), numbered: false, label: ""
)

private func texts(_ row: CourseDatesText.Row) -> [String] {
    row.lines.map(\.text)
}

@Suite("Course dates in words")
struct CourseDatesTextTests {
    @Test("evidence: dates in the student's language, codes translated, other text as written")
    func evidenceLines() {
        let dates = item("lms_course_dates", ["start": "2026-09-08", "end": "2026-12-04"])
        #expect(words().evidenceLine(dates) == "The Canvas course dates are used: Sep 8, 2026 to Dec 4, 2026")
        #expect(words(zh).evidenceLine(dates) == "采用 Canvas 课程日期：2026年9月8日 到 2026年12月4日")
        // A term name is the school's text: a placeholder or a % in it stays as it is.
        let named = item("lms_term_dates", ["term_name": "Fall {{week}} 100%", "start": "2026-09-08", "end": "2026-12-04"])
        #expect(words().evidenceLine(named) == "The Canvas term “Fall {{week}} 100%” is used: Sep 8, 2026 to Dec 4, 2026")
        // A source is a code, translated.
        let end = item("last_class_from", ["end": "2026-12-04", "source": "institution_calendar"])
        #expect(words().evidenceLine(end) == "The last day of classes, Dec 4, 2026, comes from \(en("calendar.anchor.institution_calendar"))")
    }

    @Test("evidence: an absent param picks its variant, else \"…\"; an unknown code a neutral line")
    func evidenceVariants() {
        #expect(words().evidenceLine(item("lms_course_dates", ["start": "2026-09-08"]))
            == "The Canvas course start date is used: Sep 8, 2026")
        #expect(words().evidenceLine(item("institution_breaks"))
            == "Reading weeks and breaks come from the university's calendar for session …")
        #expect(words().evidenceLine(item("a_code_from_a_newer_core")) == en("calendar.evidence.unknown"))
        #expect(words().evidenceLine(item("unknown")) == en("calendar.evidence.unknown"))
    }

    @Test("evidence: without items, the English lines as given, once each")
    func evidenceFallback() {
        let timeline = CourseTimeline(
            asOf: "2026-09-25", currentWeek: 3, confidence: .high, evidence: ["A", "B", "A"], currentModuleIds: [],
            outsideTerm: false, phase: .teaching, phaseConfidence: .high, startsOn: nil, defaultWeek: 3,
            breakAfterWeek: nil, lastTeachingWeek: nil, currentBreakKind: nil, notesWeek: nil,
            term: MockCalendar.unresolvedTerm, calendar: .noCalendar, evidenceItems: []
        )
        let (lines, english) = words().evidence(timeline)
        #expect(lines == ["A", "B"])
        #expect(english)
    }

    @Test("dates used: Canvas's dates, the school's breaks and exams named as the university's")
    func canvasWithSchoolBreaks() {
        let rows = words().datesUsed(
            term(anchor: .lmsTerm, teaching: [fall], breaks: [readingWeek], examsEnd: "2026-12-19"),
            evidence: [item("lms_term_dates"), item("institution_breaks", ["session": "20269"])]
        )
        let school = en("calendar.where.fromCalendar")
        #expect(rows.map(\.label) == [
            en("calendar.where.source"), en("calendar.where.weekOne"), en("calendar.where.firstClass"),
            en("calendar.where.lastClass"), en("calendar.where.breaks"), en("calendar.where.examsEnd"),
        ])
        #expect(texts(rows[0]) == [en("calendar.anchorTitle.lms_term")])
        #expect(texts(rows[1]) == ["Week of Sep 7, 2026"])
        #expect(texts(rows[2]) == ["Sep 8, 2026"])
        // Canvas gave the last day: only the breaks and exams are the university's.
        #expect(texts(rows[3]) == ["Dec 4, 2026"])
        #expect(texts(rows[4]) == ["Reading week: Oct 26, 2026 – Oct 30, 2026", school])
        #expect(rows[4].lines[1].secondary)
        #expect(texts(rows[5]) == ["Dec 19, 2026", school])
    }

    @Test("dates used: the student's last day alone, and a break's own wording as written")
    func studentEnd() {
        let named = CalendarBreak(kind: .other, span: DateSpan(start: "2026-11-09", end: "2026-11-13"), numbered: false, label: "Fall Break (no classes)")
        let rows = words().datesUsed(
            term(anchor: .lmsCourseDates, teaching: [fall], breaks: [named]),
            evidence: [item("lms_course_dates"), item("student_end_used", ["end": "2026-12-04"])]
        )
        #expect(texts(rows[3]) == ["Dec 4, 2026", en("calendar.where.setByYou")])
        #expect(rows[4].lines.map(\.verbatim) == [false, true])
        #expect(texts(rows[4]) == ["Break: Nov 9, 2026 – Nov 13, 2026", "Fall Break (no classes)"])
    }

    @Test("dates used: where confirmed dates came from")
    func provenance() {
        let user = term(anchor: .studentConfirmed, teaching: [fall], origin: .user)
        #expect(texts(words().datesUsed(user, evidence: [])[0]) == [en("calendar.anchorTitle.student_confirmed"), en("calendar.origin.user")])
        let label = AiLabel(backendLabel: "Demo Cloud", model: "demo-model-1", createdAt: TestClock.now)
        let read = term(anchor: .studentConfirmed, teaching: [fall], origin: .ai, aiLabel: label)
        #expect(words().provenance(read) == "Dates read from the syllabus by Demo Cloud · demo-model-1 on Sep 25, 2026, confirmed by you")
        let app = term(anchor: .studentConfirmed, teaching: [fall], origin: .aiApp)
        #expect(words().provenance(app) == en("calendar.origin.ai_appNoLabel"))
        // Only the student's dates say where they came from.
        #expect(words().provenance(term(anchor: .lmsTerm, teaching: [fall], origin: .scan)) == nil)
    }

    @Test("dates used: nothing without dates; a last day alone is the student's")
    func noDates() {
        #expect(words().datesUsed(MockCalendar.unresolvedTerm, evidence: []).isEmpty)
        let rows = words().datesUsed(term(anchor: .noAnchor, studentEnd: "2026-12-04"), evidence: [])
        #expect(rows.count == 1)
        #expect(texts(rows[0]) == ["Dec 4, 2026", en("calendar.where.setByYou")])
    }

    @Test("dates not used: what and why, an end alone said as such")
    func notUsed() {
        let lines = words().datesNotUsed([
            RejectedDates(source: .lmsTerm, start: "2026-05-01", end: "2027-01-31", reason: .longerThanTeachingTerm, endOnly: false),
            RejectedDates(source: .lmsCourseDates, start: nil, end: "2027-04-30", reason: .endOutsideSessionWindow, endOnly: true),
        ])
        #expect(lines.map(\.what) == [
            "Canvas term dates: May 1, 2026 – Jan 31, 2027",
            "Canvas course dates: the end date, Apr 30, 2027, isn't used.",
        ])
        #expect(lines.map(\.why) == [
            en("calendar.reject.longer_than_teaching_term"), en("calendar.reject.end_outside_session_window"),
        ])
    }
}
