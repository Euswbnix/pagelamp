// What the last Save, Clear or Undo of the course's dates did, on the course page above its
// section, wherever the form was opened from (the desktop says it in toasts): "Saved, and used in
// 3 other courses" with Undo, the courses the dates weren't used in and why, and what Undo put
// back; and why the form couldn't open. Undo is offered while it can still run (Edit ▸ Undo runs
// the same); it goes once those courses' dates change again. VoiceOver hears each line, the same
// one again too.

import SwiftUI
import PageLampKit
import PageLampModel

struct DatesOutcomeLine: View {
    let dates: CourseDatesModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {

        let _ = PerfProbe.bodyRan("outcomeLine")  // the perf probe's body counter: does nothing unless it runs
        if let outcome = dates.outcome {
            let words = words(outcome)
            Callout(tone: words.tone == .success ? .success : words.tone == .warning ? .warning : .danger, title: words.title, message: words.lines.isEmpty ? nil : words.lines.joined(separator: "\n")) {
                if case .given(let given) = outcome, model.datesUndo.isLive(given.undoId) {
                    Button(l10n("calendar.sameSession.undo")) {
                        Task { await dates.undo(given, using: model) }
                    }
                    .disabled(dates.undoing)
                }
                Button(l10n("mac.actions.dismiss")) { dates.dismissOutcome() }
            }
            .onAppear { announce(words) }
            .onChange(of: dates.outcomeSaid) {
                if let outcome = dates.outcome { announce(self.words(outcome)) }
            }
        }
        if let failure = dates.openFailure {
            // The form couldn't be read to open.
            let text = failure.localizedDescription(in: l10n)
            Callout(tone: .danger, title: text, message: nil) {
                Button(l10n("mac.actions.dismiss")) { dates.dismissOpenFailure() }
            }
            .onAppear { AccessibilityNotification.Announcement(text).post() }
            .onChange(of: dates.openFailures) {
                if let failure = dates.openFailure {
                    AccessibilityNotification.Announcement(failure.localizedDescription(in: l10n)).post()
                }
            }
        }
    }

    private struct Words {
        enum Tone { case success, warning, danger }
        var tone: Tone
        var title: String
        var lines: [String] = []
    }

    private func words(_ outcome: DatesOutcome) -> Words {
        switch outcome {
        case .proposalAccepted:
            return Words(tone: .success, title: l10n("proposals.card.accepted"))
        case .proposalDismissed:
            return Words(tone: .success, title: l10n("proposals.card.dismissed"))
        case .saved(let skipped):
            return Words(tone: .success, title: l10n("calendar.form.saved"), lines: skipped.map(skippedLine))
        case .cleared:
            return Words(tone: .success, title: l10n("calendar.form.cleared"))
        case .given(let given):
            return Words(
                tone: .success,
                title: l10n.plural("calendar.sameSession.saved", count: given.applied.count),
                lines: given.skipped.map(skippedLine)
            )
        case .notGiven(let skipped):
            let lines = skipped.map(skippedLine)
            return Words(tone: .warning, title: lines.first ?? "", lines: Array(lines.dropFirst()))
        case .undone(let restored, let left):
            let leftLine = left.isEmpty ? nil : l10n.plural(
                "calendar.sameSession.undoLeft", count: left.count, ["courses": left.joined(separator: ", ")]
            )
            guard restored > 0 else { return Words(tone: .warning, title: leftLine ?? "") }
            return Words(
                tone: .success,
                title: l10n.plural("calendar.sameSession.undone", count: restored),
                lines: leftLine.map { [$0] } ?? []
            )
        case .undoFailed:
            return Words(tone: .danger, title: l10n("calendar.sameSession.undoFailed"))
        }
    }

    /// "Not used in DEM240H5: …", one sentence per reason.
    private func skippedLine(_ skipped: DatesOutcome.Given.Skipped) -> String {
        l10n.plural(
            // The form has a name of its own here (the Tauri app's section is "Course dates").
            skipped.reason == .ownCalendar ? "mac.course.dates.skippedOwnCalendar" : "calendar.sameSession.skipped.\(skipped.reason.key)",
            count: skipped.courses.count,
            ["courses": skipped.courses.joined(separator: ", ")]
        )
    }

    private func announce(_ words: Words) {
        AccessibilityNotification.Announcement(([words.title] + words.lines).joined(separator: " ")).post()
    }
}

extension ApplySkipReason {
    /// Its name in the texts (`calendar.sameSession.skipped.<key>`).
    var key: String {
        switch self {
        case .notSameSession: "not_same_session"
        case .fromCourse: "from_course"
        case .noDates: "no_dates"
        case .startsLate: "starts_late"
        case .datesNotConfirmed: "dates_not_confirmed"
        case .ownCalendar: "own_calendar"
        case .unknownCourse: "unknown_course"
        }
    }
}
