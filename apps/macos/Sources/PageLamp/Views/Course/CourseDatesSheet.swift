// The course dates form (M-B1; the desktop's CourseDatesForm), as a sheet from Set Term Dates…,
// the inspector's Term Dates and "Check this course's dates". The core decides everything it
// says and offers (`CourseDatesDraft` → `dates_form_*`); this view lays the fields out, words
// what the core names, and puts the focus where something is missing.
//
// A date field can be empty (the form asks for what is missing), so each one is a checkbox with
// the field's label and a date picker it enables: ticking it fills in the picker's date.

import SwiftUI
import PageLampKit
import PageLampModel

package struct CourseDatesSheet: View {
    package static let width: CGFloat = 620
    /// The sheet's first frame is on screen by then; counted from when the form was built for it.
    private static let afterTheFirstFrame = Duration.milliseconds(50)

    let dates: CourseDatesModel
    @Bindable var draft: CourseDatesDraft
    /// The main window's: Edit ▸ Undo for the dates given to other courses goes there.
    let undoManager: UndoManager?

    @Environment(AppModel.self) private var model
    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns
    @FocusState private var focus: DateFieldId?
    @State private var moreOptions = false
    /// A break's own dates are drawn. As the sheet opens, its edge is above them, and drawing them for
    /// its first frame (two date pickers for each break) kept it from the screen for 12 ms and more.
    @State private var showsBreakDates = false

    package init(dates: CourseDatesModel, draft: CourseDatesDraft, undoManager: UndoManager?) {
        self.dates = dates
        self.draft = draft
        self.undoManager = undoManager
    }

    package var body: some View {
        let status = draft.status
        let content = VStack(alignment: .leading, spacing: PLSpace.s5) {
            header(status)
            classDates(status)
            breaks(status)
            secondPart(status)
            weekZero
            if !editsProposal {
                SameSessionList(draft: draft, givesCalendar: status.givesCalendar, disabled: dates.saving)
            }
            message(status)
        }
        .padding(PLSpace.s5)
        .frame(maxWidth: .infinity, alignment: .leading)
        VStack(spacing: 0) {
            // Offscreen (snapshots) a scroll view draws nothing: the form at full height.
            if standIns {
                content
            } else {
                ScrollView { content }
                    .scrollBounceBehavior(.basedOnSize)
            }
            Divider()
            buttons(status)
                .padding(PLSpace.s4)
        }
        .frame(minWidth: 560, idealWidth: Self.width)
        // A sheet's height; a render takes the whole form.
        .frame(minHeight: standIns ? nil : 420, idealHeight: standIns ? nil : 680)
        .environment(\.calendar, model.calendar)
        .environment(\.timeZone, model.calendar.timeZone)
        .task {
            try? await Task.sleep(for: Self.afterTheFirstFrame)
            showsBreakDates = true
        }
        // The student's edits only: the form started again from other dates in force is a new
        // draft, and keeps what it says (a failed copy).
        .onChange(of: draft.edit) { old, new in
            if new.isEdit(after: old) { dates.fieldsChanged() }
        }
        // Each Save that finds a date missing puts the focus there, the same one again too.
        .onChange(of: dates.formSaid) {
            if let problem = dates.problem, let field = missingField(problem) { focus = field }
        }
    }

    /// "Edit…" on a proposal's card: its dates, not the course's own.
    private var editsProposal: Bool { draft.proposal != nil }

    // MARK: Header

    private func header(_ status: DatesFormStatus) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s2) {
            Text(l10n(editsProposal ? "proposals.card.editTitle" : "calendar.form.title"))
                .font(PLType.title3.font)
                .accessibilityAddTraits(.isHeader)
            Text(l10n("calendar.form2.description"))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if status.filledIn {
                Text(l10n("calendar.form.prefilled"))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let doubt = status.doubt {
                Text(l10n(doubtKey(doubt)))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .font(PLType.body.font)
    }

    private func doubtKey(_ doubt: DatesFormDoubt) -> String {
        switch doubt {
        case .inDoubt: "calendar.form.inDoubt"
        case .copyInDoubt: "calendar.form.copyInDoubt"
        case .breaksUnknown: "calendar.form.breaksUnknown"
        }
    }

    // MARK: Classes and exams

    private func classDates(_ status: DatesFormStatus) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            DateField(
                label: l10n("calendar.form.start"), value: $draft.firstClass,
                suggested: draft.firstClass ?? today, problem: problem(.first, status), focus: $focus, id: .first
            )
            DateField(
                label: l10n(draft.hasSecondPart ? "calendar.form2.firstPartEnd" : "calendar.form.end"),
                value: $draft.lastClass, suggested: draft.firstClass ?? today,
                problem: problem(.last, status), focus: $focus, id: .last
            )
            DateField(
                label: l10n("calendar.form2.exams"), value: $draft.examsEnd,
                suggested: status.examsFrom ?? draft.firstClass ?? today,
                hint: l10n("calendar.form2.examsHint"), problem: problem(.exams, status), focus: $focus, id: .exams
            )
            DateField(
                label: l10n(asksExam ? "calendar.form2.finalExamAsked" : "calendar.form2.finalExam"),
                value: $draft.finalExamOn, suggested: draft.proposal?.examDays.first ?? status.examsFrom ?? today,
                hint: asksExam ? l10n("calendar.form2.finalExamHint", ["days": examDays]) : nil,
                problem: problem(.finalExam, status), focus: $focus, id: .finalExam
            )
        }
        .font(PLType.body.font)
    }

    private var asksExam: Bool { !(draft.proposal?.examDays.isEmpty ?? true) }

    private var examDays: String {
        (draft.proposal?.examDays ?? [])
            .map { CourseDates.term($0, calendar: model.calendar, l10n: l10n) ?? $0 }
            .joined(separator: ", ")
    }

    // MARK: Breaks

    private func breaks(_ status: DatesFormStatus) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            VStack(alignment: .leading, spacing: PLSpace.s1) {
                Text(l10n("calendar.form2.breaks"))
                    .font(PLType.headline.font)
                    .accessibilityAddTraits(.isHeader)
                Text(l10n("calendar.form2.breaksHint"))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if draft.breaks.isEmpty {
                Text(l10n("calendar.form2.noBreaks"))
                    .foregroundStyle(.secondary)
            }
            ForEach(Array(draft.breaks.enumerated()), id: \.element.id) { index, row in
                BreakRowView(
                    draft: draft, row: row, number: index + 1, today: today, showsDates: showsBreakDates || standIns,
                    startProblem: problem(.breakStart(row.id), status), endProblem: problem(.breakEnd(row.id), status),
                    focus: $focus
                )
            }
            Button {
                let id = draft.addBreak()
                focus = .breakStart(id)
            } label: {
                Label(l10n("calendar.form2.addBreak"), systemImage: "plus")
            }
        }
        .font(PLType.body.font)
    }

    // MARK: Second part, Week 0

    private func secondPart(_ status: DatesFormStatus) -> some View {
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            Toggle(l10n("calendar.form2.secondPart"), isOn: $draft.hasSecondPart)
                .toggleStyle(.checkbox)
            if draft.hasSecondPart {
                VStack(alignment: .leading, spacing: PLSpace.s3) {
                    Text(l10n("calendar.form2.secondLegend"))
                        .font(PLType.headline.font)
                        .accessibilityAddTraits(.isHeader)
                    DateField(
                        label: l10n("calendar.form.start"), value: $draft.secondFirstClass,
                        suggested: draft.lastClass ?? today, problem: problem(.secondFirst, status),
                        focus: $focus, id: .secondFirst
                    )
                    DateField(
                        label: l10n("calendar.form.end"), value: $draft.secondLastClass,
                        suggested: draft.secondFirstClass ?? today, problem: problem(.secondLast, status),
                        focus: $focus, id: .secondLast
                    )
                    Picker(l10n("calendar.form2.numbering"), selection: $draft.restartNumbering) {
                        Text(l10n("calendar.form2.continue")).tag(false)
                        Text(l10n(status.restartWeekNumber == 0 ? "calendar.form2.restartZero" : "calendar.form2.restart"))
                            .tag(true)
                    }
                    .pickerStyle(.radioGroup)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(PLSpace.s3)
                .calloutSurface()
                .accessibilityElement(children: .contain)
                .accessibilityLabel(l10n("calendar.form2.secondLegend"))
            }
        }
        .font(PLType.body.font)
    }

    @ViewBuilder private var weekZero: some View {
        let field = VStack(alignment: .leading, spacing: PLSpace.s1) {
            Toggle(l10n("calendar.form2.weekZero"), isOn: $draft.weekZero)
                .toggleStyle(.checkbox)
                .accessibilityHint(l10n("calendar.form2.weekZeroHint"))
            Text(l10n("calendar.form2.weekZeroHint"))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, PLSpace.s5)
                .accessibilityHidden(true)
        }
        .font(PLType.body.font)
        // Shown where the dates come with a Week 0; few schedules do, so else on request.
        if draft.showsWeekZero {
            field
        } else {
            DisclosureGroup(l10n("calendar.form2.moreOptions"), isExpanded: $moreOptions) {
                field.padding(.top, PLSpace.s2)
            }
            .font(PLType.body.font)
        }
    }

    // MARK: What went wrong

    @ViewBuilder private func message(_ status: DatesFormStatus) -> some View {
        if let text = messageText(status) {
            VStack(alignment: .leading, spacing: PLSpace.s2) {
                Label {
                    Text(text).fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "exclamationmark.circle").accessibilityHidden(true)
                }
                .foregroundStyle(PLColor.danger)
                if let failure = dates.saveFailure ?? applyFailure(status) {
                    DisclosureGroup(l10n("sources.technical.title")) {
                        VStack(alignment: .leading, spacing: PLSpace.s1) {
                            Text(l10n("sources.technical.note")).foregroundStyle(.secondary)
                            Text.english(failure.message)
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.top, PLSpace.s1)
                    }
                }
            }
            .font(PLType.body.font)
            .onAppear { AccessibilityNotification.Announcement(text).post() }
            // Said again for the same words too (Save pressed again).
            .onChange(of: dates.formSaid) {
                if let text = messageText(status) { AccessibilityNotification.Announcement(text).post() }
            }
        }
    }

    /// The form's own words: what is missing or wrong, else what failed.
    private func messageText(_ status: DatesFormStatus) -> String? {
        if let problem = dates.problem {
            return l10n("calendar.form2.\(datesFormProblemName(problem: problem))")
        }
        if let failure = dates.saveFailure {
            return failure.kind == .invalid ? l10n("calendar.form2.refused") : failure.localizedDescription(in: l10n)
        }
        if applyFailure(status) != nil { return l10n("calendar.sameSession.failed") }
        return nil
    }

    /// A failed copy says the student's dates are saved here: not once they no longer are (the
    /// desktop's `own ? copyFailed?.error : undefined`).
    private func applyFailure(_ status: DatesFormStatus) -> PageLampFailure? {
        status.ownDates ? dates.applyFailure : nil
    }

    /// A missing date is said on its own field; anything else can be any date's.
    private func missingField(_ problem: DatesFormProblem) -> DateFieldId? {
        switch problem {
        case .needsFirst: .first
        case .needsFirstLast: .last
        case .needsSecondFirst: .secondFirst
        case .needsLast: draft.hasSecondPart ? .secondLast : .last
        case .needsFinalExam: .finalExam
        case .needsBreakDates:
            dates.halfBreak.flatMap { half in
                let index = Int(half.index)
                guard draft.breaks.indices.contains(index) else { return nil }
                let id = draft.breaks[index].id
                return half.startMissing ? .breakStart(id) : .breakEnd(id)
            }
        case .invalid, .breaksOverlap: nil
        }
    }

    private var datesInvalid: Bool {
        dates.problem == .invalid || dates.problem == .breaksOverlap || dates.saveFailure?.kind == .invalid
    }

    private func isInvalid(_ field: DateFieldId) -> Bool {
        datesInvalid || dates.problem.flatMap(missingField) == field
    }

    /// What is wrong with `field`, for its mark and for VoiceOver (the desktop's
    /// `aria-invalid` and `aria-describedby`): the form's message while it marks the field.
    private func problem(_ field: DateFieldId, _ status: DatesFormStatus) -> String? {
        isInvalid(field) ? messageText(status) : nil
    }

    // MARK: Buttons

    private func buttons(_ status: DatesFormStatus) -> some View {
        HStack(spacing: PLSpace.s2) {
            if status.ownDates, !editsProposal {
                Button(l10n("calendar.form.clear")) {
                    Task { await dates.clear(using: model) }
                }
                .disabled(dates.saving || dates.opening)
            }
            Spacer()
            Button(l10n("common.actions.cancel"), role: .cancel) { dates.closeForm(using: model) }
                .keyboardShortcut(.cancelAction)
                .disabled(dates.saving)
            Button(dates.saving ? l10n("common.actions.saving") : l10n(editsProposal ? "proposals.card.editSave" : "calendar.form.save")) {
                Task { await dates.save(using: model, undoManager: undoManager) }
            }
            .keyboardShortcut(.defaultAction)
            .disabled(!status.canSave || dates.saving || dates.opening)
        }
    }

    private var today: String {
        IsoDate.string(from: model.clock(), calendar: model.calendar)
    }
}

/// The form's date fields, for the focus and the error marks.
enum DateFieldId: Hashable {
    case first, last, exams, finalExam, secondFirst, secondLast
    case breakStart(Int), breakEnd(Int)
}

/// A date that can be left empty: a checkbox with the field's label, and the date picker it
/// enables (ticking it fills in `suggested`; unticking empties the field), with its hint below.
/// A field the form marks shows it in colour and with a symbol, and VoiceOver reads why.
private struct DateField: View {
    let label: String
    @Binding var value: String?
    let suggested: String
    var hint: String?
    /// What is wrong with it (the form's message), while the form marks it.
    let problem: String?
    var focus: FocusState<DateFieldId?>.Binding
    let id: DateFieldId

    @Environment(\.calendar) private var calendar
    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        VStack(alignment: .leading, spacing: PLSpace.s1) {
            field
            if let hint {
                Text(hint)
                    .font(PLType.subheadline.font)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityHidden(true)
            }
        }
    }

    private var field: some View {
        HStack(alignment: .firstTextBaseline, spacing: PLSpace.s2) {
            Toggle(label, isOn: isSet)
                .toggleStyle(.checkbox)
                .focused(focus, equals: id)
                .accessibilityValue(value.flatMap { CourseDates.term($0, calendar: calendar, l10n: l10n) } ?? l10n("mac.course.term.noDate"))
                .accessibilityHint(spokenHint)
            if problem != nil {
                Image(systemName: "exclamationmark.circle")
                    .foregroundStyle(PLColor.danger)
                    .accessibilityHidden(true)
            }
            Spacer(minLength: PLSpace.s2)
            if standIns {
                FieldStandIn(text: value.flatMap { CourseDates.term($0, calendar: calendar, l10n: l10n) } ?? "")
                    .frame(width: 130)
                    .opacity(value == nil ? 0.5 : 1)
            } else {
                DatePicker(label, selection: day, displayedComponents: .date)
                    .datePickerStyle(.field)
                    .labelsHidden()
                    .disabled(value == nil)
                    .accessibilityHint(spokenHint)
            }
        }
        // The picker stays near its label in a wide sheet.
        .frame(maxWidth: 440, alignment: .leading)
        .foregroundStyle(problem != nil ? AnyShapeStyle(PLColor.danger) : AnyShapeStyle(.primary))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(label)
    }

    /// What is wrong first, then the field's hint.
    private var spokenHint: String {
        [problem, hint].compactMap { $0 }.joined(separator: " ")
    }

    private var isSet: Binding<Bool> {
        Binding(
            get: { value != nil },
            set: { on in value = on ? (value ?? suggested) : nil }
        )
    }

    private var day: Binding<Date> {
        Binding(
            get: { IsoDate.date(from: value ?? suggested, calendar: calendar) ?? .now },
            set: { value = IsoDate.string(from: $0, calendar: calendar) }
        )
    }
}

/// One break's row: its kind, first and last day, name, and whether it has its own week number.
private struct BreakRowView: View {
    let draft: CourseDatesDraft
    let row: CourseDatesDraft.BreakRow
    let number: Int
    /// The day a ticked date starts at when the row and the first day of classes have none.
    let today: String
    /// What stands below its kind is drawn: not in the sheet's first frame, whose edge is above it.
    let showsDates: Bool
    let startProblem: String?
    let endProblem: String?
    var focus: FocusState<DateFieldId?>.Binding

    @Environment(\.l10n) private var l10n
    @Environment(\.drawsControlStandIns) private var standIns

    var body: some View {
        let legend = l10n("calendar.form2.breakLegend", ["index": String(number)])
        VStack(alignment: .leading, spacing: PLSpace.s3) {
            HStack {
                Text(legend).font(PLType.headline.font)
                Spacer()
                if standIns {
                    // Offscreen a borderless button draws nothing: its symbol alone.
                    Image(systemName: "trash").foregroundStyle(.secondary)
                } else {
                    Button {
                        draft.removeBreak(id: row.id)
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.borderless)
                    .help(l10n("calendar.form2.removeBreak", ["index": String(number)]))
                    .accessibilityLabel(l10n("calendar.form2.removeBreak", ["index": String(number)]))
                }
            }
            Picker(l10n("calendar.form2.breakKind"), selection: binding(\.kind)) {
                ForEach(BreakKind.allCases, id: \.self) { kind in
                    Text(l10n("calendar.breakKind.\(kind.key)")).tag(kind)
                }
            }
            .fixedSize()
            if showsDates { dates }
        }
        .font(PLType.body.font)
        .padding(PLSpace.s3)
        .calloutSurface()
        .accessibilityElement(children: .contain)
        .accessibilityLabel(legend)
    }

    /// Its first and last day, its name, and whether it has its own week number.
    @ViewBuilder private var dates: some View {
        DateField(
            label: l10n("calendar.form2.breakStart"), value: binding(\.start),
            suggested: row.start ?? draft.firstClass ?? row.end ?? today, problem: startProblem,
            focus: focus, id: .breakStart(row.id)
        )
        DateField(
            label: l10n("calendar.form2.breakEnd"), value: binding(\.end),
            suggested: row.end ?? row.start ?? draft.firstClass ?? today, problem: endProblem,
            focus: focus, id: .breakEnd(row.id)
        )
        HStack(spacing: PLSpace.s2) {
            Text(l10n("calendar.form2.breakLabel"))
            if standIns {
                FieldStandIn(text: row.label)
            } else {
                TextField(l10n("calendar.form2.breakLabel"), text: binding(\.label))
                    .labelsHidden()
                    .onChange(of: row.label) { _, label in
                        if label.count > 80 { draft.updateBreak(id: row.id) { $0.label = String(label.prefix(80)) } }
                    }
            }
        }
        Toggle(l10n("calendar.form2.breakNumbered"), isOn: binding(\.numbered))
            .toggleStyle(.checkbox)
    }

    private func binding<Value>(_ path: WritableKeyPath<CourseDatesDraft.BreakRow, Value>) -> Binding<Value> {
        Binding(
            get: { (draft.breaks.first { $0.id == row.id } ?? row)[keyPath: path] },
            set: { value in draft.updateBreak(id: row.id) { $0[keyPath: path] = value } }
        )
    }
}

/// "Also use these dates in": the other courses of the session, ticked as the core says.
private struct SameSessionList: View {
    let draft: CourseDatesDraft
    let givesCalendar: Bool
    let disabled: Bool

    @Environment(\.l10n) private var l10n

    var body: some View {
        if draft.proposal == nil {
            if draft.sessionFailed {
                line(l10n("calendar.sameSession.listFailed"))
            } else if let session = draft.session, !session.courses.isEmpty {
                if session.startsLate {
                    line(l10n("calendar.sameSession.startsLate"))
                } else {
                    list(session.courses)
                }
            }
        }
    }

    private func line(_ text: String) -> some View {
        Text(text)
            .font(PLType.body.font)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func list(_ courses: [SessionCourse]) -> some View {
        let noneTickable = courses.allSatisfy { !draft.canTick($0) }
        let hint = noneTickable
            ? "calendar.sameSession.allOwnCalendar"
            : givesCalendar ? "calendar.sameSession.hintCalendar" : "calendar.sameSession.hintDates"
        return VStack(alignment: .leading, spacing: PLSpace.s2) {
            Text(l10n("calendar.sameSession.legend"))
                .font(PLType.headline.font)
                .accessibilityAddTraits(.isHeader)
            line(l10n(hint))
            ForEach(courses, id: \.courseId) { course in
                courseRow(course)
            }
        }
        .font(PLType.body.font)
        .disabled(disabled)
    }

    private func courseRow(_ course: SessionCourse) -> some View {
        let note: String? = !draft.canTick(course)
            ? l10n("calendar.sameSession.ownCalendar")
            : course.ownDates ? l10n("calendar.sameSession.ownDates") : nil
        let ticked = Binding(
            get: { draft.chosen.contains(course.courseId) && draft.canTick(course) },
            set: { on in
                if on { draft.chosen.insert(course.courseId) } else { draft.chosen.remove(course.courseId) }
            }
        )
        return VStack(alignment: .leading, spacing: 2) {
            Toggle(isOn: ticked) {
                HStack(spacing: PLSpace.s2) {
                    Text(verbatim: course.code ?? course.name).fontWeight(.medium)
                    if course.code != nil {
                        Text(verbatim: course.name).foregroundStyle(.secondary)
                    }
                    if course.hidden {
                        Text(l10n("calendar.sameSession.hidden"))
                            .font(PLType.subheadline.font)
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 4)
                            .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.separator))
                    }
                }
            }
            .toggleStyle(.checkbox)
            .disabled(!draft.canTick(course))
            .accessibilityHint(note ?? "")
            if let note {
                Text(note)
                    .font(PLType.subheadline.font)
                    .foregroundStyle(.secondary)
                    .padding(.leading, PLSpace.s5)
                    .accessibilityHidden(true)
            }
        }
    }
}

extension BreakKind {
    /// Its name in the texts (`calendar.breakKind.<key>`).
    var key: String {
        switch self {
        case .readingWeek: "reading_week"
        case .holiday: "holiday"
        case .winterBreak: "winter_break"
        case .other: "other"
        }
    }
}
