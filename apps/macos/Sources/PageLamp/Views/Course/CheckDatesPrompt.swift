// "Check this course's dates" (the desktop's CheckDatesPrompt): once, for dates kept from version
// 0.1 the student never confirmed. "These dates are right" confirms them; "Edit Dates…" goes to
// where the dates are set. Saving or clearing the dates ends it too (the core drops the mark).

import SwiftUI
import PageLampKit
import PageLampModel

struct CheckDatesPrompt: View {
    let dates: CourseDatesModel
    let edit: () -> Void

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s2) {
            Callout(
                tone: .info, symbol: "calendar",
                title: l10n("calendar.checkDates.title"), message: l10n("calendar.checkDates.body")
            ) {
                Button(l10n("calendar.checkDates.confirm")) {
                    Task {
                        if await dates.confirmDates(using: model) {
                            AccessibilityNotification.Announcement(l10n("calendar.checkDates.confirmed")).post()
                        }
                    }
                }
                .disabled(dates.confirming)
                Button(l10n("mac.course.dates.edit"), action: edit)
                    .disabled(dates.confirming)
            }
            if let failure = dates.confirmFailure {
                let text = failure.localizedDescription(in: l10n)
                Text(text)
                    .font(PLType.body.font)
                    .foregroundStyle(PLColor.danger)
                    .fixedSize(horizontal: false, vertical: true)
                    .onAppear { AccessibilityNotification.Announcement(text).post() }
                    // Said again when the next try fails the same way.
                    .onChange(of: dates.confirmFailures) {
                        if let failure = dates.confirmFailure {
                            AccessibilityNotification.Announcement(failure.localizedDescription(in: l10n)).post()
                        }
                    }
            }
        }
    }
}
