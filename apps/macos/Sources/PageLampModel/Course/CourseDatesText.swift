// The course dates in words (the desktop's timeline/evidence.ts, DatesUsed and DatesNotUsed): the
// evidence items as sentences, the dates the weeks are counted from with where each came from, and
// the dates left out with why. Words only: every date and every choice is the core's.

import Foundation
import PageLampKit

/// Wire names of the calendar codes (the keys of the `calendar.*` strings).
public enum CalendarCodes {
    public static func name(_ anchor: TermAnchorSource) -> String {
        switch anchor {
        case .studentConfirmed: "student_confirmed"
        case .lmsCourseDates: "lms_course_dates"
        case .lmsTerm: "lms_term"
        case .folderConfig: "folder_config"
        case .institutionCalendar: "institution_calendar"
        case .sameSession: "same_session"
        case .publishedWeekLabels: "published_week_labels"
        case .noAnchor: "none"
        }
    }

    public static func name(_ origin: CalendarOrigin) -> String {
        switch origin {
        case .user: "user"
        case .legacy: "legacy"
        case .scan: "scan"
        case .ai: "ai"
        case .aiApp: "ai_app"
        case .restored: "restored"
        }
    }

    public static func name(_ kind: BreakKind) -> String {
        switch kind {
        case .readingWeek: "reading_week"
        case .holiday: "holiday"
        case .winterBreak: "winter_break"
        case .other: "other"
        }
    }

    public static func name(_ reason: RejectReason) -> String {
        switch reason {
        case .longerThanTeachingTerm: "longer_than_teaching_term"
        case .shorterThanTeachingTerm: "shorter_than_teaching_term"
        case .startsLongBeforeActivity: "starts_long_before_activity"
        case .startsBeforeSessionWindow: "starts_before_session_window"
        case .endOutsideSessionWindow: "end_outside_session_window"
        case .endsSoonAfterStart: "ends_soon_after_start"
        case .startsAfterEnd: "starts_after_end"
        case .conflictsWithStrongerSource: "conflicts_with_stronger_source"
        }
    }
}

public struct CourseDatesText: Sendable {
    /// One row of "Dates used": its label and its lines (the value first, notes after it).
    public struct Row: Equatable, Sendable {
        public let label: String
        public let lines: [Line]
    }

    public struct Line: Equatable, Sendable {
        public let text: String
        /// A note under the value (where a date came from), or a break's own wording.
        public let secondary: Bool
        /// Text written by someone else (a syllabus's name for a break), shown as it is.
        public let verbatim: Bool

        init(_ text: String, secondary: Bool = false, verbatim: Bool = false) {
            self.text = text
            self.secondary = secondary
            self.verbatim = verbatim
        }
    }

    /// One date "Dates not used" lists, and why.
    public struct NotUsed: Equatable, Sendable {
        public let what: String
        public let why: String
    }

    public let l10n: L10n
    public let calendar: Calendar

    public init(l10n: L10n, calendar: Calendar) {
        self.l10n = l10n
        self.calendar = calendar
    }

    // MARK: Dates

    /// "Sep 8, 2026" / "2026年9月8日".
    public func date(_ iso: String) -> String {
        guard let day = IsoDate.date(from: iso, calendar: calendar) else { return iso }
        return day.formatted(style.year().month(.abbreviated).day())
    }

    /// "Sep 8, 2026 – Dec 8, 2026", or "From Sep 8, 2026" without an end.
    public func span(_ start: String, _ end: String?) -> String {
        guard let end else { return l10n("calendar.where.spanOpen", ["start": date(start)]) }
        return l10n("calendar.where.span", ["start": date(start), "end": date(end)])
    }

    private var style: Date.FormatStyle {
        Date.FormatStyle(locale: l10n.locale, calendar: calendar, timeZone: calendar.timeZone)
    }

    // MARK: Evidence

    /// "How we worked this out": the items as sentences, without repeats. Without items (an older
    /// core) the English lines as given, and `english` says so.
    public func evidence(_ timeline: CourseTimeline) -> (lines: [String], english: Bool) {
        let english = timeline.evidenceItems.isEmpty
        let lines = english ? timeline.evidence : timeline.evidenceItems.map(evidenceLine)
        var seen = Set<String>()
        return (lines.filter { seen.insert($0).inserted }, english)
    }

    /// One item as a sentence; a code this version doesn't know gets a neutral line. A template
    /// whose optional params are absent has a variant "<code>_no_<param>"; without one, "…"
    /// stands in for them.
    public func evidenceLine(_ item: EvidenceItem) -> String {
        let key = "calendar.evidence.\(item.code)"
        guard item.code != "unknown", l10n.has(key) else { return l10n("calendar.evidence.unknown") }
        var values: [String: String] = [:]
        for param in item.params {
            values[param.key] = value(param)
        }
        let needed = l10n.table.arguments[key] ?? []
        let missing = Array(Set(needed.filter { values[$0] == nil })).sorted()
        guard !missing.isEmpty else { return l10n(key, values) }
        let variant = key + missing.map { "_no_\($0)" }.joined()
        if l10n.has(variant) { return l10n(variant, values) }
        for name in missing {
            values[name] = "…"
        }
        return l10n(key, values)
    }

    /// A param for display: dates in the student's language, known codes translated, counts as
    /// they are, and anything else (a module title, a session code) as written.
    private func value(_ param: EvidenceParam) -> String {
        let (key, value) = (param.key, param.value)
        if Self.isDateKey(key), Self.isIsoDate(value) { return date(value) }
        let codes = ["source": "anchor", "kind": "breakKind", "reason": "reject", "signal": "signal"]
        if let group = codes[key] {
            let text = "calendar.\(group).\(value)"
            return l10n.has(text) ? l10n(text) : value
        }
        return value
    }

    private static func isDateKey(_ key: String) -> Bool {
        ["date", "start", "end", "since", "until", "monday"].contains(key) || key.hasSuffix("_on")
    }

    private static func isIsoDate(_ value: String) -> Bool {
        value.wholeMatch(of: /\d{4}-\d{2}-\d{2}/) != nil
    }

    // MARK: Dates used

    /// "Dates used": the dates the weeks are counted from and where they came from. A source that
    /// gives only some of them (Canvas rarely names a break) is completed from the university's
    /// calendar, as the evidence says: those rows name it. Empty: no dates yet.
    public func datesUsed(_ term: TermResolution, evidence: [EvidenceItem]) -> [Row] {
        let first = term.teaching.first
        let second = term.teaching.dropFirst().first
        func said(_ code: String) -> EvidenceItem? { evidence.first { $0.code == code } }
        func param(_ code: String, _ key: String) -> String? {
            said(code)?.params.first { $0.key == key }?.value
        }
        // Where the last day of classes comes from, when the source of the others names none.
        let endFrom = param("last_class_from", "source")
            ?? (said("institution_calendar") != nil && term.anchor != .institutionCalendar ? "institution_calendar" : nil)
        let schoolEnd = endFrom == "institution_calendar"
        let schoolBreaks = schoolEnd || said("institution_breaks") != nil
        // The student's last day alone, next to another source's week 1.
        let ownEnd = said("student_end_used") != nil
        let halfEnd = param("first_half_end", "end")
        let fromCalendar = l10n("calendar.where.fromCalendar")
        let calendarNote = schoolBreaks ? fromCalendar : nil
        // No such source names an exam period: the course's is the university's.
        let schoolExams = schoolBreaks || endFrom != nil
            || [.lmsCourseDates, .lmsTerm, .folderConfig].contains(term.anchor)
        let endSource = endFrom.flatMap { from in
            schoolEnd ? nil : l10n.has("calendar.anchor.\(from)") ? l10n("calendar.anchor.\(from)") : from
        }
        let otherEnd = endSource.map { l10n("calendar.where.fromSource", ["source": $0]) }
        // An end far outside the session was replaced by the last day of the session's months.
        let sessionEnd = !(evidence.first?.params.contains { $0.key == "end" } ?? false)
            && first?.lastClass != nil && param("end_not_used", "until") == first?.lastClass
        let otherNote = sessionEnd ? l10n("calendar.where.endOfSession") : otherEnd
        let setByYou = l10n("calendar.where.setByYou")
        let endNote = ownEnd ? setByYou : schoolEnd ? calendarNote : otherNote
        let hasDates = term.anchor != .noAnchor || term.weekOneMonday != nil || !term.teaching.isEmpty

        func row(_ label: String, _ value: String, _ notes: String?...) -> Row {
            Row(label: l10n(label), lines: [Line(value)] + notes.compactMap { $0.map { Line($0, secondary: true) } })
        }
        var rows: [Row] = []
        if hasDates {
            rows.append(row(
                "calendar.where.source", l10n("calendar.anchorTitle.\(CalendarCodes.name(term.anchor))"),
                provenance(term)
            ))
        }
        if let monday = term.weekOneMonday {
            rows.append(row("calendar.where.weekOne", l10n("calendar.where.weekOf", ["date": date(monday)])))
        }
        if let first {
            rows.append(row(
                "calendar.where.firstClass", date(first.firstClass),
                said("start_in_break") != nil ? fromCalendar : nil
            ))
            if let last = first.lastClass {
                let half = halfEnd == last ? setByYou : calendarNote
                rows.append(row("calendar.where.lastClass", date(last), second != nil ? half : endNote))
            }
        }
        if let second {
            let whole = schoolEnd || halfEnd != nil
            let start = whole || !schoolBreaks ? calendarNote : l10n("calendar.where.startFromCalendar")
            rows.append(row(
                "calendar.where.secondPart", span(second.firstClass, second.lastClass), start,
                ownEnd ? l10n("calendar.where.endSetByYou") : nil,
                !ownEnd ? endSource.map { l10n("calendar.where.endFromSource", ["source": $0]) } : nil
            ))
        }
        if first == nil, let end = term.studentEnd {
            rows.append(row("calendar.where.lastClass", date(end), setByYou))
        }
        if !term.breaks.isEmpty {
            var lines: [Line] = []
            for item in term.breaks {
                lines.append(Line(l10n("calendar.where.breakItem", [
                    "kind": l10n("calendar.breakKind.\(CalendarCodes.name(item.kind))"),
                    "span": span(item.span.start, item.span.end),
                ])))
                // The syllabus's own wording, shown as it is.
                if !item.label.isEmpty { lines.append(Line(item.label, secondary: true, verbatim: true)) }
            }
            if let calendarNote { lines.append(Line(calendarNote, secondary: true)) }
            rows.append(Row(label: l10n("calendar.where.breaks"), lines: lines))
        }
        if let end = term.examsEnd {
            rows.append(row("calendar.where.examsEnd", date(end), schoolExams ? fromCalendar : nil))
        }
        return rows
    }

    /// Where confirmed dates came from: "Set by you", "Dates read from the syllabus by …".
    public func provenance(_ term: TermResolution) -> String? {
        guard term.anchor == .studentConfirmed, let origin = term.anchorOrigin else { return nil }
        switch origin {
        case .ai, .aiApp:
            let name = CalendarCodes.name(origin)
            guard let label = term.aiLabel else { return l10n("calendar.origin.\(name)NoLabel") }
            let day = label.createdAt.formatted(style.year().month(.abbreviated).day())
            return l10n("calendar.origin.\(name)", ["backend": label.backendLabel, "model": label.model, "date": day])
        default:
            return l10n("calendar.origin.\(CalendarCodes.name(origin))")
        }
    }

    // MARK: Dates not used

    /// "Dates not used": dates a source gave that don't count weeks, each with the reason.
    public func datesNotUsed(_ items: [RejectedDates]) -> [NotUsed] {
        items.map { item in
            let source = l10n("calendar.anchorTitle.\(CalendarCodes.name(item.source))")
            let what: String
            if item.endOnly, let end = item.end {
                what = l10n("calendar.where.notUsedEnd", ["source": source, "date": date(end)])
            } else {
                let dates = item.start.map { span($0, item.end) } ?? item.end.map(date) ?? ""
                what = l10n("calendar.where.notUsedDates", ["source": source, "span": dates])
            }
            return NotUsed(what: what, why: l10n("calendar.reject.\(CalendarCodes.name(item.reason))"))
        }
    }
}
