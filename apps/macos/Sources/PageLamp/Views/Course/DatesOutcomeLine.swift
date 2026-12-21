// What the last Save, Clear or Undo of the course's dates did, on the Timeline (the desktop says
// it in toasts): "Saved, and used in 3 other courses" with Undo, the courses the dates weren't
// used in and why, and what Undo put back. Undo is offered while it can still run (Edit ▸ Undo
// runs the same); it goes once those courses' dates change again. VoiceOver hears each line.

import SwiftUI
import PageLampKit
import PageLampModel

struct DatesOutcomeLine: View {
    let dates: CourseDatesModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        if let outcome = dates.outcome {
            let words = words(outcome)
            Callout(tone: words.tone == .success ? .success : words.tone == .warning ? .warning : .danger, title: words.title, message: words.lines.isEmpty ? nil : words.lines.joined(separator: "\n")) {
                if case .given(let given) = outcome, model.datesUndo.isLive(given.undoId) {
                    Button(l10n("calendar.sameSession.undo")) {
                        Task { await dates.undo(given, using: model) }
                    }
                }
                Button(l10n("mac.actions.dismiss")) { dates.dismissOutcome() }
            }
            .onAppear { announce(words) }
            .onChange(of: outcome) { announce(self.words($1)) }
        } else if dates.draft == nil, let failure = dates.saveFailure {
            // The form couldn't be read to open.
            Text(failure.localizedDescription(in: l10n))
                .font(PLType.body.font)
                .foregroundStyle(PLColor.danger)
                .fixedSize(horizontal: false, vertical: true)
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
            "calendar.sameSession.skipped.\(skipped.reason.key)",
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
