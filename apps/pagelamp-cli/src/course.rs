//! `pagelamp courses`, `course timeline`, `course keep` and removing courses (`course remove`,
//! `removed`, `restore`, `purge`, `forget`): course weeks, phases, the Past group and removal (docs/design/v0.3-course-calendar.md §7.13). Every default and grouping comes
//! from the facade; this module only renders.

use chrono::NaiveDate;
use pagelamp_app::{App, ApplySkipReason, RemoveOptions, RestoreFailure, TombstoneState};
use pagelamp_core::model::{
    AiLabel, CalendarOrigin, Confidence, CourseGroup, CourseLifecycle, CoursePhase, CourseTimeline,
    EvidenceCode, EvidenceItem, LifecycleState, TermAnchorSource,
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
}
