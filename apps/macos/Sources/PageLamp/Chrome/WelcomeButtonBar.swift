// The welcome window's step bar (spec §3.6, §1.3 table): sibling `.glass` / `.glassProminent`
// buttons in one GlassEffectContainer, pinned with `safeAreaBar` so the steps scroll under it,
// with no slab behind them. Chrome/ is the only folder that may use glass.

import SwiftUI

/// One button of the bar.
struct WelcomeBarButton {
    var title: String
    var systemImage: String?
    var disabled = false
    /// Said by VoiceOver and shown as help (why it is disabled).
    var hint: String?
    var action: () -> Void
}

extension View {
    /// Pins the step bar to the bottom of the welcome window's scroll view.
    func welcomeButtonBar(secondary: WelcomeBarButton?, primary: WelcomeBarButton?) -> some View {
        scrollEdgeEffectStyle(.soft, for: .bottom)
            .safeAreaBar(edge: .bottom) {
                WelcomeButtonBar(secondary: secondary, primary: primary)
            }
    }
}

private struct WelcomeButtonBar: View {
    let secondary: WelcomeBarButton?
    let primary: WelcomeBarButton?

    var body: some View {
        GlassEffectContainer {
            HStack(spacing: PLSpace.s3) {
                if let secondary {
                    button(secondary)
                        .buttonStyle(.glass)
                }
                Spacer(minLength: 0)
                if let primary {
                    button(primary)
                        .buttonStyle(.glassProminent)
                        .keyboardShortcut(.defaultAction)
                }
            }
            .controlSize(.large)
            .padding(.horizontal, PLSpace.s5)
            .padding(.bottom, PLSpace.s4)
        }
    }

    private func button(_ item: WelcomeBarButton) -> some View {
        Button(action: item.action) {
            if let symbol = item.systemImage {
                Label(item.title, systemImage: symbol)
                    .labelStyle(.titleAndIcon)
            } else {
                Text(item.title)
            }
        }
        .disabled(item.disabled)
        .help(item.hint ?? "")
        .accessibilityHint(item.hint ?? "")
    }
}
