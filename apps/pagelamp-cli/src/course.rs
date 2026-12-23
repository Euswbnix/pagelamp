//! `pagelamp courses`, `course timeline`, `course calendar`, `course keep` and removing courses
//! (`course remove`, `removed`, `restore`, `purge`, `forget`): course weeks, phases, calendars,
//! the Past group and removal (docs/design/v0.3-course-calendar.md §7.13). Every default and
//! grouping comes from the facade; this module only renders.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::NaiveDate;
use pagelamp_app::ai::GenEvent;
use pagelamp_app::{
    App, CourseCalendarView, CourseDatesInput, PurgeReport, PurgeTargets, ReadCalendarOptions,
    RemovalPreview, RemovalPreviewItem, RemoveOptions, RemovedCourse, RestoreFailure,
    TombstoneState,
};
use pagelamp_core::ai::{AiFeature, BlockReason, MaterialSharing};
use pagelamp_core::brand::CLI_NAME;
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::assemble::{CalendarConflict, ConflictCode, DateKind, ProposedDate};
use pagelamp_core::calendar::candidates::{CandidateLeftOut, CandidateReason};
use pagelamp_core::calendar::proof::{NotShown, NotShownCode};
use pagelamp_core::calendar::proposal::CalendarProposal;
use pagelamp_core::calendar::validate::DateEvidence;
use pagelamp_core::model::{
    AiLabel, AiMaterialsState, CalendarOrigin, Confidence, Course, CourseGroup, CourseLifecycle,
    CoursePhase, CourseTimeline, EvidenceCode, EvidenceItem, LifecycleState, SourceKind,
    TermAnchorSource,
};
use pagelamp_core::term::session::parse_uoft_session;
use pagelamp_core::views::{AsOf, CourseSummary, Deadline};

use crate::{ai_materials, confidence, confirm, print_json};

/// Which lifecycle groups `pagelamp courses` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Groups {
    /// Current and Upcoming, with a count of the past courses.
    Active,
    Past,
    All,
}

impl Groups {
    fn shows(self, group: CourseGroup) -> bool {
        match self {
            Groups::Active => group != CourseGroup::Past,
            Groups::Past => group == CourseGroup::Past,
            Groups::All => true,
        }
    }
}

/// `pagelamp courses [--past|--all] [-v]`
pub fn list(app: &App, groups: Groups, evidence: bool, json: bool) -> anyhow::Result<()> {
    let all = app.list_courses()?;
    let courses: Vec<&CourseSummary> = all
        .iter()
        .filter(|summary| groups.shows(summary.lifecycle.group))
        .collect();
    if json {
        return print_json(&courses);
    }
    if all.is_empty() {
        println!(
            "No courses yet: add a source, then run `{} sync`.",
            pagelamp_core::brand::CLI_NAME
        );
        return Ok(());
    }
    let at = AsOf::now_local();
    for (group, title) in [
        (CourseGroup::Current, "Current"),
        (CourseGroup::Upcoming, "Upcoming"),
        (CourseGroup::Past, "Past"),
    ] {
        if !groups.shows(group) {
            continue;
        }
        let in_group: Vec<&CourseSummary> = courses
            .iter()
            .copied()
            .filter(|summary| summary.lifecycle.group == group)
            .collect();
        if in_group.is_empty() {
            continue;
        }
        println!("{title} ({})", in_group.len());
        for summary in in_group {
            println!("  {}", line(summary, &at));
            if let Some(reason) = turned_off_for(&summary.course, &summary.ai_access_off_for) {
                println!("      {reason}");
            }
            if evidence {
                for text in summary
                    .timeline
                    .evidence
                    .iter()
                    .cloned()
                    .chain(lifecycle_lines(&summary.lifecycle))
                {
                    println!("      - {text}");
                }
            }
        }
    }
    let past = all
        .iter()
        .filter(|summary| summary.lifecycle.group == CourseGroup::Past)
        .count();
    if groups == Groups::Active && past > 0 {
        println!(
            "Past courses: {past} (`{} courses --past` lists them).",
            pagelamp_core::brand::CLI_NAME
        );
    }
    Ok(())
}

/// Which model read a course's dates, and on which day on the student's clock.
fn read_by(label: &AiLabel, at: &AsOf) -> String {
    format!(
        "read by {} · {} on {}, confirmed by you",
        label.backend_label,
        label.model,
        at.local_date(label.created_at)
    )
}

/// "next: Problem Set 1 Sep 29": the day on the student's clock, the one a sync stored it by.
fn next_due(deadline: &Deadline, at: &AsOf) -> Option<String> {
    let day = at.local_date(deadline.event.when()?);
    Some(format!(
        "next: {} {}",
        deadline.event.title,
        day.format("%b %-d")
    ))
}

/// One course line: name, week or phase, next deadline, AI policy and access.
fn line(summary: &CourseSummary, at: &AsOf) -> String {
    let course = &summary.course;
    let next = summary
        .next_deadline
        .as_ref()
        .and_then(|deadline| next_due(deadline, at))
        .map(|next| format!("  {next}"))
        .unwrap_or_default();
    format!(
        "{:<40} {:<22} ai_policy={:<21} ai_materials={:<18}{}{}{}{}",
        course.display_name(),
        week_label(&summary.timeline, &summary.lifecycle),
        course.ai_policy.as_str(),
        ai_materials(summary.ai_materials),
        next,
        // (Kept current by the student it has its week; that its folder is missing is said too.)
        if summary.lifecycle.folder_not_found() && summary.lifecycle.state != LifecycleState::Ended
        {
            "  [folder not found]"
        } else {
            ""
        },
        if course.hidden { "  [hidden]" } else { "" },
        // An automatic sync found it; no full sync has read its modules and materials yet.
        if summary.structure_pending {
            "  [materials not read yet: sync to read them]"
        } else {
            ""
        }
    )
}

/// A break week by the student's own dates. An upcoming course keeps its place in the week
/// views there, as in a teaching week of those dates (the facade's rule in
/// `pagelamp_core::views`): it has no current week then, so the week alone doesn't tell.
fn own_break(timeline: &CourseTimeline) -> bool {
    timeline.phase == CoursePhase::Break
        && timeline.term.anchor == TermAnchorSource::StudentConfirmed
}

/// Why AI access is off, when a folder sync turned it off: for the files of `courses`. (With the
/// policy "No AI" turning it on would change nothing.)
fn turned_off_for(course: &Course, courses: &[String]) -> Option<String> {
    let off = course.ai_materials() == AiMaterialsState::TurnedOff;
    (off && !courses.is_empty()).then(|| {
        format!(
            "AI access was turned off by a sync: files of {}, which your AI app wasn't allowed to \
             read, were in this course's folder. `{} course ai-access \"{}\" on` turns it on again.",
            courses.join(", "),
            pagelamp_core::brand::CLI_NAME,
            course.name
        )
    })
}

/// The lifecycle's state in words: "ended", "current"…, or "folder not found".
fn state_name(lifecycle: &CourseLifecycle) -> &'static str {
    if lifecycle.state == LifecycleState::Ended && lifecycle.folder_not_found() {
        "folder not found"
    } else {
        lifecycle.state.as_str()
    }
}

/// "week 4 (medium)", "reading week", "exams (after week 12)", "ended", "starts 2027-01-11"…
/// A course that is over, inactive or hasn't started has no week: its lifecycle says which. A
/// course whose folder is missing is kept like one that ended, but nothing says that it did.
pub fn week_label(timeline: &CourseTimeline, lifecycle: &CourseLifecycle) -> String {
    let starts = || match lifecycle.starts_on {
        Some(start) => format!("starts {start}"),
        None => "not started".to_string(),
    };
    match lifecycle.state {
        LifecycleState::Ended => return state_name(lifecycle).to_string(),
        LifecycleState::Inactive => return "inactive".to_string(),
        // (With a week, or in a break of its own dates: the student's dates put an upcoming
        // course there, and it is shown like a running one.)
        LifecycleState::Upcoming if timeline.current_week.is_none() && !own_break(timeline) => {
            return starts();
        }
        LifecycleState::Upcoming
        | LifecycleState::Current
        | LifecycleState::Finishing
        | LifecycleState::Unknown => {}
    }
    let week = |week: u32, c: Confidence| format!("week {week} ({})", confidence(c));
    match timeline.phase {
        CoursePhase::Teaching | CoursePhase::Unknown => match timeline.current_week {
            Some(n) => week(n, timeline.confidence),
            None => "week ?".to_string(),
        },
        CoursePhase::Break => {
            let name = timeline
                .current_break_kind
                .map_or("break", |kind| match kind.as_str() {
                    "reading_week" => "reading week",
                    "winter_break" => "winter break",
                    "holiday" => "holiday",
                    _ => "break",
                });
            match (timeline.current_week, timeline.break_after_week) {
                (Some(n), _) => format!("{name} (week {n})"),
                (None, Some(after)) => format!("{name} (after week {after})"),
                (None, None) => name.to_string(),
            }
        }
        CoursePhase::ExamPeriod => match timeline.last_teaching_week {
            Some(after) => format!("exams (after week {after})"),
            None => "exams".to_string(),
        },
        // Past its dates, but still with the current courses.
        CoursePhase::Ended
            if matches!(
                lifecycle.state,
                LifecycleState::Finishing | LifecycleState::Current
            ) =>
        {
            lifecycle.state.as_str().to_string()
        }
        CoursePhase::Ended => "ended".to_string(),
        CoursePhase::NotStarted => starts(),
    }
}

fn lifecycle_lines(lifecycle: &CourseLifecycle) -> impl Iterator<Item = String> + '_ {
    lifecycle.evidence_items.iter().map(EvidenceItem::english)
}

/// `pagelamp course timeline <course>`: where the course is, the dates used and not used,
/// and the evidence.
pub fn timeline(app: &App, course: &str, json: bool) -> anyhow::Result<()> {
    let overview = app.course_overview(course)?;
    if json {
        return print_json(&serde_json::json!({
            "course": overview.course,
            "timeline": overview.timeline,
            "lifecycle": overview.lifecycle,
        }));
    }
    let timeline = &overview.timeline;
    let lifecycle = &overview.lifecycle;
    println!("{}", overview.course.display_name());
    let phase = match timeline.phase {
        // The label names the other phases already ("exams (after week 12)", "ended"), and a
        // course outside the week views by its lifecycle ("inactive").
        CoursePhase::Teaching | CoursePhase::Unknown
            if lifecycle.state.in_week_views() || timeline.current_week.is_some() =>
        {
            format!(" · {}", timeline.phase.as_str())
        }
        _ => String::new(),
    };
    println!(
        "  Now:       {}{phase} (phase {})",
        week_label(timeline, lifecycle),
        confidence(timeline.phase_confidence)
    );
    println!(
        "  Lifecycle: {} ({}){}",
        state_name(lifecycle),
        confidence(lifecycle.confidence),
        if lifecycle.suggest_removal {
            " — suggested for removal"
        } else {
            ""
        }
    );
    if let Some(reason) = turned_off_for(&overview.course, &overview.ai_access_off_for) {
        println!("  AI app:    {reason}");
    }
    println!("  Dates:     {}", dates_used(timeline));
    if let Some(label) = &timeline.term.ai_label {
        println!("             {}", read_by(label, &AsOf::now_local()));
    }
    for rejected in &timeline.term.not_used {
        let span = match (rejected.start, rejected.end) {
            (Some(start), Some(end)) => format!("{start} → {end}"),
            (Some(start), None) => format!("from {start}"),
            (None, Some(end)) if rejected.end_only => format!("end {end}"),
            (None, Some(end)) => format!("until {end}"),
            (None, None) => "no dates".to_string(),
        };
        println!(
            "  Not used:  {} ({span}): {}",
            source_name(rejected.source),
            rejected.reason.as_str().replace('_', " ")
        );
    }
    println!("  Evidence:");
    for text in timeline
        .evidence
        .iter()
        .cloned()
        .chain(lifecycle_lines(lifecycle))
    {
        println!("    - {text}");
    }
    Ok(())
}

fn dates_used(timeline: &CourseTimeline) -> String {
    let term = &timeline.term;
    let Some(first) = term.teaching.first() else {
        return "none known — set them with `course term <course> --start … --end …`".to_string();
    };
    let last_class = term.teaching.last().and_then(|s| s.last_class);
    // What the source of the dates doesn't say itself is named apart, with its own source.
    let mut apart = Vec::new();
    let ends_with = timeline.last_class_source();
    if last_class.is_some() && ends_with != term.anchor {
        apart.push(format!("; last class from {}", source_name(ends_with)));
    }
    let exams = term.exams_end.filter(|end| {
        let other = timeline
            .exams_end_source()
            .filter(|source| *source != term.anchor);
        if let Some(source) = other {
            let source = source_name(source).trim_start_matches("the ");
            apart.push(format!("; exams until {end} ({source})"));
        }
        other.is_none()
    });
    let end = exams
        .or(last_class)
        .map_or_else(|| "?".to_string(), |end| end.to_string());
    let origin = match term.anchor_origin {
        Some(CalendarOrigin::Legacy) => " — set in PageLamp 0.1, check them",
        _ => "",
    };
    let confidence = confidence(term.anchor_confidence);
    let source = match lender(timeline) {
        // "from DEM240H5 … (same session, medium)": one bracket, like the other sources.
        Some(course) => format!("{course} (same session, {confidence})"),
        None => format!("{} ({confidence})", source_name(term.anchor)),
    };
    format!(
        "{} → {end} from {source}{origin}{}",
        first.first_class,
        apart.concat()
    )
}

/// The course that lent the dates, when they are another course's of the same session.
fn lender(timeline: &CourseTimeline) -> Option<&str> {
    if timeline.term.anchor != TermAnchorSource::SameSession {
        return None;
    }
    timeline
        .evidence_items
        .iter()
        .find(|item| {
            matches!(
                item.evidence_code(),
                Some(EvidenceCode::SameSessionAnchor | EvidenceCode::SameSessionUnlocks)
            )
        })
        .and_then(|item| item.param("course"))
}

fn source_name(source: TermAnchorSource) -> &'static str {
    match source {
        TermAnchorSource::StudentConfirmed => "your dates",
        TermAnchorSource::LmsCourseDates => "the LMS course dates",
        TermAnchorSource::LmsTerm => "the LMS term",
        TermAnchorSource::FolderConfig => "the folder's dates",
        TermAnchorSource::InstitutionCalendar => "the school calendar",
        TermAnchorSource::SameSession => "another course of the same session",
        TermAnchorSource::PublishedWeekLabels => "the week numbers of posted materials",
        TermAnchorSource::NoAnchor => "nothing",
    }
}

/// `pagelamp course keep <course> [--until D | --clear]`
pub fn keep(
    app: &App,
    course: &str,
    until: Option<NaiveDate>,
    clear: bool,
    json: bool,
) -> anyhow::Result<()> {
    let course = if clear {
        app.clear_keep_course_current(course)?
    } else {
        app.keep_course_current(course, until)?
    };
    let lifecycle = app.course_overview(&course.id)?.lifecycle;
    if json {
        return print_json(&serde_json::json!({
            "course_id": course.id,
            "kept_current_until": lifecycle.kept_current_until,
            "lifecycle": lifecycle.state,
        }));
    }
    match lifecycle.kept_current_until {
        Some(until) => println!("{} counts as current until {until}.", course.display_name()),
        None => println!(
            "{} is back to its own dates ({}).",
            course.display_name(),
            state_name(&lifecycle)
        ),
    }
    Ok(())
}

/// What `pagelamp course calendar` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarAction {
    Show,
    Scan,
    Read {
        over_budget: bool,
    },
    /// `yes`: the student compared a proposal that isn't shown whole with the outline.
    Accept {
        id: i64,
        yes: bool,
        final_exam: Option<ExamDay>,
    },
    Dismiss(i64),
    Confirm,
}

/// The student's answer to when the final exam is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExamDay {
    On(NaiveDate),
    NoExam,
}

/// `--final-exam`: a day, or "none".
pub fn exam_day(text: &str) -> Result<ExamDay, String> {
    if text.eq_ignore_ascii_case("none") {
        return Ok(ExamDay::NoExam);
    }
    let day = text.parse().map(ExamDay::On);
    day.map_err(|_| "expected a day like 2026-12-15, or \"none\"".to_string())
}

/// `pagelamp course calendar <course> [--scan|--read|--accept N [--yes] [--final-exam DAY]
/// |--dismiss N|--confirm]`
pub async fn calendar(
    app: &App,
    course: &str,
    action: CalendarAction,
    json: bool,
) -> anyhow::Result<()> {
    match action {
        CalendarAction::Show => {}
        CalendarAction::Scan => match app.scan_course_calendar(course)? {
            Some(proposal) if !json => {
                println!("Proposal #{} from the syllabus scan.", proposal.id)
            }
            Some(_) => {}
            None if !json => {
                if app.course_calendar(course)?.sources_unreadable {
                    println!("The scan had nothing to read.");
                } else {
                    println!("The scan found nothing new to propose.");
                }
            }
            None => {}
        },
        CalendarAction::Read { over_budget } => {
            crate::features::refuse_unattended_plan_run(app, AiFeature::CourseCalendar)?;
            let generation_id = format!("cli-{}", std::process::id());
            let options = ReadCalendarOptions {
                override_budget: over_budget,
            };
            stop_on_ctrl_c(app, &generation_id);
            let read = app
                .read_course_calendar(course, &generation_id, options, |event| {
                    if let GenEvent::Started {
                        backend_label,
                        model,
                        ..
                    } = event
                    {
                        eprintln!("Reading with {backend_label} · {model}…");
                    }
                })
                .await;
            let proposal = match read {
                Ok(proposal) => proposal,
                Err(err) => {
                    // A run that didn't start: why, with the command that changes it.
                    if let Some(reason) = err.blocked {
                        let why = crate::text::reading_block_reason(reason);
                        anyhow::bail!(
                            "blocked: {} — {}",
                            reason.as_str(),
                            crate::text::for_course(&why, course)
                        );
                    }
                    return Err(err.into());
                }
            };
            if !json {
                println!("Proposal #{} read by AI.", proposal.id);
            }
        }
        CalendarAction::Accept {
            id,
            yes,
            final_exam,
        } => {
            let proposal = waiting_proposal(app, course, id)?;
            let asks_exam = proposal.asks_final_exam();
            if (!proposal.passing && !yes) || (asks_exam && final_exam.is_none()) {
                if !json {
                    print_proposal(&proposal);
                }
                let exam = match asks_exam {
                    true => " --final-exam <YYYY-MM-DD or none>",
                    false => "",
                };
                let command = format!(
                    "The outline doesn't show all of proposal #{id}. Compare its dates with the \
                     outline; if they match: `{CLI_NAME} course calendar <course> --accept {id} \
                     --yes{exam}`"
                );
                anyhow::bail!(crate::text::for_course(&command, course));
            }
            let edits = final_exam.map(|answer| {
                let day = match answer {
                    ExamDay::On(day) => Some(day),
                    ExamDay::NoExam => None,
                };
                CourseDatesInput {
                    final_exam_on: day,
                    no_final_exam: day.is_none(),
                    ..CourseDatesInput::from(&proposal.calendar)
                }
            });
            app.accept_calendar_proposal(id, edits)?;
        }
        CalendarAction::Dismiss(id) => {
            waiting_proposal(app, course, id)?;
            app.dismiss_calendar_proposal(id)?;
        }
        CalendarAction::Confirm => {
            app.confirm_course_calendar(course)?;
        }
    }
    let view = app.course_calendar(course)?;
    if json {
        return print_json(&view);
    }
    print_calendar_view(&view, course);
    Ok(())
}

/// Proposal `id` of this course: another course's number is refused, so that nothing is decided
/// for a course the command doesn't name.
fn waiting_proposal(app: &App, course: &str, id: i64) -> anyhow::Result<CalendarProposal> {
    let mut waiting = app.course_calendar(course)?.proposals.into_iter();
    if let Some(proposal) = waiting.find(|proposal| proposal.id == id) {
        return Ok(proposal);
    }
    let found = app.course_overview(course)?.course;
    let text = format!(
        "Proposal #{id} isn't one that waits for {}. Its own are in: `{CLI_NAME} course calendar \
         <course>`",
        found.display_name()
    );
    anyhow::bail!(crate::text::for_course(&text, course))
}

/// Whether the student pressed Ctrl-C while a run went on (`stop_on_ctrl_c`).
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Ctrl-C stops run `id` and waits for its end, so what it used is counted. A second one ends the
/// process at once (then the run's estimate is counted).
pub(crate) fn stop_on_ctrl_c(app: &App, id: &str) {
    let (app, id) = (app.clone(), id.to_string());
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_err() {
            return;
        }
        INTERRUPTED.store(true, Ordering::SeqCst);
        // Said first: the process may end as soon as the run has.
        say_stopping();
        let _ = app.cancel_generation(&id); // (a run that ended is fine)
        if tokio::signal::ctrl_c().await.is_ok() {
            end_by_interrupt();
            std::process::exit(130);
        }
    });
}

/// Says that the run is being stopped. Nobody may be reading any more (`2>&1 | tee` ends by the
/// same Ctrl-C): that neither ends the process nor panics, or the run would never be stopped and
/// counted. SIGPIPE is back to ending the process right after, as `main` set it.
fn say_stopping() {
    #[cfg(unix)]
    // SAFETY: changes what one signal does; no handler of ours runs.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let _ = writeln!(
        std::io::stderr(),
        "Stopping… Press Ctrl-C again to quit at once."
    );
    #[cfg(unix)]
    // SAFETY: as above.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// For the end of `main`: after Ctrl-C the process ends by the signal, as it would have without
/// `stop_on_ctrl_c`, also when the run ended well in that moment (its answer is kept and printed).
/// A shell then leaves its loop too, and doesn't start the next course's run.
pub(crate) fn end_if_interrupted() {
    if INTERRUPTED.load(Ordering::SeqCst) {
        end_by_interrupt();
    }
}

/// Ends the process by SIGINT. Windows has no such end: the exit code stays.
fn end_by_interrupt() {
    #[cfg(unix)]
    // SAFETY: the default action of SIGINT ends the process; nothing runs after it.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::raise(libc::SIGINT);
    }
}

/// `pagelamp course sharing <course>` without an answer: the one given so far, and what each
/// does. (It never asks on the terminal: a script can't hang on it.)
pub fn sharing(app: &App, course: &str, json: bool) -> anyhow::Result<()> {
    let found = app.course_overview(course)?.course;
    if json {
        return print_json(&serde_json::json!({
            "course_id": found.id,
            "material_sharing": found.material_sharing,
        }));
    }
    println!(
        "May the materials of {} be shared with an AI service? {}.",
        found.display_name(),
        crate::text::sharing_word(found.material_sharing)
    );
    for answer in MaterialSharing::ALL {
        if answer != MaterialSharing::Unanswered {
            println!(
                "  {:<12} {}",
                crate::text::sharing_word(answer),
                crate::text::sharing_meaning(answer)
            );
        }
    }
    println!("{}", crate::text::SHARING_SCOPE);
    let commands = format!(
        "Answer with `{CLI_NAME} course sharing <course> allowed`, `not-sure` or `not-allowed`; \
         `{CLI_NAME} course calendar <course>` lists what a syllabus reading would send."
    );
    println!("{}", crate::text::for_course(&commands, course));
    Ok(())
}

/// `course`: as the student named it, for the commands in what is printed.
fn print_calendar_view(view: &CourseCalendarView, course: &str) {
    match &view.accepted {
        Some(accepted) => {
            let stale = if accepted.stale {
                " — a quoted material changed; read it again?"
            } else {
                ""
            };
            println!(
                "In force: {}{stale}",
                provenance(
                    accepted.origin,
                    accepted.ai_label.as_ref(),
                    &AsOf::now_local()
                )
            );
            print_course_calendar(&accepted.calendar, "  ");
            if accepted.in_doubt {
                let estimate = format!(
                    "The weeks count as an estimate: the outline doesn't show all of these dates, \
                     or disagrees with them. If they are right: `{CLI_NAME} course calendar \
                     <course> --confirm`"
                );
                println!("  {}", crate::text::for_course(&estimate, course));
            }
        }
        None => println!("No calendar in force."),
    }
    for proposal in &view.proposals {
        print_proposal(proposal);
    }
    if view.sources_unreadable {
        println!("{}", crate::text::sources_unreadable());
    }
    println!("Materials a reading uses:");
    for candidate in &view.candidates {
        let state = match candidate.left_out {
            None if candidate.reason == CandidateReason::DatedParts => {
                "only its passages with dates, by AI".to_string()
            }
            None => "read".to_string(),
            Some(reason) => format!("not read: {}", left_out_word(reason)),
        };
        let download = if candidate.downloadable {
            " (can be downloaded)"
        } else {
            ""
        };
        println!("  [{state}] {}{download}", candidate.title);
    }
    match view.blocked {
        None => {}
        // Said above the list.
        Some(reason @ BlockReason::SourceChoicesUnreadable) => {
            println!("Reading with AI: not now ({}).", reason.as_str());
        }
        Some(reason) => {
            let why = crate::text::reading_block_reason(reason);
            println!(
                "Reading with AI: not now ({}): {}",
                reason.as_str(),
                crate::text::for_course(&why, course)
            );
        }
    }
}

/// A proposal, its dates with their quotes, and what the student has to look at.
fn print_proposal(proposal: &CalendarProposal) {
    let questions = questions(&proposal.dates, &proposal.conflicts);
    let verdict = if proposal.passing {
        "compare the dates with your outline".to_string()
    } else if !questions.is_empty() {
        format!("{} thing(s) to check before you accept", questions.len())
    } else if proposal.low_quality {
        "many dates were left out: check the others".to_string()
    } else {
        "the outline doesn't show all of it, compare the dates".to_string()
    };
    let week = proposal
        .resulting_week_today
        .map_or_else(|| "no week".to_string(), |week| format!("week {week}"));
    println!(
        "Proposal #{}: {}; {verdict}; after accepting: {week}, {}",
        proposal.id,
        provenance(
            proposal.origin,
            proposal.ai_label.as_ref(),
            &AsOf::now_local()
        ),
        phase_word(proposal.resulting_phase)
    );
    for date in &proposal.dates {
        let when = match date.end {
            Some(end) => format!("{} – {}", day(date.date), day(end)),
            None => day(date.date),
        };
        println!("  {:<11} {when}", kind_word(date.kind));
        if date.from_institution {
            println!("      from the university's calendar; no dates for it in your materials");
        }
        print_quotes(&date.evidence);
    }
    for question in questions {
        println!("  {:<11} {question}", "to check");
    }
    for what in &proposal.not_shown {
        println!("  {:<11} {}", "not shown", not_shown(what));
        print_quotes(&what.evidence);
    }
    if !proposal.no_final_exam.is_empty() {
        println!("  {:<11} none, an announcement says", "final exam");
        print_quotes(&proposal.no_final_exam);
    }
    if !proposal.lost_quotes_in.is_empty() {
        println!(
            "  {:<11} some of these words can't be found in {} any more",
            "changed",
            proposal.lost_quotes_in.join(", ")
        );
    }
    let dropped: u32 = proposal.dropped.iter().map(|d| d.count).sum();
    if dropped > 0 {
        println!("  {dropped} item(s) left out: their words weren't in the materials");
    }
}

/// "2026-09-08 (Tue)": with its weekday a date is easier to compare with the outline.
fn day(date: NaiveDate) -> String {
    date.format("%Y-%m-%d (%a)").to_string()
}

fn print_quotes(evidence: &[DateEvidence]) {
    for evidence in evidence {
        if let Some(quote) = &evidence.quote {
            let place = evidence
                .locator
                .as_deref()
                .map_or_else(String::new, |l| format!(", {l}"));
            println!("      \"{quote}\" — {}{place}", evidence.title);
        }
    }
}

fn print_course_calendar(calendar: &CourseCalendar, indent: &str) {
    for segment in &calendar.segments {
        let end = segment.last_class.map_or_else(|| "?".to_string(), day);
        println!(
            "{indent}Classes {} – {end}, weeks from {}",
            day(segment.first_class),
            segment.first_week_number
        );
    }
    for item in &calendar.breaks {
        println!(
            "{indent}Break {} – {}{}",
            item.span.start,
            item.span.end,
            if item.numbered { " (numbered)" } else { "" }
        );
    }
    if let Some(exams) = calendar.exam_period {
        println!("{indent}Exams {} – {}", exams.start, exams.end);
    }
    if let Some(exam) = calendar.final_exam_on {
        println!("{indent}Final exam {}", day(exam));
    }
}

/// Where a calendar's dates came from; for a model's, also which one and on which day.
fn provenance(origin: CalendarOrigin, label: Option<&AiLabel>, at: &AsOf) -> String {
    match (origin, label) {
        (_, Some(label)) => format!(
            "read by AI · {} · {} · {}{}",
            label.backend_label,
            label.model,
            at.local_date(label.created_at),
            if label.on_device {
                " (on this computer — check the dates)"
            } else {
                ""
            }
        ),
        (CalendarOrigin::Scan, None) => "from the syllabus scan".to_string(),
        (CalendarOrigin::User, None) => "your dates".to_string(),
        (CalendarOrigin::Legacy, None) => "set in PageLamp 0.1, check them".to_string(),
        // A calendar restored with its course keeps its origin but not the model's label.
        (CalendarOrigin::Ai, None) => "read by AI".to_string(),
        (CalendarOrigin::AiApp, None) => "proposed by your AI app".to_string(),
        (CalendarOrigin::Restored, None) => "restored with the course".to_string(),
    }
}

fn when(start: NaiveDate, end: Option<NaiveDate>) -> String {
    match end.filter(|end| *end != start) {
        Some(end) => format!("{start} to {end}"),
        None => start.to_string(),
    }
}

/// What the materials don't show (`CalendarProposal::not_shown`), in one line.
fn not_shown(what: &NotShown) -> String {
    let days = what.date.map(|date| when(date, what.end));
    let days = days.unwrap_or_else(|| "?".to_string());
    let part = match what.segment {
        0 => "",
        _ => " (second part)",
    };
    let counted = |start: &str| match what.week {
        Some(week) => format!("{start} (counted as week {week})"),
        None => start.to_string(),
    };
    match what.code {
        NotShownCode::AnotherYear => "this year's dates: these fit another year".to_string(),
        NotShownCode::Year => "which year the dates are in".to_string(),
        NotShownCode::FirstClass => format!("that {days} is the first class{part}"),
        NotShownCode::LastClass if what.date.is_none() => format!("when the last class is{part}"),
        NotShownCode::LastClass => format!("that {days} is the last class{part}"),
        NotShownCode::FinalExam => format!("that {days} is the final exam"),
        NotShownCode::WeekNumbers => "enough dated week numbers to check the count".to_string(),
        NotShownCode::WeekAfterBreak => {
            counted(&format!("which week number follows the break of {days}"))
        }
        NotShownCode::SecondHalfNumber => counted("which week number the second part starts with"),
        NotShownCode::BreakNotStated => format!("in words, that {days} is a break"),
        NotShownCode::DaysOff => "when these days off are".to_string(),
        NotShownCode::WeekDoesNotFit => match what.week {
            Some(week) if what.date.is_none() => {
                format!("the same count: it has a week {week}, after these dates end")
            }
            Some(week) => format!("the same count: it has {days} in week {week}"),
            None => format!("the same count for {days}"),
        },
        NotShownCode::ClassInReadingWeek => {
            format!("the university's reading week: it has a class on {days}")
        }
        NotShownCode::UnreadDate => "a date PageLamp can read here".to_string(),
        NotShownCode::DatesDontFit => format!("dates that fit each other: {days}"),
        NotShownCode::NotesDisagree => {
            "the same week numbers as the course's other materials".to_string()
        }
    }
}

/// What the materials leave open, one line each: "break: 2026-10-26 to 2026-10-30, or
/// 2026-11-02 to 2026-11-06".
fn questions(dates: &[ProposedDate], conflicts: &[CalendarConflict]) -> Vec<String> {
    let line = |kind: DateKind, options: Vec<String>| {
        let options = if options.is_empty() {
            "the materials leave it open".to_string()
        } else {
            options.join(", or ")
        };
        format!("{}: {options}", kind_word(kind))
    };
    let other_readings = dates.iter().filter(|date| !date.alternatives.is_empty());
    let mut lines: Vec<String> = other_readings
        .map(|date| {
            let others = date.alternatives.iter().map(|a| when(a.date, a.end));
            let first = std::iter::once(when(date.date, date.end));
            line(date.kind, first.chain(others).collect())
        })
        .collect();
    lines.extend(conflicts.iter().map(|conflict| {
        if conflict.code == ConflictCode::SyllabusFromAnotherYear {
            return format!("{}: looks like another year's", kind_word(conflict.kind));
        }
        let options = conflict.options.iter().map(|o| when(o.date, o.end));
        line(conflict.kind, options.collect())
    }));
    lines
}

fn kind_word(kind: DateKind) -> &'static str {
    match kind {
        DateKind::FirstClass => "first class",
        DateKind::LastClass => "last class",
        DateKind::BreakSpan => "break",
        DateKind::ExamPeriod => "exams",
        DateKind::FinalExam => "final exam",
        DateKind::WeekStart => "week",
    }
}

fn left_out_word(reason: CandidateLeftOut) -> &'static str {
    match reason {
        CandidateLeftOut::NoText => "no text",
        CandidateLeftOut::Scanned => "scanned, no text",
        CandidateLeftOut::OverBudget => "over the limit",
        CandidateLeftOut::ExcludedByStudent => "you removed it",
    }
}

fn phase_word(phase: CoursePhase) -> &'static str {
    match phase {
        CoursePhase::NotStarted => "not started",
        CoursePhase::Teaching => "teaching",
        CoursePhase::Break => "break",
        CoursePhase::ExamPeriod => "exams",
        CoursePhase::Ended => "ended",
        CoursePhase::Unknown => "phase unknown",
    }
}

/// Said before a copy of a calendar PageLamp doubts (`SessionCourses::copy_in_doubt`).
fn copy_in_doubt(from: &str) -> String {
    format!(
        "PageLamp isn't sure about {from}'s calendar (its outline doesn't show all of it, or its \
         materials say something else): check it first. A copy is marked as an estimate too, \
         until you save the dates in that course."
    )
}

/// `pagelamp course copy-dates <from> [<to>…] [--same-session]`: the student's dates of one
/// course (its whole calendar, when it has one) become the dates of other courses of its
/// session. Without courses to copy to, it lists the session's courses.
pub fn copy_dates(
    app: &App,
    from: &str,
    to: Vec<String>,
    same_session: bool,
    json: bool,
) -> anyhow::Result<()> {
    let overview = app.course_overview(from)?;
    // What a copy gives the others: its calendar in force, or its first and last day of classes.
    let has_calendar = overview.timeline.term.own_calendar;
    let from_course = overview.course;
    let from_name = from_course.display_name();
    let session = app.session_courses(&from_course.id)?;
    let Some(code) = &session.session else {
        // The code may end in a session code all the same: then its school (its LMS host, or
        // a folder course's `institution`) isn't one whose sessions PageLamp reads.
        if parse_uoft_session(from_course.code.as_deref(), &from_course.name).is_some() {
            anyhow::bail!(
                "{from_name}'s school isn't one PageLamp reads session codes for, so no other \
                 course shares its dates."
            );
        }
        anyhow::bail!(
            "{from_name} has no session code at the end of its code or name, so no other course \
             shares its dates."
        );
    };
    if session.campus.is_none() {
        anyhow::bail!(
            "{from_name}'s code doesn't say its campus (the digit after the course number), so \
             PageLamp can't tell which courses of session {code} share its dates."
        );
    }
    if to.is_empty() && !same_session {
        if json {
            return print_json(&session);
        }
        if session.courses.is_empty() {
            println!("{from_name} is the only course of session {code}.");
            return Ok(());
        }
        println!("Courses of session {code} besides {from_name}:");
        for course in &session.courses {
            let own = match (course.student_start, course.student_end) {
                _ if course.own_calendar => {
                    " — counts its weeks from a calendar of its own, which a copy leaves alone"
                        .to_string()
                }
                (None, None) => String::new(),
                (start, end) => format!(
                    " — has its own dates ({} → {}), which would be replaced",
                    start.map_or_else(|| "?".to_string(), |d| d.to_string()),
                    end.map_or_else(|| "?".to_string(), |d| d.to_string())
                ),
            };
            println!(
                "  {}{}{own}",
                course.code.as_deref().unwrap_or(&course.name),
                if course.hidden { " (hidden)" } else { "" }
            );
        }
        if session.copy_refused {
            println!(
                "{from_name}'s calendar has no first day of classes, so it can't be copied: set \
                 its dates first."
            );
        } else if session.starts_late {
            println!("{from_name}'s dates start later than the term, so they stay in that course.");
        } else {
            if has_calendar {
                println!(
                    "A copy gives them its whole calendar: the days of classes, the week numbers, \
                     the breaks and the exam period."
                );
            }
            if session.copy_in_doubt {
                println!("{}", copy_in_doubt(&from_name));
            }
            println!("Name the courses to copy to, or use --same-session for all of them.");
        }
        return Ok(());
    }
    let to = if same_session {
        session
            .courses
            .iter()
            .map(|c| c.course_id.clone())
            .collect()
    } else {
        to
    };
    if session.copy_in_doubt {
        // Never in the JSON, which is the report alone.
        if json {
            eprintln!("{}", copy_in_doubt(&from_name));
        } else {
            println!("{}", copy_in_doubt(&from_name));
        }
    }
    let report = app.apply_course_dates_to(&from_course.id, to)?;
    if json {
        return print_json(&report);
    }
    // A course by its code (or its name without one); anything else as it was given.
    let label = |id: &str| -> String {
        let course = session
            .courses
            .iter()
            .find(|c| c.course_id == id)
            .map(|c| (c.code.clone(), c.name.clone()))
            .or_else(|| {
                app.course_overview(id)
                    .ok()
                    .map(|o| (o.course.code, o.course.name))
            });
        match course {
            Some((code, name)) => code.unwrap_or(name),
            None => id.to_string(),
        }
    };
    if report.applied.is_empty() {
        println!("No course got the dates of {from_name}.");
    } else {
        if has_calendar {
            println!("The calendar of {from_name} now counts the weeks of these courses too:");
        } else {
            println!("The dates of {from_name} are now also the dates of:");
        }
        for id in &report.applied {
            println!("  {}", label(id));
        }
    }
    for skipped in &report.skipped {
        println!(
            "{}",
            crate::text::copy_skipped(skipped.reason, &label(&skipped.course_id))
        );
    }
    Ok(())
}

/// `--now` or a purge, where the files to keep couldn't get their own folder.
const NOT_SET_ASIDE: &str = "Its data isn't deleted yet: the files to keep couldn't be set aside. \
     Close any that are open, then run `course purge <id>` again.";
/// The same after any other error.
const NOT_DELETED: &str =
    "Its data isn't deleted yet because of an unexpected error. Run `course purge <id>` again.";
pub const BACKUP_FAILED: &str = "The pre-update backup couldn't be deleted. It is still in the data \
     folder; PageLamp tries again at each start and each sync.";

/// "in 1 day", "in 3 days"; a removal that is due already waits for a sync, or for the app,
/// which deletes what is due once per launch: at its start, or when it finds one while it is open.
fn when_deleted(days: u32) -> String {
    match days {
        0 => "at the next sync, or by the PageLamp app".to_string(),
        1 => "in 1 day".to_string(),
        days => format!("in {days} days"),
    }
}

/// What removing one course would take and keep (`removal_preview_text`).
fn preview_lines(item: &RemovalPreviewItem, keep_files: bool) -> Vec<String> {
    let label = item.code.as_deref().unwrap_or(&item.name);
    let mut lines = vec![format!(
        "{label} — {} materials, {} deadlines",
        item.materials, item.deadlines
    )];
    let counted = item.uncounted_folders.is_empty();
    if item.downloaded_files > 0 || !counted {
        let where_to = match keep_files {
            true => "stay in the data folder's files/, in a folder ending in \"(kept)\"",
            false => "go to the Trash (--keep-files keeps them)",
        };
        lines.push(format!(
            "  {}{} files ({} KB) in its download folder, with any of your own there, {where_to}",
            if counted { "" } else { "At least " },
            item.downloaded_files,
            item.downloaded_bytes.div_ceil(1024)
        ));
    }
    for folder in &item.uncounted_folders {
        lines.push(format!(
            "  Not everything in the folder {folder} could be read, so there may be more files."
        ));
    }
    for folder in &item.shared_folders {
        lines.push(format!(
            "  Its folder {folder} stays as long as a course of another source uses it (a \
             removed course does until its data is deleted)."
        ));
    }
    if item.own_folder_untouched {
        lines.push("  Your folder isn't changed; PageLamp stops reading it.".into());
    }
    if item.custom_settings {
        lines.push("  Your settings for it are kept for a restore.".into());
    }
    if item.cannot_sync_again {
        lines.push(
            "  It can't be synced again: Canvas no longer lists it, or restricts access to it."
                .into(),
        );
    }
    lines
}

/// `pagelamp course remove <courses…> [--dry-run] [--now] [--keep-files] [--delete-backup]
/// [--yes]`: shows what goes, then asks (design §7.13); `--dry-run` only shows it, `--yes`
/// neither shows nor asks. Without a terminal and without `--yes`, nothing changes.
pub async fn remove(
    app: &App,
    courses: Vec<String>,
    dry_run: bool,
    options: RemoveOptions,
    yes: bool,
    json: bool,
) -> anyhow::Result<()> {
    if dry_run {
        let preview = app.removal_preview(courses)?;
        if json {
            return print_json(&preview);
        }
        print!("{}", removal_preview_text(&preview, &options));
        return Ok(());
    }
    let courses = if yes {
        courses
    } else {
        // Before the question, on stderr: stdout keeps only the result (`--json` too). An
        // unknown or already removed course fails here, before anything is asked.
        let preview = app.removal_preview(courses)?;
        eprint!("{}", removal_preview_text(&preview, &options));
        confirm(&removal_question(&preview, &options), false)?;
        // Exactly what was shown, by id: a course removed or pruned while the question waits
        // is then not found, and a code can't land on another course.
        preview
            .items
            .iter()
            .map(|item| item.course_id.clone())
            .collect()
    };
    let report = app.remove_courses(courses, options).await?;
    if json {
        return print_json(&report);
    }
    for removed in &report.removed {
        let label = removed.code.as_deref().unwrap_or(&removed.name);
        match removed.purge_in_days {
            Some(days) if !report.purged_now => println!(
                "Removed {label}. Its data is deleted {}; undo with `{} course restore \"{}\"`.",
                when_deleted(days),
                pagelamp_core::brand::CLI_NAME,
                removed.removed_id
            ),
            _ if report.not_set_aside.contains(&removed.removed_id) => {
                println!("Removed {label}. {NOT_SET_ASIDE}")
            }
            _ if report.failed.contains(&removed.removed_id) => {
                println!("Removed {label}. {NOT_DELETED}")
            }
            _ => println!(
                "Deleted {label}. Restoring it means syncing it again, if its source still lists it."
            ),
        }
        if removed.files_pending {
            println!(
                "  Its downloaded files couldn't be moved to the Trash; PageLamp tries again at \
                 each start and each sync."
            );
        }
    }
    if report.backup_deleted {
        println!("The pre-update backup was deleted.");
    } else if report.backup_failed {
        println!("{BACKUP_FAILED}");
    }
    Ok(())
}

/// What a removal takes and keeps, per course, as `--dry-run` shows it and as the question
/// before a removal follows (with the options already chosen).
fn removal_preview_text(preview: &RemovalPreview, options: &RemoveOptions) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for item in &preview.items {
        for line in preview_lines(item, options.keep_downloaded_files) {
            let _ = writeln!(text, "{line}");
        }
    }
    if let Some(backup) = &preview.backup {
        let _ = writeln!(
            text,
            "The pre-update backup ({} days old) is a copy of PageLamp's whole database from before \
             that update, with these courses if they were in PageLamp then{}.",
            backup.age_days,
            if options.delete_pre_update_backup && backup.delete_by_default {
                "; it is deleted with them (--delete-backup)"
            } else if options.delete_pre_update_backup {
                "; it is deleted with them (--delete-backup), though it is the way back if the \
                 update went wrong"
            } else if backup.delete_by_default {
                "; consider --delete-backup"
            } else {
                ": keep it until you know the update works"
            }
        );
    }
    text
}

/// The question after the preview: when the data goes, and whether it can be undone.
fn removal_question(preview: &RemovalPreview, options: &RemoveOptions) -> String {
    let labels: Vec<&str> = preview
        .items
        .iter()
        .map(|item| item.code.as_deref().unwrap_or(&item.name))
        .collect();
    let labels = labels.join(", ");
    if options.purge_now {
        format!("Remove {labels} and delete the local data now? This can't be undone.")
    } else {
        format!(
            "Remove {labels}? The local data is deleted in {} days; `{} course restore` undoes it until then.",
            pagelamp_core::removal::PURGE_AFTER_DAYS,
            pagelamp_core::brand::CLI_NAME
        )
    }
}

/// `pagelamp course removed`
pub fn removed(app: &App, json: bool) -> anyhow::Result<()> {
    let removed = app.removed_courses()?;
    if json {
        return print_json(&removed);
    }
    if removed.is_empty() {
        println!("No removed courses.");
    }
    for course in &removed {
        let label = course.code.as_deref().unwrap_or(&course.name);
        let state = match (course.state, course.purge_in_days) {
            (TombstoneState::Pending, Some(days)) => {
                format!("data deleted {} (undo possible)", when_deleted(days))
            }
            (TombstoneState::Restoring, _) => {
                "being restored, or the restore was interrupted".to_string()
            }
            _ => "deleted; restoring means syncing again, if its source still lists it".to_string(),
        };
        let files = if course.files_pending {
            "; downloaded files still wait to be moved"
        } else if course.keep_files && course.source_kind == SourceKind::Canvas {
            match course.state {
                TombstoneState::Pending if course.purge_in_days == Some(0) => {
                    "; any downloaded files will be kept (close any that are open)"
                }
                TombstoneState::Pending => "; any downloaded files will be kept",
                _ => {
                    "; any downloaded files were kept in the data folder's files/, in a folder ending in \"(kept)\""
                }
            }
        } else {
            ""
        };
        println!("{label} — {state}{files}  [{}]", course.removed_id);
    }
    if app.status()?.backup_deletion_failed {
        println!("{BACKUP_FAILED}");
    }
    Ok(())
}

/// `pagelamp course restore <removed id>`
pub async fn restore(app: &App, removed_id: &str, json: bool) -> anyhow::Result<()> {
    let outcome = app.restore_course(removed_id).await?;
    if json {
        return print_json(&outcome);
    }
    match (outcome.restored, outcome.failure) {
        (true, _) => println!("Restored."),
        (false, Some(RestoreFailure::Offline)) => println!(
            "Not restored: Canvas couldn't be reached. Check your internet connection, or try \
             again later."
        ),
        (false, Some(RestoreFailure::AccessRestricted)) => {
            println!("Not restored: Canvas restricts access to this course.")
        }
        (false, Some(RestoreFailure::NotListed)) => {
            println!("Not restored: its source no longer lists this course.")
        }
        (false, Some(RestoreFailure::FilesNotMoved)) => println!(
            "Not restored: its downloaded files couldn't be moved. Close any that are open, then \
             try again."
        ),
        (false, _) => println!("Not restored: the sync didn't bring it back."),
    }
    for warning in &outcome.warnings {
        println!("  - {warning}");
    }
    if outcome.files_kept {
        println!(
            "Files that were still in its folder are kept in the data folder's files/, in a folder \
             ending in \"(kept)\"."
        );
    }
    Ok(())
}

/// `pagelamp course purge [<removed ids…>] [--permanent] [--yes]`: shows what goes, then asks;
/// `--yes` neither shows nor asks. Nothing to delete: nothing is asked. Without a terminal and
/// without `--yes`, nothing changes.
pub async fn purge(
    app: &App,
    removed_ids: Vec<String>,
    permanent: bool,
    yes: bool,
    json: bool,
) -> anyhow::Result<()> {
    let ids = (!removed_ids.is_empty()).then_some(removed_ids);
    let ids = if yes {
        ids
    } else {
        // The facade's own choice of what a purge does; an unknown id fails here.
        let targets = app.purge_targets(ids.as_deref())?;
        if !targets.courses.is_empty() {
            eprint!("{}", purge_preview_text(&targets, permanent));
            confirm(&purge_question(&targets, permanent), false)?;
        }
        // Exactly what was shown: a removal that falls due while the question waits isn't added.
        Some(
            targets
                .courses
                .iter()
                .map(|course| course.removed_id.clone())
                .collect(),
        )
    };
    let report = app.purge_removed_courses(ids, permanent).await?;
    if json {
        return print_json(&report);
    }
    for line in purge_lines(&report, permanent) {
        println!("{line}");
    }
    Ok(())
}

/// What a purge does, per removed course. (Only Canvas courses have a download folder; whether
/// one is there isn't looked up, and a folder another source's course uses stays.)
fn purge_preview_text(targets: &PurgeTargets, permanent: bool) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for course in &targets.courses {
        let label = course.code.as_deref().unwrap_or(&course.name);
        let canvas = course.source_kind == SourceKind::Canvas;
        let what = match (course.state, course.keep_files) {
            (TombstoneState::Pending, _) if !canvas => {
                "its local data is deleted now, and its undo ends"
            }
            (TombstoneState::Pending, false) => {
                "its local data is deleted now, and its undo ends; any files in its download folder \
                 go to the Trash, with any of your own there"
            }
            (TombstoneState::Pending, true) => {
                "its local data is deleted now, and its undo ends; any downloaded files stay in the \
                 data folder's files/, in a folder ending in \"(kept)\""
            }
            (_, false) => {
                "its downloaded files still on this computer go to the Trash, with any of your own there"
            }
            (_, true) => {
                "its downloaded files stay in the data folder's files/, in a folder ending in \"(kept)\""
            }
        };
        let _ = writeln!(text, "{label} — {what}");
    }
    if targets.deletes_backup {
        text.push_str("The pre-update backup is deleted too (asked for with --delete-backup).\n");
    }
    let canvas_files =
        |course: &RemovedCourse| course.source_kind == SourceKind::Canvas && !course.keep_files;
    if permanent && targets.courses.iter().any(canvas_files) {
        text.push_str(
            "Where the Trash can't take downloaded files, they are deleted permanently, with any of \
             your own in that folder (--permanent).\n",
        );
    }
    text
}

/// The question after the purge preview.
fn purge_question(targets: &PurgeTargets, permanent: bool) -> String {
    let n = targets.courses.len();
    let deletes = targets
        .courses
        .iter()
        .any(|course| course.state == TombstoneState::Pending);
    let trashed = targets.courses.iter().filter(|c| !c.keep_files).count();
    if !deletes && trashed == 0 {
        // The files of courses purged before, which the student asked to keep.
        format!("Set the downloaded files of {n} removed course(s) aside?")
    } else if permanent || deletes {
        format!("Delete the data of {n} removed course(s) now? This can't be undone.")
    } else {
        format!("Move the downloaded files of {trashed} removed course(s) to the Trash?")
    }
}

fn purge_lines(report: &PurgeReport, permanent: bool) -> Vec<String> {
    let files_pending = match permanent {
        true => {
            "not all of the downloaded files could be moved or deleted. Close any that are open, then try again."
        }
        false => {
            "the downloaded files couldn't be moved. Close any that are open; PageLamp tries again at each start and each sync (--permanent deletes files that were to go to the Trash for good, with any of your own in that folder)."
        }
    };
    let mut lines: Vec<String> = [
        (&report.not_set_aside, NOT_SET_ASIDE),
        (&report.failed, NOT_DELETED),
        (
            &report.deleted_permanently,
            "the downloaded files were deleted permanently.",
        ),
        (
            &report.moved_to_trash,
            "the downloaded files are in the Trash now.",
        ),
        (&report.files_pending, files_pending),
    ]
    .iter()
    .filter(|(ids, _)| !ids.is_empty())
    .map(|(ids, text)| format!("{}: {text}", ids.join(", ")))
    .collect();
    // "Deleted 0" only when there is nothing else to say: a course's data can be gone already, and
    // only its files waited.
    if !report.purged.is_empty() || lines.is_empty() {
        lines.insert(0, format!("Deleted {} course(s).", report.purged.len()));
    }
    if report.backup_deleted {
        lines.push("The pre-update backup was deleted.".into());
    } else if report.backup_failed {
        lines.push(BACKUP_FAILED.into());
    }
    lines
}

#[cfg(test)]
mod tests {
    use pagelamp_core::calendar::assemble::{
        AlternativeDate, CalendarConflict, ConflictCode, DateKind,
    };
    use pagelamp_core::calendar::proof::{NotShown, NotShownCode};
    use pagelamp_core::dates::{local_to_utc, time_zone};
    use pagelamp_core::model::{Event, EventKind};
    use pagelamp_core::term::CalendarOrigin;

    use super::*;

    #[test]
    fn what_the_outline_doesnt_show_is_said_in_words() {
        let what = |code, date: Option<&str>, end: Option<&str>, week| NotShown {
            code,
            segment: 0,
            date: date.map(|date| date.parse().unwrap()),
            end: end.map(|end| end.parse().unwrap()),
            week,
            evidence: Vec::new(),
        };
        let (start, end) = (Some("2026-10-26"), Some("2026-10-30"));
        for (what, line) in [
            (
                what(NotShownCode::WeekAfterBreak, start, end, Some(8)),
                "which week number follows the break of 2026-10-26 to 2026-10-30 (counted as week 8)",
            ),
            (
                what(NotShownCode::LastClass, None, None, None),
                "when the last class is",
            ),
            (
                what(NotShownCode::FirstClass, Some("2026-09-08"), None, None),
                "that 2026-09-08 is the first class",
            ),
            (
                what(
                    NotShownCode::WeekDoesNotFit,
                    Some("2026-11-03"),
                    None,
                    Some(12),
                ),
                "the same count: it has 2026-11-03 in week 12",
            ),
        ] {
            assert_eq!(not_shown(&what), line);
        }
    }

    #[test]
    fn what_a_proposal_leaves_open_is_listed() {
        let option = |start: &str, end: Option<&str>| AlternativeDate {
            date: start.parse().unwrap(),
            end: end.map(|end| end.parse().unwrap()),
            label: String::new(),
            evidence: Vec::new(),
            numbered: None,
            first_week_number: None,
        };
        let conflict = |code, kind, options| CalendarConflict {
            code,
            kind,
            segment: 0,
            options,
        };
        let conflicts = [
            conflict(
                ConflictCode::Inconsistent,
                DateKind::BreakSpan,
                vec![
                    option("2026-10-26", Some("2026-10-30")),
                    option("2026-11-02", None),
                ],
            ),
            conflict(ConflictCode::Inconsistent, DateKind::FirstClass, vec![]),
            conflict(
                ConflictCode::SyllabusFromAnotherYear,
                DateKind::LastClass,
                vec![],
            ),
        ];
        assert_eq!(
            questions(&[], &conflicts),
            [
                "break: 2026-10-26 to 2026-10-30, or 2026-11-02",
                "first class: the materials leave it open",
                "last class: looks like another year's",
            ]
        );
    }

    /// A calendar restored with its course keeps its origin but not the model's label: it
    /// still says where it came from, in words.
    #[test]
    fn a_calendar_without_its_label_still_says_where_it_came_from() {
        let provenance = |origin, label| provenance(origin, label, &AsOf::now_local());
        assert_eq!(provenance(CalendarOrigin::Ai, None), "read by AI");
        assert_eq!(
            provenance(CalendarOrigin::AiApp, None),
            "proposed by your AI app"
        );
        assert_eq!(
            provenance(CalendarOrigin::Restored, None),
            "restored with the course"
        );
    }

    /// The CLI shows a day on the clock it was stored by (`AsOf`), not by chrono's `Local`,
    /// which a `TZ` variable can set to another zone.
    #[test]
    fn days_are_the_students_own() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 29).unwrap();
        for zone in [
            "America/Toronto",
            "Pacific/Kiritimati",
            "Pacific/Pago_Pago",
            "UTC",
        ] {
            let tz = time_zone(zone).unwrap();
            let at = AsOf {
                tz: Some(tz),
                ..AsOf::now_local()
            };
            for (hour, minute) in [(0, 10), (23, 50)] {
                let time = day.and_hms_opt(hour, minute, 0).unwrap();
                let instant = local_to_utc(time, &tz).unwrap();
                let label = AiLabel {
                    backend_label: "Demo".into(),
                    model: "demo-1".into(),
                    created_at: instant,
                    on_device: false,
                };
                assert_eq!(
                    read_by(&label, &at),
                    "read by Demo · demo-1 on 2026-09-29, confirmed by you",
                    "{zone} {hour}:{minute}"
                );
                assert_eq!(
                    provenance(CalendarOrigin::Ai, Some(&label), &at),
                    "read by AI · Demo · demo-1 · 2026-09-29",
                    "{zone} {hour}:{minute}"
                );
                let deadline = Deadline {
                    event: Event {
                        id: "demo/event/1".into(),
                        source_id: "demo".into(),
                        course_id: None,
                        kind: EventKind::AssignmentDue,
                        title: "Problem Set 1".into(),
                        starts_at: None,
                        ends_at: None,
                        due_at: Some(instant),
                        url: None,
                        updated_at: instant,
                        course_hint: None,
                    },
                    course_code: None,
                    course_name: None,
                    done: None,
                };
                let next = next_due(&deadline, &at);
                assert_eq!(
                    next.as_deref(),
                    Some("next: Problem Set 1 Sep 29"),
                    "{zone}"
                );
            }
        }
    }

    fn item(files: u32, uncounted: &[&str]) -> RemovalPreviewItem {
        serde_json::from_value(serde_json::json!({
            "course_id": "canvas:lms.example.edu/course/101",
            "code": "DEMO101",
            "name": "Demo Methods",
            "source_kind": "canvas",
            "lifecycle": {
                "state": "current", "group": "current", "confidence": "high",
                "evidence_items": [], "suggest_removal": false, "reviewed": false,
                "is_active": true,
            },
            "materials": 2,
            "downloaded_files": files,
            "downloaded_bytes": 2048,
            "uncounted_folders": uncounted,
            "shared_folders": [],
            "deadlines": 1,
            "generated_items": 0,
            "custom_settings": false,
            "own_folder_untouched": false,
            "cannot_sync_again": !uncounted.is_empty(),
            "lost_after_purge": [],
        }))
        .unwrap()
    }

    #[test]
    fn a_preview_says_when_its_count_is_not_complete() {
        let trash = "in its download folder, with any of your own there, go to the Trash \
                     (--keep-files keeps them)";
        let head = "DEMO101 — 2 materials, 1 deadlines".to_string();
        assert_eq!(
            preview_lines(&item(3, &[]), false),
            [head.clone(), format!("  3 files (2 KB) {trash}")]
        );
        assert_eq!(
            preview_lines(&item(0, &[]), false),
            std::slice::from_ref(&head)
        );
        let unread = "  Not everything in the folder DEMO101-101 could be read, so there may be \
                      more files.";
        let gone = "  It can't be synced again: Canvas no longer lists it, or restricts access \
                    to it.";
        for files in [3, 0] {
            assert_eq!(
                preview_lines(&item(files, &["DEMO101-101"]), false),
                [
                    head.clone(),
                    format!("  At least {files} files (2 KB) {trash}"),
                    unread.into(),
                    gone.into()
                ]
            );
        }
    }

    /// Before a purge, what happens to the download folder is said as it will be: with files of
    /// the student's own in it, "its data is deleted" isn't enough, and files that are kept
    /// aren't said to go to the Trash.
    #[test]
    fn a_purge_says_where_the_files_go_before_it_asks() {
        let course = |kind: &str, state: &str, keep_files: bool| -> RemovedCourse {
            serde_json::from_value(serde_json::json!({
                "removed_id": "demo/1", "source_id": "demo", "source_kind": kind,
                "external_id": "1", "course_id": "demo/1", "code": "DEMO101",
                "name": "Demo Methods", "reason": "other", "state": state,
                "removed_at": "2026-09-01T12:00:00Z", "purge_after": null, "purged_at": null,
                "purge_in_days": null, "keep_files": keep_files, "files_pending": false,
            }))
            .unwrap()
        };
        let asks = |courses: Vec<RemovedCourse>, permanent: bool| {
            let targets = PurgeTargets {
                courses,
                deletes_backup: false,
            };
            let text = purge_preview_text(&targets, permanent);
            (text, purge_question(&targets, permanent))
        };
        let (text, question) = asks(vec![course("canvas", "pending", false)], true);
        assert!(
            text.contains("go to the Trash, with any of your own there"),
            "{text}"
        );
        assert!(text.contains("(--permanent)"), "{text}");
        assert!(question.starts_with("Delete the data of 1 "), "{question}");
        let (text, _) = asks(vec![course("canvas", "pending", true)], true);
        assert!(text.contains("in a folder ending in \"(kept)\""), "{text}");
        assert!(!text.contains("Trash"), "{text}");
        let (text, _) = asks(vec![course("folder", "pending", false)], true);
        assert_eq!(
            text,
            "DEMO101 — its local data is deleted now, and its undo ends\n"
        );

        let kept = || course("canvas", "purged", true);
        for permanent in [true, false] {
            let (text, question) = asks(vec![kept()], permanent);
            assert!(!text.contains("Trash"), "{text}");
            assert_eq!(
                question,
                "Set the downloaded files of 1 removed course(s) aside?"
            );
        }
        let (_, question) = asks(vec![kept(), course("canvas", "purged", false)], false);
        assert!(
            question.starts_with("Move the downloaded files of 1 "),
            "{question}"
        );
    }

    #[test]
    fn a_purge_says_what_became_of_files_alone() {
        let ids = || vec!["demo/1".to_string()];
        let lines = |report: PurgeReport| purge_lines(&report, false);
        assert_eq!(lines(PurgeReport::default()), ["Deleted 0 course(s)."]);
        let trashed = PurgeReport {
            moved_to_trash: ids(),
            ..PurgeReport::default()
        };
        let in_trash = "demo/1: the downloaded files are in the Trash now.";
        assert_eq!(lines(trashed.clone()), [in_trash]);
        assert_eq!(
            lines(PurgeReport {
                purged: vec!["demo/2".into()],
                ..trashed
            }),
            ["Deleted 1 course(s).", in_trash]
        );
    }
}
