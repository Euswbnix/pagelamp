// The dates proposed for a course, above the ones in force on its Timeline (M-B2; the desktop's
// ProposalsSection and ProposalCard): a card for each, with a picture of the term, every date with the
// words it comes from, what the materials don't show, the choices where they disagree, and what
// accepting changes. Nothing counts before Accept. The core decides what a card asks and sends
// (`ProposalCardModel`); this view lays it out.
//
// The answers of a question are the system's radio group, so that arrow keys and VoiceOver work as
// everywhere; the words each date comes from follow under it, each with its material's title.

import SwiftUI
import PageLampKit
import PageLampModel

struct CourseProposalsSection: View {
    let detail: CourseDetailModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        let _ = PerfProbe.bodyRan("proposalsSection")  // the perf probe's body counter: does nothing unless it runs
        let proposals = detail.proposals
        let words = CourseProposalsText(l10n: l10n, calendar: model.calendar)
        if let accepted = proposals.accepted, accepted.stale {
            Callout(tone: .warning, title: l10n("proposals.stale.title"), message: words.stale(accepted))
        }
        if let failure = proposals.goneFailure {
            let text = failure.localizedDescription(in: l10n)
            Callout(tone: .danger, title: text) {
                Button(l10n("mac.actions.dismiss")) { proposals.dismissGoneFailure() }
            }
            .onAppear { AccessibilityNotification.Announcement(text).post() }
        }
        if let failure = proposals.readFailure {
            SectionError(title: l10n("mac.course.proposals.readError"), message: failure.localizedDescription(in: l10n)) {
                Task { await detail.loadProposals(using: model) }
            }
        }
        if !proposals.cards.isEmpty {
            VStack(alignment: .leading, spacing: PLSpace.s4) {
                VStack(alignment: .leading, spacing: PLSpace.s2) {
                    SectionHeader(title: l10n("proposals.section.title"))
                        .goesOnHere(.proposals, after: proposals)
                    Text(l10n("proposals.section.description"))
                        .font(PLType.body.font)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                ForEach(proposals.cards) { card in
                    ProposalCardView(card: card, detail: detail)
                }
            }
        }
    }
}

/// VoiceOver goes on from this heading once a card went, where `goesOn` says so. The heading of the
/// course's own dates has it too: with the last card, the section goes.
private struct GoesOnHere: ViewModifier {
    let place: CourseProposalsModel.GoesOn
    let proposals: CourseProposalsModel
    @AccessibilityFocusState private var focused: Bool

    /// A card saved from its form goes while the sheet still closes, over the whole window.
    private static let sheetCloses = Duration.milliseconds(600)

    func body(content: Content) -> some View {
        content
            .accessibilityFocused($focused)
            .onChange(of: proposals.gone) {
                guard proposals.goesOn == place else { return }
                let waits = proposals.wentWithForm
                Task {
                    if waits { try? await Task.sleep(for: Self.sheetCloses) }
                    focused = true
                }
            }
    }
}

extension View {
    func goesOnHere(_ place: CourseProposalsModel.GoesOn, after proposals: CourseProposalsModel) -> some View {
        modifier(GoesOnHere(place: place, proposals: proposals))
    }
}

struct ProposalCardView: View {
    let card: ProposalCardModel
    let detail: CourseDetailModel

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n

    var body: some View {
        let _ = PerfProbe.bodyRan("proposalCard")  // the perf probe's body counter: does nothing unless it runs
        let words = CourseProposalsText(l10n: l10n, calendar: model.calendar)
        let proposal = card.proposal
        VStack(alignment: .leading, spacing: PLSpace.s4) {
            header(words)
            TermStripView(term: card.after.calendar)
            if proposal.lowQuality {
                Note(l10n("proposals.card.lowQuality"))
            }
            DateList(dates: card.card.shown, words: words)
            notShown(words)
            if !proposal.noFinalExam.isEmpty {
                Note(l10n("proposals.card.noFinalExam")) { Quotes(proposal.noFinalExam, words: words) }
            }
            ForEach(card.card.notices, id: \.key) { notice in
                Note(words.notice(notice)) {
                    ForEach(Array(notice.options.enumerated()), id: \.offset) { _, option in
                        VStack(alignment: .leading, spacing: PLSpace.s2) {
                            Text(words.option(option))
                                .fixedSize(horizontal: false, vertical: true)
                            Quotes(option.evidence, words: words)
                        }
                    }
                }
            }
            ForEach(card.card.questions, id: \.key) { question in
                QuestionView(card: card, question: question, words: words)
            }
            dropped
            after(words)
            actions(words)
        }
        .font(PLType.body.font)
        .padding(PLSpace.s5)
        .frame(maxWidth: .infinity, alignment: .leading)
        .calloutSurface(.quaternary)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(words.title(proposal.origin))
    }

    private func header(_ words: CourseProposalsText) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            Text(words.title(card.proposal.origin))
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
                .fixedSize(horizontal: false, vertical: true)
            Group {
                Text(l10n("proposals.card.created", [
                    "date": CourseDates.published(card.proposal.createdAt, now: model.clock(), calendar: model.calendar, l10n: l10n),
                ]))
                if let label = card.proposal.aiLabel {
                    Text(l10n.aiLabel(label, calendar: model.calendar))
                    if label.onDevice { Text(l10n("proposals.card.onDevice")) }
                } else if card.proposal.origin == .scan {
                    Text(l10n("proposals.card.scanNote"))
                }
            }
            .font(PLType.callout.font)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private func notShown(_ words: CourseProposalsText) -> some View {
        let lines = words.notShown(card.proposal)
        if lines.isEmpty {
            Text(l10n("proposals.card.found"))
                .fixedSize(horizontal: false, vertical: true)
        } else {
            Note(l10n("proposals.card.compare")) {
                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                    BulletRow(line.text) { Quotes(line.evidence, words: words) }
                }
                Text(l10n("mac.course.proposals.compareEstimate"))
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder private var dropped: some View {
        let count = card.proposal.dropped.reduce(0) { $0 + Int($1.count) }
        if count > 0 {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(l10n.plural("proposals.card.dropped", count: count))
                    .fixedSize(horizontal: false, vertical: true)
                ForEach(card.proposal.dropped, id: \.reason) { drop in
                    BulletRow(l10n("proposals.card.droppedReason.\(CalendarCodes.name(drop.reason))", ["count": l10n.number(drop.count)]))
                }
            }
            .foregroundStyle(.secondary)
        }
    }

    /// With the student's choices in it, once the facade has worked them out.
    private func after(_ words: CourseProposalsText) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            Text(l10n("proposals.card.afterTitle"))
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
            Text(words.after(card.after))
                .fixedSize(horizontal: false, vertical: true)
            ForEach(Array(card.after.changes.enumerated()), id: \.offset) { _, change in
                BulletRow(words.change(change))
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func actions(_ words: CourseProposalsText) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s2) {
            let held = card.held.map { l10n($0 == .chooseFirst ? "proposals.card.chooseFirst" : "proposals.card.chosenDontFit") }
            if let held {
                Text(held)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityHidden(true)  // Accept's hint says it
            }
            if let failure = card.failure {
                let text = failure.localizedDescription(in: l10n)
                Label {
                    Text(text).fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "exclamationmark.circle").accessibilityHidden(true)
                }
                .foregroundStyle(PLColor.danger)
                .onAppear { AccessibilityNotification.Announcement(text).post() }
                .onChange(of: card.failures) { AccessibilityNotification.Announcement(text).post() }
            }
            HStack(spacing: PLSpace.s2) {
                // Not greyed for the moment in which a choice is worked out: a click then does nothing.
                Button(l10n(card.card.chose ? "proposals.card.acceptChoices" : "proposals.card.accept")) {
                    Task { await detail.acceptProposal(card, in: model) }
                }
                .arbitratedButtonStyle(.acceptProposal(card.id))
                .disabled(card.held != nil || card.work != nil)
                .accessibilityHint(held ?? "")
                Button(l10n("proposals.card.edit")) { detail.editProposal(card, in: model) }
                    .disabled(card.work != nil)
                Button(l10n("proposals.card.dismiss")) {
                    Task { await detail.dismissProposal(card, in: model) }
                }
                .disabled(card.work != nil)
            }
        }
        // A choice that can't stand with the others: said once it is known, not only by Accept's hint.
        .onChange(of: card.held) { _, held in
            guard held == .chosenDontFit else { return }
            AccessibilityNotification.Announcement(l10n("proposals.card.chosenDontFit")).post()
        }
    }
}

/// Each date with its days and the words it comes from.
private struct DateList: View {
    let dates: [ProposedDate]
    let words: CourseProposalsText
    @Environment(\.l10n) private var l10n

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            Text(l10n("proposals.card.datesTitle"))
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
            ForEach(Array(dates.enumerated()), id: \.offset) { _, date in
                VStack(alignment: .leading, spacing: PLSpace.s2) {
                    VStack(alignment: .leading, spacing: PLSpace.s1) {
                        Text(words.label(date))
                            .foregroundStyle(.secondary)
                        Text(words.when(date.date, date.end))
                            .monospacedDigit()
                    }
                    .accessibilityElement(children: .combine)
                    if date.fromInstitution {
                        Text(l10n("proposals.card.fromSchool"))
                            .foregroundStyle(.secondary)
                    }
                    Quotes(date.evidence, words: words)
                }
                .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// One question: its answers, "no break then" where that is one, and the words behind them.
private struct QuestionView: View {
    let card: ProposalCardModel
    let question: ProposalQuestion
    let words: CourseProposalsText

    @Environment(AppModel.self) private var model
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        let legend = words.legend(question)
        VStack(alignment: .leading, spacing: PLSpace.s2) {
            Text(legend)
                .font(PLType.headline.font)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityHidden(true)  // the group's label
            let chosen = card.value(of: question)
            if standIns {
                // Offscreen radio buttons draw nothing: the answers, with the chosen one marked.
                ForEach(answers, id: \.answer) { answer in
                    Label(answer.words, systemImage: answer.answer == chosen ? "largecircle.fill.circle" : "circle")
                }
            } else {
                Picker(legend, selection: Binding(get: { chosen }, set: { if let answer = $0 { card.choose(answer, for: question, using: model) } })) {
                    ForEach(answers, id: \.answer) { answer in
                        Text(answer.words).tag(Optional(answer.answer))
                    }
                }
                // Not greyed while Accept or Dismiss runs (an answer counts for nothing then): the card
                // goes a moment later, and every button would be drawn once more for that.
                .pickerStyle(.radioGroup)
                .labelsHidden()
            }
            Quotes(question.options.flatMap(\.evidence), words: words)
        }
        .padding(PLSpace.s3)
        .frame(maxWidth: .infinity, alignment: .leading)
        .calloutSurface()
        .accessibilityElement(children: .contain)
    }

    private var answers: [(answer: String, words: String)] {
        question.options.map { ($0.answer, words.answer($0, of: question)) }
            + (question.orNone ? [(proposalNoBreak(), words.noBreak(question))] : [])
    }
}

/// The materials' own words (plain text, never Markdown or links), their title and place, and a way
/// to open the material: its file on this computer, else its web page.
private struct Quotes: View {
    let evidence: [DateEvidence]
    let words: CourseProposalsText

    init(_ evidence: [DateEvidence], words: CourseProposalsText) {
        self.evidence = evidence
        self.words = words
    }

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.openURL) private var openURL

    var body: some View {
        ForEach(Array(evidence.enumerated()), id: \.offset) { _, item in
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                if let quote = item.quote {
                    Text(l10n("mac.course.proposals.quote", ["quote": quote]))
                        .textSelection(.enabled)
                }
                HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
                    Text(source(item))
                        .foregroundStyle(.secondary)
                    Button(l10n("proposals.card.open", ["title": item.title])) {
                        Task { await openMaterial(item.materialId, title: item.title, url: item.url, in: model, openURL: openURL, l10n: l10n) }
                    }
                    .linkButtonStyle()
                }
                .font(PLType.callout.font)
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(.leading, PLSpace.s3)
            .overlay(alignment: .leading) {
                Rectangle().fill(.separator).frame(width: 2).accessibilityHidden(true)
            }
        }
    }

    private func source(_ item: DateEvidence) -> String {
        item.derived ? "\(words.source(item)) · \(l10n("proposals.card.derived"))" : words.source(item)
    }
}

/// Something to look at before accepting: a glyph, a sentence, and what belongs to it.
private struct Note<More: View>: View {
    let text: String
    @ViewBuilder let more: More

    init(_ text: String, @ViewBuilder more: () -> More) {
        self.text = text
        self.more = more()
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
            Image(systemName: "exclamationmark.triangle")
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(PLColor.warning)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(text)
                    .fixedSize(horizontal: false, vertical: true)
                more
            }
        }
    }
}

extension Note where More == EmptyView {
    init(_ text: String) {
        self.init(text) { EmptyView() }
    }
}

private struct BulletRow<More: View>: View {
    let text: String
    @ViewBuilder let more: More

    init(_ text: String, @ViewBuilder more: () -> More) {
        self.text = text
        self.more = more()
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
            Text(verbatim: "•")
                .foregroundStyle(.tertiary)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Text(text)
                    .fixedSize(horizontal: false, vertical: true)
                more
            }
        }
    }
}

extension BulletRow where More == EmptyView {
    init(_ text: String) {
        self.init(text) { EmptyView() }
    }
}

/// The proposed term at a glance: teaching, breaks, exams and today. Decorative: the dates below say
/// the same in words.
private struct TermStripView: View {
    let term: CourseCalendar
    @Environment(AppModel.self) private var model

    var body: some View {
        if let strip = TermStrip(term, today: IsoDate.string(from: model.clock(), calendar: model.calendar), calendar: model.calendar) {
            Canvas { context, size in
                func rect(_ part: TermStrip.Part, inset: CGFloat) -> CGRect {
                    CGRect(x: part.start * size.width, y: inset, width: part.width * size.width, height: size.height - 2 * inset)
                }
                context.fill(Path(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: 6), with: .style(.fill.tertiary))
                for part in strip.teaching { context.fill(Path(roundedRect: rect(part, inset: 4), cornerRadius: 3), with: .style(.secondary)) }
                for part in strip.breaks {
                    let path = Path(roundedRect: rect(part, inset: 2), cornerRadius: 3)
                    context.fill(path, with: .style(.background))
                    context.stroke(path, with: .style(.separator))
                }
                if let exams = strip.exams { context.fill(Path(roundedRect: rect(exams, inset: 4), cornerRadius: 3), with: .color(PLColor.warning)) }
                if let today = strip.today {
                    context.fill(Path(CGRect(x: min(today * size.width, size.width - 2), y: 0, width: 2, height: size.height)), with: .style(.primary))
                }
            }
            .frame(height: 24)
            .accessibilityHidden(true)
        }
    }
}
