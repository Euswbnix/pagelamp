// The AI disclosure (ARCHITECTURE rule 8; spec §3.4, §3.5 Privacy): the full sentence, never
// collapsed or truncated, with when the student confirmed it. A privacy callout; never glass.

import SwiftUI
import PageLampModel

extension EnvironmentValues {
    /// When the student confirmed the AI disclosure (the welcome window or Add Source's gate;
    /// kept in the app's settings until the core shares it, spec §13 #1); nil: "You haven't
    /// confirmed this yet…". `pageLampEnvironment(_:)` sets it from the model.
    @Entry package var disclosureAcknowledgedAt: Date? = nil
}

struct DisclosureBlock: View {
    /// "What your AI app can read" (Connect).
    var title: String

    @Environment(\.l10n) private var l10n

    var body: some View {
        Callout(tone: .privacy, title: title, message: l10n("common.disclosure.full")) {
            DisclosureAcknowledgement()
        }
    }
}

/// "✓ You confirmed this on Sep 26, 2026." or "You haven't confirmed this yet…" (glyph + words).
struct DisclosureAcknowledgement: View {
    @Environment(\.l10n) private var l10n
    @Environment(\.disclosureAcknowledgedAt) private var acknowledgedAt

    var body: some View {
        Label {
            Text(text)
                .fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: acknowledgedAt == nil ? "circle.dashed" : "checkmark.circle")
                .foregroundStyle(acknowledgedAt == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(PLColor.success))
        }
        .font(PLType.callout.font)
        .foregroundStyle(.secondary)
    }

    private var text: String {
        guard let acknowledgedAt else { return l10n("settings.privacy.notAcknowledged") }
        return l10n("common.disclosure.acknowledgedOn", [
            "date": acknowledgedAt.formatted(.dateTime.year().month(.abbreviated).day().locale(l10n.locale)),
        ])
    }
}
