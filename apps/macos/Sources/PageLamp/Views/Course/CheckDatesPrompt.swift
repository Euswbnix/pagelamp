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
        }
        if let failure = dates.confirmFailure {
            Text(failure.localizedDescription(in: l10n))
                .font(PLType.body.font)
                .foregroundStyle(PLColor.danger)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}
