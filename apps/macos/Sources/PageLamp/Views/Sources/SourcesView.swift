// Sources & Sync (spec §3.3). One section per source with its status, live progress, problem
// callout, Sync, Replace… and Remove…; the last run's results until Hide Results; the S17 busy
// callout; the short disclosure, always. Add Source… (toolbar, File menu, the empty state, a
// folder dropped on the page), Replace and Remove present their sheets here. A fix elsewhere
// (the capsule's bubble, a course header, "Open Sources & Sync" under a source problem) lands
// here scrolled to its source, which is highlighted for a moment.

import SwiftUI
import PageLampKit
import PageLampModel

struct SourcesView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// A folder is dragged over the page.
    @State private var dropTargeted = false

    var body: some View {

        let _ = PerfProbe.bodyRan("sourcesView")  // the perf probe's body counter: does nothing unless it runs
        @Bindable var model = model
        ScrollViewReader { proxy in
            ScrollView {
                SourcesPage()
            }
            // Bring the source a fix asked for into view once the page is on screen (again for a
            // repeated request); no scrolling animation under Reduce Motion.
            .task(id: model.sourceHighlight) {
                guard let highlight = model.sourceHighlight else { return }
                // Arriving from another page: let the rows lay out first.
                await Task.yield()
                withAnimation(reduceMotion ? nil : PLMotion.calm) {
                    proxy.scrollTo(highlight.sourceId, anchor: .top)
                }
            }
        }
        .scrollEdgeEffectStyle(.soft, for: .bottom)
        // A folder dropped anywhere on the page opens Add Source with it filled in.
        .dropDestination(for: URL.self) { items, _ in
            guard let folder = items.first(where: \.hasDirectoryPath) else { return false }
            model.showAddSource(folder: folder.path(percentEncoded: false))
            return true
        } isTargeted: { dropTargeted = $0 }
        .overlay { if dropTargeted { FolderDropOutline() } }
        .accessoryBar()
        .navigationTitle(l10n("mac.nav.sources"))
        .navigationSubtitle(l10n("sources.description"))
        // Sync All, unless a rejected secret's Replace… outranks it (spec §3.0).
        .primaryActionCandidates(model.sourcesPrimaryCandidates)
        .sheet(item: $model.sourceSheet) { sheet in
            SourceSheetContent(sheet: sheet)
                .pageLampEnvironment(model)
                .presentationSizing(.form)
        }
        .sourceRemovalDialog(model)
        .onAppear { model.showsSourcesPage = true }
        .onDisappear { model.showsSourcesPage = false }
    }
}

/// The sheet `model.sourceSheet` asks for.
private struct SourceSheetContent: View {
    let sheet: SourceSheet
    @Environment(AppModel.self) private var model

    var body: some View {
        // Closes this sheet only: another may have taken its place meanwhile.
        let done = { if model.sourceSheet?.id == sheet.id { model.sourceSheet = nil } }
        switch sheet {
        case .add(let folder):
            AddSourceSheet(model: model, folder: folder, done: done)
        case .replace(let source):
            ReplaceSecretSheet(model: model, source: source, done: done)
        case .removed(let source, let removal):
            SourceRemovalResultSheet(source: source, outcome: .success(removal), done: done)
        case .removeFailed(let source, let failure):
            SourceRemovalResultSheet(source: source, outcome: .failure(failure), done: done)
        }
    }
}

/// "Drop to add as a course folder": a dashed outline over the page while a folder hovers.
private struct FolderDropOutline: View {
    @Environment(\.l10n) private var l10n

    var body: some View {
        RoundedRectangle(cornerRadius: PLRadius.callout)
            .strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
            .background(Color.accentColor.opacity(0.06), in: .rect(cornerRadius: PLRadius.callout))
            .overlay {
                Label(l10n("mac.sources.drop"), systemImage: "folder.badge.plus")
                    .font(PLType.headline.font)
                    .foregroundStyle(.tint)
            }
            .padding(PLSpace.s4)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// The page's document: rendered in the scroll view and by the snapshot harness.
package struct SourcesPage: View {
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    package init() {}

    package var body: some View {

        let _ = PerfProbe.bodyRan("sourcesPage")  // the perf probe's body counter: does nothing unless it runs
        let rows = model.sourceOutlineRows  // not the running source's numbers: see `AppModel.syncOutline`
        ReadingPage {
            LampBand(lit: false) {
                PageHeader(title: l10n("mac.nav.sources"), subtitle: l10n("sources.description"))
            }
        } content: {
            ReadingColumn(spacing: PLSpace.s6) {
                if model.externalSyncRunning {
                    BusyCallout()
                }
                if let run = model.lastRun, !model.isSyncing {
                    LastRunBar(run: run)
                }
                if rows.isEmpty {
                    EmptyState(
                        symbol: "folder.badge.plus",
                        title: l10n("sources.empty.title"),
                        message: l10n("sources.empty.description")
                    ) {
                        Button(l10n("mac.actions.addYourFirstSource")) { model.showAddSource() }
                            .arbitratedButtonStyle(.pagePrimary)
                    }
                    .padding(.vertical, PLSpace.s8)
                } else {
                    ForEach(rows) { row in
                        SourceSection(row: row, highlighted: model.sourceHighlight?.sourceId == row.id)
                            .id(row.id)
                    }
                }
                // The short disclosure, always (spec §3.3).
                Label {
                    Text(l10n("common.disclosure.short"))
                        .paragraphLineSpacing()
                        .fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "lock.shield")
                        .symbolRenderingMode(.hierarchical)
                }
                .font(PLType.callout.font)
                .foregroundStyle(.secondary)
            }
        }
        .primaryActionCandidates(model.sourcesPrimaryCandidates)
    }
}

/// S17: another process (usually the command line) holds the sync lock. Sync buttons are
/// disabled until Check Again finds it finished.
private struct BusyCallout: View {
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @State private var checking = false

    var body: some View {
        Callout(
            tone: .info,
            symbol: "hourglass",
            title: l10n("sources.busy.title"),
            message: l10n("common.sync.busy")
        ) {
            Button(l10n("mac.actions.checkAgain")) {
                checking = true
                Task {
                    await model.refresh()
                    checking = false
                }
            }
            .buttonStyle(.bordered)
            .disabled(checking)
        }
    }
}

/// The last finished run: its outcome and time, and Hide Results (each source shows its own
/// part under "Last run").
private struct LastRunBar: View {
    let run: SyncRun
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        let ok = run.results.allSatisfy(\.ok)
        HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
            Image(systemName: ok ? "checkmark.circle" : "exclamationmark.triangle")
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(ok ? PLColor.success : PLColor.warning)
                .accessibilityHidden(true)
            Text(ok ? l10n("common.sync.done") : l10n("common.sync.doneWithErrors"))
                .font(PLType.headline.font)
            Text(verbatim: "·")
                .foregroundStyle(.tertiary)
                .accessibilityHidden(true)
            Text(run.finishedAt.formatted(.dateTime.hour().minute().locale(l10n.locale)))
                .monospacedDigit()
                .foregroundStyle(.secondary)
            Spacer(minLength: PLSpace.s4)
            Button(l10n("mac.actions.hideResults")) { model.hideResults() }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityLabel(l10n("sources.progress.dismissLabel"))
        }
        .font(PLType.body.font)
        .accessibilityElement(children: .contain)
    }
}
