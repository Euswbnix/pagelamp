//! `pagelamp courses`, `course timeline`, `course keep` and removing courses (`course remove`,
//! `removed`, `restore`, `purge`, `forget`): course weeks, phases, the Past group and removal (docs/design/v0.3-course-calendar.md §7.13). Every default and grouping comes
//! from the facade; this module only renders.

use chrono::NaiveDate;
use pagelamp_app::{
    App, ApplySkipReason, PurgeReport, RemovalPreviewItem, RemoveOptions, RestoreFailure,
    TombstoneState,
};
use pagelamp_core::model::{
    AiLabel, AiMaterialsState, CalendarOrigin, Confidence, Course, CourseGroup, CourseLifecycle,
    CoursePhase, CourseTimeline, EvidenceCode, EvidenceItem, LifecycleState, SourceKind,
    TermAnchorSource,
};
use pagelamp_core::term::session::parse_uoft_session;
use pagelamp_core::views::{AsOf, CourseSummary, Deadline};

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
        // (With a week: the student's own dates put an upcoming course in one; it is shown.)
        LifecycleState::Upcoming if timeline.current_week.is_none() => return starts(),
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

/// `pagelamp course copy-dates <from> [<to>…] [--same-session]`: the student's dates of one
/// course become the dates of other courses of its session. Without courses to copy to, it
/// lists the session's courses.
pub fn copy_dates(
    app: &App,
    from: &str,
    to: Vec<String>,
    same_session: bool,
    json: bool,
) -> anyhow::Result<()> {
    let from_course = app.course_overview(from)?.course;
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
        println!("Name the courses to copy to, or use --same-session for all of them.");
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
        println!("The dates of {from_name} are now also the dates of:");
        for id in &report.applied {
            println!("  {}", label(id));
        }
    }
    for skipped in &report.skipped {
        let why = match skipped.reason {
            ApplySkipReason::NotSameSession => "not a course of the same session",
            ApplySkipReason::FromCourse => "it is the course to copy from",
            ApplySkipReason::NoDates => "the course to copy from has no dates you set",
            ApplySkipReason::DatesNotConfirmed => {
                "the dates of the course to copy from were set in PageLamp 0.1 and never \
                 confirmed: save them with `pagelamp course term` first"
            }
            ApplySkipReason::UnknownCourse => "no such course",
        };
        println!("  Skipped {}: {why}", label(&skipped.course_id));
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

/// "in 1 day", "in 3 days"; a removal that is due already waits for the next sync.
fn when_deleted(days: u32) -> String {
    match days {
        0 => "at the next sync".to_string(),
        1 => "in 1 day".to_string(),
        days => format!("in {days} days"),
    }
}

/// What removing one course would take and keep (`course remove --dry-run`).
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
            for line in preview_lines(item, options.keep_downloaded_files) {
                println!("{line}");
            }
        }
        if let Some(backup) = &preview.backup {
            println!(
                "The pre-update backup ({} days old) is a copy of PageLamp's whole database from \
                 before that update, with these courses if they were in PageLamp then{}.",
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
                 each sync."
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
            "; downloaded files wait for the Trash"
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
    for line in purge_lines(&report, permanent) {
        println!("{line}");
    }
    Ok(())
}

fn purge_lines(report: &PurgeReport, permanent: bool) -> Vec<String> {
    let files_pending = match permanent {
        true => {
            "not all of the downloaded files could be deleted. Close any that are open, then try again."
        }
        false => {
            "the downloaded files couldn't be moved to the Trash; PageLamp tries again at each sync (--permanent deletes them for good, with any of your own in that folder)."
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
    use pagelamp_core::dates::{local_to_utc, time_zone};
    use pagelamp_core::model::{Event, EventKind};

    use super::*;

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
                };
                assert_eq!(
                    read_by(&label, &at),
                    "read by Demo · demo-1 on 2026-09-29, confirmed by you",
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
