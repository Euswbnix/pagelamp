// The Deadlines page (the desktop's DeadlinesPage): every deadline of the courses that show. Open, by day,
// for 30 days or 120; above it the exams ahead, folded below it what is past and not ticked, and what is done and who says so. The
// rows and their boxes are the course section's (`DeadlineRow`). The band is unlit: only this week is lit.

import SwiftUI
import PageLampKit
import PageLampModel

struct DeadlinesView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        ScrollView {
            DeadlinesPage()
        }
        .scrollEdgeEffectStyle(.soft, for: .bottom)
        .accessoryBar()
        .navigationTitle(l10n("deadlines.title"))
        .savesCalendarFile(model.deadlinesPage.file)
        .task { await model.deadlinesPage.open(using: model) }
        .onDisappear { model.deadlinesPage.close() }
    }
}

/// The page's document: rendered in the scroll view and by the snapshot harness.
package struct DeadlinesPage: View {
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @AccessibilityFocusState private var openFocused: Bool

    package init() {}

    package var body: some View {
        let _ = PerfProbe.bodyRan("deadlinesPage")  // the perf probe's body counter: does nothing unless it runs
        @Bindable var page = model.deadlinesPage
        ReadingPage {
            LampBand(lit: false) {
                PageHeader(title: l10n("deadlines.title"), subtitle: summary(page.content.value))
            }
        } content: {
            // The days are rows of the page's lazy column themselves: only those on screen are built.
            ReadingColumn(spacing: PLLayout.dayGroupGap) {
                switch page.content {
                case .loading:
                    CoursePlaceholderRows(rows: 6)
                case .failed(let failure):
                    SectionError(title: l10n("deadlines.errorTitle"), message: failure.localizedDescription(in: l10n)) {
                        Task { await page.load(using: model) }
                    }
                case .loaded(let content):
                    if page.file.saved != nil || page.file.failure != nil {
                        CalendarFileResult(file: page.file)
                            .padding(.bottom, PLLayout.sectionGap - PLLayout.dayGroupGap)
                    }
                    if page.exams.value?.isEmpty != true, page.exams != .loading {
                        ExamsAheadSection(exams: page.exams) { Task { await page.load(using: model) } }
                            .padding(.bottom, PLLayout.sectionGap - PLLayout.dayGroupGap)
                    }
                    open(content, page: page)
                    if !content.past.isEmpty {
                        FoldedDeadlines(
                            title: l10n.plural("deadlines.past.title", count: content.past.count),
                            hint: l10n("deadlines.past.hint", ["days": l10n.number(DeadlinesPageModel.daysBack)]),
                            deadlines: content.past, today: content.today, expanded: $page.showsPast
                        )
                    }
                    if !content.done.isEmpty {
                        FoldedDeadlines(
                            title: l10n.plural("deadlines.done.title", count: content.done.count), hint: l10n("deadlines.done.hint"),
                            deadlines: content.done, today: content.today, expanded: $page.showsDone
                        )
                    }
                }
            }
        }
        .environment(\.keptDeadlines, page.kept)
    }

    /// "12 open in the next 30 days"; nothing to say without any.
    private func summary(_ content: DeadlinesPageModel.Content?) -> String? {
        guard let content, content.toDo > 0 else { return nil }
        return l10n.plural("deadlines.summary", count: content.toDo, ["days": l10n.number(content.days)])
    }

    @ViewBuilder
    private func open(_ content: DeadlinesPageModel.Content, page: DeadlinesPageModel) -> some View {
        SectionHeader(title: l10n("deadlines.open.title"))
            .accessibilityFocused($openFocused)
        if content.open.isEmpty {
            nothing(content)
        }
        ForEach(content.open) { day in
            DeadlineDay(day: day, today: content.today)
        }
        if let failure = page.failure {
            SectionError(title: l10n("deadlines.errorTitle"), message: failure.localizedDescription(in: l10n)) {
                Task { await page.load(using: model) }
            }
        }
        if content.days < DeadlinesPageModel.moreDays, !(content.isEmpty && model.sources.isEmpty) {
            Button(l10n("mac.actions.showMoreDays", ["days": l10n.number(DeadlinesPageModel.moreDays)])) {
                Task {
                    await page.showMore(using: model)
                    // The button is gone once they are in: VoiceOver goes on from what it opened.
                    if page.content.value?.days == DeadlinesPageModel.moreDays { openFocused = true }
                }
            }
            .buttonStyle(.bordered)
            .disabled(page.isLoadingMore)
        }
    }

    /// Why there is nothing to do, and what would bring something.
    @ViewBuilder
    private func nothing(_ content: DeadlinesPageModel.Content) -> some View {
        if !content.isEmpty {
            QuietState(
                symbol: "calendar", title: l10n("deadlines.open.nothing", ["days": l10n.number(content.days)]),
                message: l10n("deadlines.open.nothingHint")
            ) { EmptyView() }
        } else if model.sources.isEmpty {
            QuietState(symbol: "calendar", title: l10n("deadlines.empty.noSources"), message: l10n("deadlines.empty.noSourcesDescription")) {
                Button(l10n("mac.actions.addASource")) { model.showAddSource() }
                    .buttonStyle(.bordered)
            }
        } else if content.days < DeadlinesPageModel.moreDays {
            // Between terms there can be nothing for a month: that isn't "no deadlines".
            QuietState(symbol: "calendar", title: l10n("deadlines.open.nothing", ["days": l10n.number(content.days)])) { EmptyView() }
        } else {
            QuietState(symbol: "calendar", title: l10n("deadlines.empty.title"), message: l10n("deadlines.empty.description")) {
                Button(l10n("mac.actions.openSourcesAndSync")) { model.destination = .sources }
                    .buttonStyle(.bordered)
            }
        }
    }
}

/// One day: its heading on the left as in Next 7 Days, or above its rows where the column is narrow.
struct DeadlineDay: View {
    nonisolated static let headingAboveBelow: CGFloat = 440

    let day: ThisWeekDigest.DayGroup
    let today: String

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.detailColumnWidth) private var detailWidth

    var body: some View {
        let compact = ReadingMeasure.isColumn(of: detailWidth, narrowerThan: Self.headingAboveBelow)
        let text = ThisWeekText(l10n: l10n, calendar: model.calendar, now: model.clock())
        let layout = compact
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: PLSpace.s1))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: PLSpace.s4))
        layout {
            VStack(alignment: .leading, spacing: 2) {
                Text(text.dayTitle(day.day))
                    .font(PLType.body.font.weight(.semibold))
                Text(text.dayDate(day.day))
                    .font(PLType.callout.font)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            .frame(width: compact ? nil : PLLayout.deadlineDayColumn, alignment: .leading)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            DeadlineList(deadlines: day.deadlines, today: today, isPast: false, showsDay: false, showsCourse: true)
        }
    }
}

/// A list that is closed at first.
private struct FoldedDeadlines: View {
    let title: String
    let hint: String
    let deadlines: [Deadline]
    let today: String
    @Binding var expanded: Bool

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(hint)
                    .font(PLType.callout.font)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                PortionedDeadlines(deadlines: deadlines, today: today)
            }
            .padding(.top, PLSpace.s2)
        } label: {
            Text(title)
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
        }
    }
}

/// The rows of a list just unfolded: a few with the click, more every other frame. A screen full of them
/// at once held the window for 48 ms. Those below the screen are built as it scrolls (`isLazy`), so past a
/// screen full the rest comes at once: however long the list, it is complete after a third of a second.
struct PortionedDeadlines: View {
    nonisolated static let portion = 4
    /// More rows than a tall window shows.
    nonisolated static let screenful = 40

    let deadlines: [Deadline]
    let today: String
    /// How many rows may show; `.max` once all of them do, however many a refresh adds.
    @State private var shown: Int
    @State private var frames = NextFrame()

    init(deadlines: [Deadline], today: String) {
        self.deadlines = deadlines
        self.today = today
        _shown = State(initialValue: Self.next(after: 0, of: deadlines.count))
    }

    /// How many rows may show after `shown` of `count`.
    nonisolated static func next(after shown: Int, of count: Int) -> Int {
        let next = shown + portion
        return next < min(count, screenful) ? next : .max
    }

    var body: some View {
        DeadlineList(deadlines: deadlines, today: today, isPast: true, showsCourse: true, isLazy: true, limit: shown)
            .onAppear { showMore() }
            .onDisappear { frames.cancel() }
    }

    private func showMore() {
        guard shown < .max else { return }
        frames.run(afterFrames: 2) {
            shown = Self.next(after: shown, of: deadlines.count)
            showMore()
        }
    }
}
