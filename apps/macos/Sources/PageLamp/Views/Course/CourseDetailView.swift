// Course detail (spec §3.2, M1 read-only): the header band in the lamp (lit for the current
// week), the source problem (S7), then This Week / Deadlines / Timeline (and Explain, M3); the read-only
// inspector column; the toolbar's ‹ › and This Week (Chrome/Toolbars.swift); the accessory bar.
// Editing, the week scrubber, downloads and the term strip are M2.

import SwiftUI
import PageLampKit
import PageLampModel

struct CourseDetailView: View {
    let courseId: String
    /// This course's model, from the window's store (DetailColumn), shared with the inspector.
    let detail: CourseDetailModel
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    /// The main window's: Edit ▸ Undo for dates given to other courses.
    @Environment(\.undoManager) private var undoManager
    @State private var width: CGFloat = PLSize.windowMainWidth

    init(courseId: String, detail: CourseDetailModel) {
        self.courseId = courseId
        self.detail = detail
    }

    var body: some View {
        let _ = PerfProbe.bodyRan("courseView")  // the perf probe's body counter: does nothing unless it runs
        @Bindable var bindable = model
        if let summary = model.course(id: courseId) {
            let ui = model.ui(for: courseId)
            // Only a web address opens as the course website (never a file or script URL).
            let website = Links.web(summary.course.url)
            ScrollView {
                CourseDetailPage(summary: summary, detail: detail)
                    .environment(\.detailColumnWidth, width)
            }
            // A new course starts at the top with fresh content; the inspector, its split view and
            // the window toolbar stay (rebuilding them on every course switch cost ~200 ms).
            .id(courseId)
            .scrollEdgeEffectStyle(.soft, for: .bottom)
            .accessoryBar()
            // .inspector hosts the page and the inspector in their own NSHostingViews, which ask
            // their content for a minimum size on every frame of a sidebar/inspector animation.
            .minimumSizeShield()
            .inspector(isPresented: $bindable.inspectorShown) {
                InspectorColumn(page: detail)
                    .minimumSizeShield()
                    .inspectorColumnWidth(min: PLSize.inspectorMin, ideal: PLSize.inspectorIdeal, max: PLSize.inspectorMax)
            }
            .onDetailWidthChange { width = $0 }
            .focusedSceneValue(\.courseCommands, CourseCommands(
                website: website,
                showAIPolicy: { detail.showInspector(.aiPolicy, in: model) },
                showTermDates: { detail.showDatesForm(in: model) }
            ))
            // A refresh reads this page's parts with the course list (one change for both).
            .onChange(of: courseId, initial: true) {
                model.shownCourse = detail
                PerfProbe.register(courseDetail: detail)  // does nothing unless the probe runs
            }
            .onDisappear {
                if model.shownCourse === detail { model.shownCourse = nil }
            }
            // The form follows the dates in force while it is open (a sync, a Clear or an Undo
            // elsewhere), as the desktop's does.
            .onChange(of: summary.timeline) { _, timeline in
                Task { await detail.dates.follow(timeline, using: model) }
            }
            .sheet(isPresented: datesFormShown) {
                if let draft = detail.dates.draft {
                    CourseDatesSheet(dates: detail.dates, draft: draft, undoManager: undoManager)
                        .presentationSizing(.form)
                        .interactiveDismissDisabled(detail.dates.saving)
                }
            }
            .navigationTitle(summary.course.code ?? summary.course.name)
            // The parts load when the page shows the course, and the week when the student steps
            // to another one. After a refresh they came with the course list: nothing to read.
            .task(id: WeekRequest(week: ui.selectedWeek, summary: summary)) {
                await detail.load(for: summary, using: model)
            }
        } else {
            // S14: the course is gone (removed with its source, or not synced yet).
            EmptyState(
                symbol: "book.closed",
                title: l10n("course.notFound.title"),
                message: l10n("course.notFound.description")
            ) {
                Button(l10n("mac.actions.backToThisWeek")) { model.destination = .thisWeek }
                    .buttonStyle(.bordered)
            }
        }
    }

    private var datesFormShown: Binding<Bool> {
        Binding(
            get: { detail.dates.draft != nil },
            set: { shown in if !shown { detail.dates.closeForm(using: model) } }
        )
    }

    private struct WeekRequest: Hashable {
        var week: UInt32?
        var summary: CourseSummary
    }
}

/// The page's candidates for the window's tinted action. It reads the proposals itself, so that a card
/// that goes, or an answer that lets Accept through, doesn't run the page's body.
private struct CoursePrimaryActions: ViewModifier {
    let source: SourceRecord?
    let timeline: CourseTimeline
    /// Where the Timeline shows them.
    let proposals: CourseProposalsModel?

    func body(content: Content) -> some View {
        content.primaryActionCandidates(
            CourseDetailModel.primaryActionCandidates(source: source, timeline: timeline, proposals: proposals?.cards ?? [])
        )
    }
}

/// The page's document: rendered in the scroll view and by the snapshot harness.
package struct CourseDetailPage: View {
    let summary: CourseSummary
    let detail: CourseDetailModel

    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    package init(summary: CourseSummary, detail: CourseDetailModel) {
        self.summary = summary
        self.detail = detail
    }

    package var body: some View {
        let ui = model.ui(for: summary.course.id)
        let _ = PerfProbe.bodyRan("coursePage")  // the perf probe's body counter: does nothing unless it runs
        // Explain shows only where it's on (else This Week, like the Tauri app's unknown tab).
        let section = ui.section.shown(explain: model.aiExplain)
        // The freshest timeline: the displayed week's, else the course list's.
        let timeline = detail.week.value?.timeline ?? summary.timeline
        let weekLine = CourseWeekLine(
            section: section,
            selectedWeek: ui.selectedWeek,
            currentWeek: timeline.currentWeek,
            outsideTerm: timeline.outsideTerm
        )
        let source = model.sources.first { $0.id == summary.course.sourceId }
        ReadingPage(spacing: PLLayout.sectionGapCourse) {
            LampBand(lit: weekLine.lit) {
                CourseHeader(summary: summary, detail: detail, weekLine: weekLine)
            }
        } content: {
            ReadingColumn(spacing: PLLayout.sectionGapCourse) {
                if let source, let problem = SourceProblem(source: source) {
                    CourseSourceAlert(source: source, problem: problem)
                }
                // Above the section: Save may come from This Week, the inspector or the menu.
                DatesOutcomeLine(dates: detail.dates)
                Group {
                    switch section {
                    case .week:
                        CourseWeekSection(summary: summary, detail: detail)
                    case .deadlines:
                        CourseDeadlinesSection(detail: detail)
                    case .timeline:
                        CourseTimelineSection(timeline: timeline, detail: detail)
                    case .explain:
                        CourseExplainSection(summary: summary, detail: detail, timeline: timeline)
                    }
                }
                .transition(.opacity)
                .id(section)
            }
            .animation(reduceMotion ? PLMotion.reduced : PLMotion.section, value: section)
        }
        .modifier(CoursePrimaryActions(source: source, timeline: timeline, proposals: section == .timeline ? detail.proposals : nil))
        // Explain's run belongs to the course, not to its section: it goes on while another
        // section shows, and stops when the student leaves the course (another course, another
        // page, the window closing).
        .onDisappear {
            detail.leaveExplain()
            // A dates form still being read doesn't open on another page.
            detail.dates.cancelOpen()
        }
        // Explain's model, made when the section shows (also on coming back to the course, whose
        // model left with it) and again for a new service.
        .onChange(of: section, initial: true) { _, section in
            makeExplain(section)
        }
        .onChange(of: model.serviceGeneration) {
            makeExplain(section)
        }
        // A course hidden, AI turned off or materials no longer shareable (from another app)
        // stops a run it no longer allows; so does a refused course once a run says it goes to
        // the cloud.
        .onChange(of: summary) { _, summary in
            detail.explain?.settleHeldStart(summary.course.materialSharing)
            Task { await detail.explain?.stopIfRefused(summary) }
        }
        .onChange(of: detail.explain?.runOnDevice) {
            Task { await detail.explain?.stopIfRefused(summary) }
        }
    }

    private func makeExplain(_ section: CourseSection) {
        guard section == .explain else { return }
        _ = detail.explainModel(using: model)
    }
}

/// S7, course header variant: the course's source failed its last sync.
struct CourseSourceAlert: View {
    let source: SourceRecord
    let problem: SourceProblem
    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        switch problem {
        case .expired(let fix):
            // The fix (Sources & Sync scrolled to the source, with the Replace sheet over it) is
            // the arbiter's candidate (2); `.bordered` while the capsule's tinted bubble shows
            // the same fix.
            Callout(
                tone: .danger,
                symbol: "key",
                title: l10n("course.sourceAlert.expiredTitle"),
                message: l10n("mac.course.sourceAlert.expiredBody")
            ) {
                Button(l10n.fix(fix)) { model.fixSource(source.id) }
                    .arbitratedButtonStyle(.fixSource(source.id))
            }
        case .failed(let kind):
            Callout(
                tone: .warning,
                // "other" has no useful reason to name.
                title: kind == .other
                    ? l10n("course.sourceAlert.failedTitleGeneric")
                    : l10n("course.sourceAlert.failedTitle", ["reason": l10n.sourceError(kind)]),
                message: l10n("mac.course.sourceAlert.failedBody")
            ) {
                Button(l10n("mac.actions.openSourcesAndSync")) { model.showSource(source.id) }
                    .buttonStyle(.bordered)
            }
        }
    }
}

/// The course detail models of the courses shown in this window, created on first use.
/// Not observable itself: each model is, and looking one up never changes what a view shows.
@MainActor
final class CourseDetailStore {
    private var models: [String: CourseDetailModel] = [:]

    func model(for courseId: String) -> CourseDetailModel {
        if let model = models[courseId] { return model }
        let model = CourseDetailModel(courseId: courseId)
        models[courseId] = model
        return model
    }
}
