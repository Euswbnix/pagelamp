// Ticking a deadline off, in any list (`DeadlineMarks`): the box, its menu item, what VoiceOver says and
// does, and the line when it couldn't be saved.

import SwiftUI
import PageLampKit
import PageLampModel

/// The system's check box, without its label (the row is). An empty place of the same width for what can't
/// be done (a class, another event), so that the columns line up.
struct DeadlineTickBox: View {
    static let width: CGFloat = 16

    let deadline: Deadline
    let tick: DeadlineTick

    @Environment(AppModel.self) private var model
    @Environment(\.keptDeadlines) private var kept
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        Group {
            if !DeadlineCodes.canBeDone(deadline) {
                Color.clear.frame(height: 1)
            } else if standIns {
                // Offscreen a check box draws nothing.
                Image(systemName: tick.isDone(deadline) ? "checkmark.square.fill" : "square")
                    .foregroundStyle(tick.isDone(deadline) ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
            } else {
                Toggle(isOn: Binding(
                    get: { tick.isDone(deadline) },
                    set: { model.deadlineMarks.set(deadline, done: $0, in: kept, using: model) }
                )) { EmptyView() }
                    .toggleStyle(.checkbox)
                    .labelsHidden()
            }
        }
        .frame(width: Self.width)
        .accessibilityHidden(true)  // the row is the check box
    }
}

/// "Mark as Done" in a row's menu.
struct DeadlineTickButton: View {
    let deadline: Deadline
    let tick: DeadlineTick

    @Environment(AppModel.self) private var model
    @Environment(\.keptDeadlines) private var kept
    @Environment(\.l10n) private var l10n

    var body: some View {
        if DeadlineCodes.canBeDone(deadline) {
            let done = tick.isDone(deadline)
            Button(l10n(done ? "mac.actions.markNotDone" : "mac.actions.markDone")) {
                model.deadlineMarks.set(deadline, done: !done, in: kept, using: model)
            }
        }
    }
}

extension EnvironmentValues {
    /// The rows ticked in the list this is in, since it was opened; nil: nothing keeps its place.
    @Entry var keptDeadlines: KeptDeadlines? = nil
}

/// What VoiceOver says of the mark, and how it ticks the row off. A row that is a button into its course
/// keeps that as its action and gets "Mark as Done" beside it; any other row is a check box.
private struct DeadlineTickAccessibility: ViewModifier {
    let deadline: Deadline
    let tick: DeadlineTick
    let isButton: Bool

    @Environment(AppModel.self) private var model
    @Environment(\.keptDeadlines) private var kept
    @Environment(\.l10n) private var l10n

    func body(content: Content) -> some View {
        if DeadlineCodes.canBeDone(deadline) {
            let mark = tick.mark(of: deadline)
            let set = { model.deadlineMarks.set(deadline, done: mark == nil, in: kept, using: model) }
            let marked = content
                .accessibilityValue(mark.map { l10n("common.doneBy.\(DeadlineCodes.name($0.by))") } ?? l10n("courses.plan.notDone"))
            if isButton {
                marked.accessibilityAction(named: Text(l10n(mark == nil ? "mac.actions.markDone" : "mac.actions.markNotDone")), set)
            } else {
                marked
                    .accessibilityAddTraits(.isToggle)
                    .accessibilityAction(.default, set)
            }
        } else {
            content
        }
    }
}

/// "Couldn't save that. Try again.", under the row, said once for each time.
private struct DeadlineTickFailure: ViewModifier {
    let tick: DeadlineTick
    @Environment(\.l10n) private var l10n

    func body(content: Content) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            content
            if tick.failed {
                Label {
                    Text(l10n("common.doneBy.failed")).fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "exclamationmark.circle").accessibilityHidden(true)
                }
                .font(PLType.callout.font)
                .foregroundStyle(PLColor.danger)
                .padding(.leading, DeadlineTickBox.width + PLSpace.s3)
            }
        }
        .onChange(of: tick.failures) {
            AccessibilityNotification.Announcement(l10n("common.doneBy.failed")).post()
        }
    }
}

extension View {
    func deadlineTickAccessibility(_ deadline: Deadline, _ tick: DeadlineTick, isButton: Bool = false) -> some View {
        modifier(DeadlineTickAccessibility(deadline: deadline, tick: tick, isButton: isButton))
    }

    func deadlineTickFailure(_ tick: DeadlineTick) -> some View {
        modifier(DeadlineTickFailure(tick: tick))
    }
}
