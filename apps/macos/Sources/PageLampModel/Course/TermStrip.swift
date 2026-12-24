// A proposed term as a picture: where its teaching, breaks, exams and today are between its first and
// its last day, each as a part of the whole.

import Foundation
import PageLampKit

public struct TermStrip: Equatable, Sendable {
    /// A stretch of days, from 0 (the term's first day) to 1 (its last).
    public struct Part: Equatable, Sendable {
        public let start: Double
        public let width: Double
    }

    public let teaching: [Part]
    public let breaks: [Part]
    public let exams: Part?
    /// nil: outside the term.
    public let today: Double?

    /// nil without a first class.
    public init?(_ term: CourseCalendar, today: String, calendar: Calendar) {
        func day(_ iso: String) -> Double? {
            IsoDate.date(from: iso, calendar: calendar).map { Double(calendar.dateComponents([.day], from: .distantPast, to: $0).day ?? 0) }
        }
        let starts = term.segments.compactMap { day($0.firstClass) }
        let ends = term.segments.compactMap { day($0.lastClass ?? $0.firstClass) } + [term.examPeriod.flatMap { day($0.end) }].compactMap(\.self)
        guard let from = starts.min(), let last = ends.max() else { return nil }
        let length = max(last - from, 7)
        func part(_ start: String, _ end: String) -> Part? {
            guard let first = day(start), let last = day(end) else { return nil }
            let start = min(max((first - from) / length, 0), 1)
            // One day is still to be seen.
            return Part(start: start, width: min(max((last - first) / length, 0.008), 1 - start))
        }
        teaching = term.segments.compactMap { part($0.firstClass, $0.lastClass ?? $0.firstClass) }
        breaks = term.breaks.compactMap { part($0.span.start, $0.span.end) }
        exams = term.examPeriod.flatMap { part($0.start, $0.end) }
        self.today = day(today).map { ($0 - from) / length }.flatMap { (0 ... 1).contains($0) ? $0 : nil }
    }
}
