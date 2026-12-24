// The course inspector (spec §2.6, §3.2 "Inspector"; M1 read-only, M2 editable). The system
// draws the inspector column's glass; its contents are a grouped Form of LabeledContent values,
// never glass. "AI Policy…" opens it scrolled to its section; Term Dates shows the dates in use, and
// its Edit Dates… opens the dates form (a sheet), as Set Term Dates… does. One answer
// can be given here: whether the course's materials may be shared with an AI service (asked before
// an explanation, ExplainSharingQuestion), where Explain is on.

import SwiftUI
import PageLampKit
import PageLampModel

/// What the inspector column holds. Open, the page's course, with the page. Closed, nobody sees it:
/// it is built a few frames after the page (`ClosedInspector`), ready for when the column opens. A
/// view of its own, so that opening and closing don't run the page's body.
struct InspectorColumn: View {
    let page: CourseDetailModel

    @Environment(AppModel.self) private var model
    @State private var closed = ClosedInspector()

    var body: some View {
        let open = model.inspectorShown
        let now = model.course(id: page.courseId).map { ClosedInspector.Content(detail: page, summary: $0) }
        Group {
            if let content = closed.content(for: now, open: open) {
                CourseInspector(summary: content.summary, detail: content.detail)
            } else {
                Color.clear
            }
        }
        .onChange(of: Shown(content: now, open: open), initial: true) { _, shown in
            closed.pageShows(shown.content, open: shown.open)
        }
        .onDisappear { closed.pageGone() }
    }

    private struct Shown: Equatable {
        var content: ClosedInspector.Content?
        var open: Bool
    }
}

struct CourseInspector: View {
    let summary: CourseSummary
    let detail: CourseDetailModel

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {

        let _ = PerfProbe.bodyRan("courseInspector")  // the perf probe's body counter: does nothing unless it runs
        ScrollViewReader { proxy in
            CourseInspectorForm(summary: summary, detail: detail)
                .onChange(of: detail.inspectorRequest, initial: true) { _, request in
                    guard let request else { return }
                    withAnimation(reduceMotion ? nil : PLMotion.quick) {
                        proxy.scrollTo(request.section, anchor: .top)
                    }
                }
        }
    }
}

/// The inspector's sections: AI Policy, Course Materials, Sharing Materials (where Explain is on),
/// Term Dates, Course.
package struct CourseInspectorForm: View {
    package enum Layout {
        /// The inspector: a grouped Form.
        case form
        /// The same sections in a plain stack (snapshots: ImageRenderer can't draw a Form).
        case stack
    }

    let summary: CourseSummary
    /// The course page (its Explain model saves the answer about sharing).
    let detail: CourseDetailModel
    var layout: Layout = .form

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.openURL) private var openURL

    package init(summary: CourseSummary, detail: CourseDetailModel, layout: Layout = .form) {
        self.summary = summary
        self.detail = detail
        self.layout = layout
    }

    private var course: Course { summary.course }

    package var body: some View {
        switch layout {
        case .form:
            Form { sections }
                .formStyle(.grouped)
        case .stack:
            VStack(alignment: .leading, spacing: PLSpace.s6) { sections }
                .labeledContentStyle(TrailingValueStyle())
                .padding(PLSpace.s5)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    /// Label leading, value trailing, like a grouped Form row (snapshot stack only).
    private struct TrailingValueStyle: LabeledContentStyle {
        func makeBody(configuration: Configuration) -> some View {
            HStack(alignment: .firstTextBaseline, spacing: PLSpace.s3) {
                configuration.label
                Spacer(minLength: PLSpace.s2)
                configuration.content
            }
        }
    }

    @ViewBuilder private var sections: some View {
        aiPolicy
        courseMaterials
        if model.aiExplain {
            CourseSharingSection(course: course, detail: detail)
        }
        termDates
        courseSection
    }

    // MARK: AI Policy

    private var aiPolicy: some View {
        Section {
            // "How can you use AI in this course?" — answered with the policy (never coloured).
            LabeledContent(l10n("course.policy.title")) {
                Label(l10n.policy(course.aiPolicy), systemImage: course.aiPolicy.symbol)
                    .foregroundStyle(.primary)
            }
            Text(l10n(CourseCodes.descriptionKey(course.aiPolicy)))
                .foregroundStyle(.secondary)
                .paragraphLineSpacing()
                .fixedSize(horizontal: false, vertical: true)
            if let note = course.aiPolicyNote, !note.isEmpty {
                VStack(alignment: .leading, spacing: PLSpace.s1) {
                    Text(l10n("mac.course.policy.syllabusRule"))
                        .foregroundStyle(.secondary)
                    // The student's own words, in whatever language they pasted.
                    Text(note)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        } header: {
            Text(l10n("mac.inspector.aiPolicy"))
        } footer: {
            Text(l10n("course.policy.explanation", [
                "prohibited": l10n.policy(.prohibited),
                "unknown": l10n.policy(.unknown),
            ]))
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
        .id(CourseInspectorSection.aiPolicy)
    }

    // MARK: Course Materials

    private var courseMaterials: some View {
        // No AI shows off whatever `ai_access` holds (rule 8 keeps the stored value).
        let readable = summary.aiMaterials == .readable
        return Section {
            LabeledContent(l10n("course.aiAccess.label")) {
                Text(readable ? l10n("mac.course.value.on") : l10n("mac.course.value.off"))
            }
            Text(l10n(CourseCodes.aiAccessNoteKey(summary.aiMaterials)))
                .foregroundStyle(.secondary)
                .paragraphLineSpacing()
                .fixedSize(horizontal: false, vertical: true)
        } header: {
            Text(l10n("mac.inspector.courseMaterials"))
        }
        .id(CourseInspectorSection.courseMaterials)
    }

    // MARK: Term Dates

    private var termDates: some View {
        let first = CourseDates.term(course.termStart, calendar: model.calendar, l10n: l10n)
        let last = CourseDates.term(course.termEnd, calendar: model.calendar, l10n: l10n)
        return Section {
            Text(l10n("course.term.description"))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            LabeledContent(l10n("course.term.start")) {
                Text(first ?? l10n("mac.course.term.noDate")).monospacedDigit()
            }
            LabeledContent(l10n("mac.course.term.lastDay")) {
                Text(last ?? l10n("mac.course.term.noDate")).monospacedDigit()
            }
            Text(termSource)
                .foregroundStyle(.secondary)
            Button(l10n("mac.course.dates.edit")) { detail.showDatesForm(in: model) }
        } header: {
            Text(l10n("mac.inspector.termDates"))
        } footer: {
            Text(l10n("course.term.breaksNote"))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .id(CourseInspectorSection.termDates)
    }

    /// "Set by you" / "From Canvas" / "No dates yet".
    private var termSource: String {
        switch course.termSource {
        case .user:
            return l10n("mac.course.term.source.user")
        case .synced:
            // A course folder's term start is the student's own folder setting; Canvas sends its own.
            switch model.sources.first(where: { $0.id == course.sourceId })?.kind {
            case .folder:
                return l10n("mac.course.term.sourceFolder")
            case .canvas:
                return l10n("mac.course.term.source.synced", ["source": l10n.sourceKind(.canvas)])
            case .ical, nil:
                return l10n("mac.course.term.source.synced", ["source": summary.sourceLabel])
            }
        case .none:
            return l10n("mac.course.term.source.none")
        }
    }

    // MARK: Course

    private var courseSection: some View {
        Section {
            Text(freshness)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                LabeledContent(l10n("course.settings.hideLabel")) {
                    Text(course.hidden ? l10n("mac.course.value.on") : l10n("mac.course.value.off"))
                }
                Text(l10n("course.settings.hideDescription"))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !course.enrollmentActive {
                VStack(alignment: .leading, spacing: PLSpace.s1) {
                    Label(l10n("common.pastCourse.badge"), systemImage: "clock.arrow.circlepath")
                    Text(l10n("common.pastCourse.hint"))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let url = Links.web(course.url) {
                Button(l10n("mac.actions.openCourseWebsite")) { openURL(url) }
            }
        } header: {
            Text(l10n("mac.inspector.course"))
        }
        .id(CourseInspectorSection.course)
    }

    /// "Data from Demo Canvas · synced 2 hr. ago".
    private var freshness: String {
        guard let synced = summary.lastSyncedAt else {
            return l10n("course.header.freshnessNever", ["source": summary.sourceLabel])
        }
        return l10n("course.header.freshness", [
            "source": summary.sourceLabel,
            "when": l10n.relative(synced, to: model.clock(), calendar: model.calendar),
        ])
    }
}

/// "Can this course's materials be shared with an AI service?" (question (b), design D37; the
/// Tauri app's MaterialSharingSection): the answer, to give or to change, and what it means. Any
/// answer but "allowed" stops a cloud model that is reading them (the facade does).
private struct CourseSharingSection: View {
    let course: Course
    let detail: CourseDetailModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(l10n("ai.sharing.question"))
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityHidden(true)
                if standIns {
                    // Offscreen radio buttons draw nothing: the answers, with the one given marked.
                    ForEach(Self.answers, id: \.self) { answer in
                        Label(title(answer), systemImage: answer == given ? "largecircle.fill.circle" : "circle")
                    }
                } else {
                    Picker(l10n("ai.sharing.question"), selection: Binding(get: { given }, set: { if let answer = $0 { save(answer) } })) {
                        ForEach(Self.answers, id: \.self) { answer in
                            Text(title(answer)).tag(Optional(answer))
                        }
                    }
                    .pickerStyle(.radioGroup)
                    .labelsHidden()
                    .disabled(detail.explain?.savingSharing == true)
                }
                if let failure = detail.explain?.sharingFailure {
                    Text(l10n.aiError(failure))
                        .foregroundStyle(PLColor.danger)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Text(given.map { l10n("ai.sharing.optionHint.\(AiCodes.name($0))") } ?? l10n("ai.sharing.unanswered"))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if detail.explain?.runOnDevice == false {
                Text(l10n("ai.sharing.reading"))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } header: {
            Text(l10n("mac.inspector.materialSharing"))
        } footer: {
            Text(l10n("ai.sharing.hint"))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .id(CourseInspectorSection.materialSharing)
    }

    private static let answers: [MaterialSharing] = [.allowed, .notSure, .notAllowed]

    /// The answer given; nil while there's none.
    private var given: MaterialSharing? {
        course.materialSharing == .unanswered ? nil : course.materialSharing
    }

    private func title(_ answer: MaterialSharing) -> String {
        l10n("ai.sharing.option.\(AiCodes.name(answer))")
    }

    private func save(_ answer: MaterialSharing) {
        Task {
            let explain = detail.explainModel(using: model)
            if await explain.answerSharing(answer) {
                AccessibilityNotification.Announcement(l10n("ai.sharing.saved")).post()
                await model.refresh()
            } else if let failure = explain.sharingFailure {
                AccessibilityNotification.Announcement(l10n.aiError(failure)).post()
            }
        }
    }
}
