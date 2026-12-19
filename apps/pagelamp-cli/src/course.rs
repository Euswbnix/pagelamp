//! `pagelamp courses`, `course timeline`, `course calendar`, `course keep` and removing courses
//! (`course remove`, `removed`, `restore`, `purge`, `forget`): course weeks, phases, calendars,
//! the Past group and removal (docs/design/v0.3-course-calendar.md §7.13). Every default and
//! grouping comes from the facade; this module only renders.

use chrono::NaiveDate;
use pagelamp_app::ai::GenEvent;
use pagelamp_app::{
    App, CourseCalendarView, ReadCalendarOptions, RemoveOptions, RestoreFailure, TombstoneState,
};
use pagelamp_core::ai::{BlockReason, MaterialSharing};
use pagelamp_core::brand::CLI_NAME;
use pagelamp_core::calendar::CourseCalendar;
use pagelamp_core::calendar::assemble::{CalendarConflict, ConflictCode, DateKind, ProposedDate};
use pagelamp_core::calendar::candidates::{CandidateLeftOut, CandidateReason};
use pagelamp_core::calendar::proof::{NotShown, NotShownCode};
use pagelamp_core::calendar::proposal::CalendarProposal;
use pagelamp_core::calendar::validate::DateEvidence;
use pagelamp_core::model::{
    AiLabel, CalendarOrigin, Confidence, CourseGroup, CourseLifecycle, CoursePhase, CourseTimeline,
    EvidenceCode, EvidenceItem, LifecycleState, TermAnchorSource,
};
use pagelamp_core::term::session::parse_uoft_session;
use pagelamp_core::views::CourseSummary;

use crate::{ai_materials, confidence, print_json};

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
            println!("  {}", line(summary));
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

/// One course line: name, week or phase, next deadline, AI policy and access.
fn line(summary: &CourseSummary) -> String {
    let course = &summary.course;
    let next = summary
        .next_deadline
        .as_ref()
        .and_then(|d| {
            d.event.when().map(|w| {
                format!(
                    "  next: {} {}",
                    d.event.title,
                    w.with_timezone(&chrono::Local).format("%b %-d")
                )
            })
        })
        .unwrap_or_default();
    format!(
        "{:<40} {:<22} ai_policy={:<21} ai_materials={:<18}{}{}{}",
        course.display_name(),
        week_label(&summary.timeline, &summary.lifecycle),
        course.ai_policy.as_str(),
        ai_materials(summary.ai_materials),
        next,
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

/// "week 4 (medium)", "reading week", "exams (after week 12)", "ended", "starts 2027-01-11"…
/// A course that is over, inactive or hasn't started has no week: its lifecycle says which.
pub fn week_label(timeline: &CourseTimeline, lifecycle: &CourseLifecycle) -> String {
    let starts = || match lifecycle.starts_on {
        Some(start) => format!("starts {start}"),
        None => "not started".to_string(),
    };
    match lifecycle.state {
        LifecycleState::Ended => return "ended".to_string(),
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
        lifecycle.state.as_str(),
        confidence(lifecycle.confidence),
        if lifecycle.suggest_removal {
            " — suggested for removal"
        } else {
            ""
        }
    );
    println!("  Dates:     {}", dates_used(timeline));
    if let Some(label) = &timeline.term.ai_label {
        println!(
            "             read by {} · {} on {}, confirmed by you",
            label.backend_label,
            label.model,
            label.created_at.format("%Y-%m-%d")
        );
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
    let end = term
        .exams_end
        .or(term.teaching.last().and_then(|s| s.last_class))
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
    format!("{} → {end} from {source}{origin}", first.first_class)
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
            lifecycle.state.as_str()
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
    },
    Dismiss(i64),
    Confirm,
}

/// `pagelamp course calendar <course> [--scan|--read|--accept N [--yes]|--dismiss N|--confirm]`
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
        CalendarAction::Accept { id, yes } => {
            let proposal = waiting_proposal(app, course, id)?;
            if !proposal.passing && !yes {
                if !json {
                    print_proposal(&proposal);
                }
                let command = format!(
                    "The outline doesn't show all of proposal #{id}. Compare its dates with the \
                     outline; if they match: `{CLI_NAME} course calendar <course> --accept {id} \
                     --yes`"
                );
                anyhow::bail!(crate::text::for_course(&command, course));
            }
            app.accept_calendar_proposal(id, None)?;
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

/// Ctrl-C stops run `id` and waits for its end, so what it used is counted. A second one ends the
/// process at once (then the run's estimate is counted).
fn stop_on_ctrl_c(app: &App, id: &str) {
    let (app, id) = (app.clone(), id.to_string());
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_err() {
            return;
        }
        let _ = app.cancel_generation(&id); // (a run that ended is fine)
        eprintln!("Stopping… Press Ctrl-C again to quit at once.");
        if tokio::signal::ctrl_c().await.is_ok() {
            std::process::exit(130);
        }
    });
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
                provenance(accepted.origin, accepted.ai_label.as_ref())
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
        provenance(proposal.origin, proposal.ai_label.as_ref()),
        phase_word(proposal.resulting_phase)
    );
    for date in &proposal.dates {
        let when = match date.end {
            Some(end) => format!("{} – {}", day(date.date), day(end)),
            None => day(date.date),
        };
        println!("  {:<11} {when}", kind_word(date.kind));
        print_quotes(&date.evidence);
    }
    for question in questions {
        println!("  {:<11} {question}", "to check");
    }
    for what in &proposal.not_shown {
        println!("  {:<11} {}", "not shown", not_shown(what));
        print_quotes(&what.evidence);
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
}

fn provenance(origin: CalendarOrigin, label: Option<&AiLabel>) -> String {
    match (origin, label) {
        (_, Some(label)) => format!(
            "read by AI · {} · {}{}",
            label.backend_label,
            label.model,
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
            Some(week) => format!("the same count: it has {days} in week {week}"),
            None => format!("the same count for {days}"),
        },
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

/// `pagelamp course remove <courses…> [--dry-run] [--now] [--keep-files] [--delete-backup]`
pub async fn remove(
    app: &App,
    courses: Vec<String>,
    dry_run: bool,
    options: RemoveOptions,
    json: bool,
) -> anyhow::Result<()> {
    if dry_run {
        let preview = app.removal_preview(courses)?;
        if json {
            return print_json(&preview);
        }
        for item in &preview.items {
            let label = item.code.as_deref().unwrap_or(&item.name);
            println!(
                "{label} — {} materials, {} deadlines",
                item.materials, item.deadlines
            );
            if item.downloaded_files > 0 {
                println!(
                    "  {} downloaded files ({} KB) go to the Trash (--keep-files keeps them)",
                    item.downloaded_files,
                    item.downloaded_bytes.div_ceil(1024)
                );
            }
            if item.own_folder_untouched {
                println!("  Your folder isn't changed; PageLamp stops reading it.");
            }
            if item.custom_settings {
                println!("  Your settings for it are kept for a restore.");
            }
            if item.cannot_sync_again {
                println!("  Canvas restricts this course: it can't be synced again.");
            }
        }
        if let Some(backup) = &preview.backup {
            println!(
                "The pre-update backup ({} days old) still holds their text{}.",
                backup.age_days,
                if backup.delete_by_default {
                    "; consider --delete-backup"
                } else {
                    ": keep it until you know the update works"
                }
            );
        }
        return Ok(());
    }
    let report = app.remove_courses(courses, options).await?;
    if json {
        return print_json(&report);
    }
    for removed in &report.removed {
        let label = removed.code.as_deref().unwrap_or(&removed.name);
        match removed.purge_in_days {
            Some(days) if !report.purged_now => println!(
                "Removed {label}. Its data is deleted in {days} days; undo with `{} course restore \"{}\"`.",
                pagelamp_core::brand::CLI_NAME,
                removed.removed_id
            ),
            _ => println!("Deleted {label}. Restoring it means syncing it again."),
        }
        if removed.files_pending {
            println!("  Its downloaded files couldn't be moved to the Trash; they are kept.");
        }
    }
    if report.backup_deleted {
        println!("The pre-update backup was deleted.");
    } else if report.backup_failed {
        println!("The pre-update backup couldn't be deleted; it is still in the data folder.");
    }
    Ok(())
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
                format!("deleted in {days} days (undo possible)")
            }
            (TombstoneState::Restoring, _) => "being restored".to_string(),
            _ => "deleted; restoring means syncing again".to_string(),
        };
        let files = if course.files_pending {
            "; downloaded files wait for the Trash"
        } else {
            ""
        };
        println!("{label} — {state}{files}  [{}]", course.removed_id);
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
        (false, Some(RestoreFailure::Offline)) => println!("Not restored: you seem to be offline."),
        (false, Some(RestoreFailure::AccessRestricted)) => {
            println!("Not restored: Canvas restricts access to this course.")
        }
        (false, Some(RestoreFailure::NotListed)) => {
            println!("Not restored: Canvas no longer lists this course.")
        }
        (false, _) => println!("Not restored: the sync didn't bring it back."),
    }
    Ok(())
}

/// `pagelamp course purge [<removed ids…>] [--permanent]`
pub async fn purge(
    app: &App,
    removed_ids: Vec<String>,
    permanent: bool,
    json: bool,
) -> anyhow::Result<()> {
    let ids = (!removed_ids.is_empty()).then_some(removed_ids);
    let report = app.purge_removed_courses(ids, permanent).await?;
    if json {
        return print_json(&report);
    }
    println!("Deleted {} course(s).", report.purged.len());
    if !report.files_pending.is_empty() {
        println!(
            "{} course(s)' downloaded files couldn't be moved to the Trash and are kept (--permanent deletes them).",
            report.files_pending.len()
        );
    }
    if report.backup_deleted {
        println!("The pre-update backup was deleted.");
    } else if report.backup_failed {
        println!("The pre-update backup couldn't be deleted; it is still in the data folder.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use pagelamp_core::calendar::assemble::{
        AlternativeDate, CalendarConflict, ConflictCode, DateKind,
    };
    use pagelamp_core::calendar::proof::{NotShown, NotShownCode};
    use pagelamp_core::term::CalendarOrigin;

    use super::{not_shown, provenance, questions};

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
}
