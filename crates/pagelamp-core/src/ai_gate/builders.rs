//! The context builders (design §4.2): the only code that reads course data for a prompt.
//!
//! - Course state is read in the same read transaction as the text (`in_read_transaction`),
//!   never cached: a policy change between two runs is always honoured.
//! - Text comes only from `chunks` of courses that are `readable` at that moment;
//!   `withheld_by_policy` and `turned_off` courses give structure only, hidden courses nothing.
//! - Question (b): a course gives text to a cloud model only once it is answered `allowed`
//!   (`clearance.rs`; a model on this computer gets it whatever the answer). Structure is not
//!   material text and is unaffected.
//! - The reasons come in the order the student can do something about them: the course's own
//!   state, then what there is to send, then question (b). Nobody is asked about a course that
//!   has nothing to send.
//! - Structure = titles, kinds, dates, week numbers, deadlines (rule 8). Titles are course
//!   content too, so structure is wrapped as data like material text.
//! - Left out of an explanation by default (listed in the summary): materials that look like
//!   assessments (rule 4), external links, materials without text, and whatever doesn't fit
//!   the budget (each material gets a fair share).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::iter;

use chrono::{Datelike, Duration, NaiveDate, Timelike, Weekday};

use super::clearance::{Cleared, course_block};
use super::{
    Block, CitationTarget, ContextCourse, ContextManifest, GatedContext, LeftOutMaterial,
    LeftOutReason, ManifestEntry,
};
use crate::ai::{BlockReason, Destination, MaterialSharing};
use crate::calendar::candidates::{
    CandidateLeftOut, CandidateSignals, ChunkSelection, candidates_in, dated_parts, select_chunks,
};
use crate::calendar::reading::class_day;
use crate::calendar_entry::{deadline_kind, is_all_day};
use crate::dates::{course_date, monday_of, week_one_monday};
use crate::graded;
use crate::lifecycle::{LifecycleState, is_active};
use crate::model::{
    AiMaterialsState, Chunk, Confidence, Course, CoursePhase, CourseTimeline, EventKind, Material,
    MaterialKind, Module, TextStatus, entry_names_course,
};
use crate::planner::{MAX_HORIZON_DAYS, PlanDeadline, minutes_per_day};
use crate::store::Store;
use crate::term::phase::{EXAM_PERIOD_DAYS, makes_break_week, open_term_may_end, teaching_week_on};
use crate::term::{BreakKind, DateSpan, ResolvedTerm, TermAnchorSource, TermResolution};
use crate::views::{
    self, AsOf, CourseData, MaterialView, PlanProgress, SessionLends, plan_progress,
};

/// English words that mark a title as an assessment (whole words, any case) [tunable; open item];
/// `graded` has the ones of other languages.
const ASSESSMENT_WORDS: [&str; 11] = [
    "assignment",
    "homework",
    "hw",
    "problem set",
    "pset",
    "quiz",
    "exam",
    "midterm",
    "mid term",
    "test",
    "lab report",
];

/// Words that make an assessment-looking title study material after all ("Midterm review",
/// "Practice quiz solutions", "Exam preparation notes").
const STUDY_WORDS: [&str; 8] = [
    "review",
    "practice",
    "solution",
    "solutions",
    "notes",
    "lecture",
    "slides",
    "preparation",
];

/// How much course text a context may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextBudget {
    /// Bytes of material text (UTF-8), shared fairly among the materials. Bytes, not letters, on
    /// purpose: what is limited is tokens, and a text of a language whose letters take three
    /// bytes (Chinese) has about as many tokens to a byte as an English one, so the same number
    /// of letters would cost about three times as much.
    pub max_chars: usize,
}

/// Why no context was built.
#[derive(Debug, thiserror::Error)]
pub enum GateError {
    /// The course's state (or the request) doesn't allow it; nothing to send.
    #[error("blocked: {}", .0.as_str())]
    Blocked(BlockReason),
    #[error(transparent)]
    Store(#[from] crate::Error),
}

/// How many days after the one it is written on a weekly note covers.
const NOTE_DAYS: u32 = 7;
/// A plan and a note also say which break ended in so many days before today.
const JUST_ENDED_DAYS: i64 = 7;

/// The days a weekly note covers, whatever weekday it is written on: that day and the 7 after it.
/// On a Monday that is the week and the next Monday, on a Saturday or Sunday the whole coming
/// week.
pub fn note_days(today: NaiveDate) -> DateSpan {
    DateSpan {
        start: today,
        end: today + Duration::days(i64::from(NOTE_DAYS)),
    }
}

/// The days ahead a context speaks of, as whole days of the student's.
#[derive(Clone, Copy)]
struct Ahead {
    /// The last day the note or the plan covers. The term's dates (a break, the last class, the
    /// end of exams) are told up to it.
    last: NaiveDate,
    /// The last day whose deadlines are listed. A plan's is the day after `last`: an exam that
    /// morning has to be prepared for in the plan, though nothing can be planned on its day.
    deadlines_to: NaiveDate,
}

impl Ahead {
    fn of_note(at: AsOf) -> Ahead {
        let last = note_days(at.today).end;
        Ahead {
            last,
            deadlines_to: last,
        }
    }

    fn of_plan(scope: &PlanScope, at: AsOf) -> Ahead {
        let last = scope.last_day(at);
        Ahead {
            last,
            deadlines_to: last + Duration::days(1),
        }
    }
}

/// Which courses a study plan covers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanScope {
    /// Course ids or codes; empty: every visible, active course (lifecycle `is_active`,
    /// calendar design §8.1).
    pub courses: Vec<String>,
    /// Days ahead the plan covers (deadlines in this window are listed).
    pub horizon_days: u32,
    /// The student's study hours a week (0: not said) and the weekdays without study: what the
    /// scheduler puts the tasks into, so the model is told.
    pub hours_per_week: u32,
    pub days_off: Vec<Weekday>,
    /// The model runs on this computer, where a long prompt is slow and a window often small.
    pub small_window: bool,
}

/// The most tasks a plan's prompt asks for, and for a long plan or one of many courses. An answer
/// has a limit, and one that is cut off is lost: the limit follows this number.
pub(super) const PLAN_TASKS: u32 = 20;
const LONG_PLAN_TASKS: u32 = 40;

/// The most tasks to ask for in a plan of so many `courses`. A small window has no room for more
/// than the fewest.
fn most_tasks(scope: &PlanScope, courses: usize) -> u32 {
    let long = scope.horizon_days > 14 || courses > 3;
    if long && !scope.small_window {
        LONG_PLAN_TASKS
    } else {
        PLAN_TASKS
    }
}

impl PlanScope {
    /// How many days the plan covers, today included.
    fn days(&self) -> u32 {
        self.horizon_days.clamp(1, MAX_HORIZON_DAYS)
    }

    fn last_day(&self, at: AsOf) -> NaiveDate {
        at.today + Duration::days(i64::from(self.days()) - 1)
    }
}

/// "Friday, 2026-12-18".
fn named_day(day: NaiveDate) -> String {
    format!("{}, {day}", day_name(day.weekday()))
}

fn day_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Monday",
        Weekday::Tue => "Tuesday",
        Weekday::Wed => "Wednesday",
        Weekday::Thu => "Thursday",
        Weekday::Fri => "Friday",
        Weekday::Sat => "Saturday",
        Weekday::Sun => "Sunday",
    }
}

/// What a model can't know and a plan depends on: which day it is, the days the plan covers, how
/// much time there is on them, and how many tasks its answer has room for.
fn plan_facts(scope: &PlanScope, most_tasks: u32, at: AsOf) -> String {
    let mut facts = format!(
        "Today: {}\nThe plan: today to {} ({} days)",
        named_day(at.today),
        named_day(scope.last_day(at)),
        scope.days()
    );
    if scope.hours_per_week > 0 {
        let _ = write!(
            facts,
            "\nStudy time: {} hours a week, at most {} minutes on a study day",
            scope.hours_per_week,
            minutes_per_day(scope.hours_per_week, &scope.days_off)
        );
    }
    let mut off = scope.days_off.clone();
    off.sort_by_key(Weekday::num_days_from_monday);
    off.dedup();
    let off: Vec<&str> = off.into_iter().map(day_name).collect();
    let _ = write!(
        facts,
        "\nDays off: {}",
        if off.is_empty() {
            "none".to_string()
        } else {
            off.join(", ")
        }
    );
    let _ = write!(facts, "\nTasks: at most {most_tasks} in all");
    facts
}

/// Which day it is, the days the note covers (`note_days`) and each one's name, so that the model
/// has none to work out.
fn note_facts(at: AsOf) -> String {
    let covered = note_days(at.today);
    let next: Vec<String> = covered
        .start
        .iter_days()
        .skip(1)
        .take_while(|day| *day <= covered.end)
        .map(named_day)
        .collect();
    format!(
        "Today: {}\nThe note covers: {} to {}\nThe next days: {}",
        named_day(at.today),
        named_day(covered.start),
        named_day(covered.end),
        next.join("; ")
    )
}

/// Structure only, for a study plan: the courses in scope with their week, where they are in
/// their term, this and next week's materials (titles and ids), the deadlines to the end of the
/// day after the plan's last one, also those no course is linked to, and, where there is a test to
/// review for, the titles of its earlier weeks. Hidden and removed courses are left out.
pub fn plan_context(store: &Store, scope: &PlanScope, at: AsOf) -> Result<GatedContext, GateError> {
    store
        .in_read_transaction(|store| {
            let courses = if scope.courses.is_empty() {
                views::list_courses(store, false, at)?
                    .into_iter()
                    .filter(|summary| is_active(&summary.lifecycle, at.today))
                    .map(|summary| summary.course)
                    .collect()
            } else {
                scoped_courses(store, &scope.courses)?
            };
            let lends = SessionLends::load(store, at, false, None)?;
            let ahead = Ahead::of_plan(scope, at);
            let mut context = GatedContext::empty();
            let mut described = Vec::new();
            let mut new_weeks = Vec::new();
            for course in &courses {
                let (text, timeline) =
                    course_structure(store, course, at, &lends, ahead, &mut context)?;
                let weeks = weeks_without_materials(
                    store, course, at, &lends, &timeline, ahead.last, &context,
                )?;
                new_weeks.push((course.id.as_str(), weeks));
                // (The ones the text lists: a test the model isn't told of is none to plan for.)
                let coming = deadlines_ahead(store, Some(course), ahead, at)?;
                let (tests, due): (Vec<_>, Vec<_>) = coming
                    .iter()
                    .filter_map(|deadline| {
                        let event = &deadline.event;
                        let is_test = matches!(event.kind, EventKind::QuizDue | EventKind::Exam);
                        Some((is_test, at.local_date(event.when()?)))
                    })
                    .partition(|(is_test, _)| *is_test);
                let earlier =
                    earlier_weeks(store, course, at, &lends, !tests.is_empty(), &context)?;
                described.push((text, earlier));
                context.deadlines.extend(to_plan_for(&coming, ahead, at));
                let of_course = |(_, day)| (course.id.clone(), day);
                context.tests.extend(tests.into_iter().map(of_course));
                context.due.extend(due.into_iter().map(of_course));
            }
            // What the plan has room for, shared evenly among the courses with a test.
            let half = if scope.small_window { 2 } else { 1 };
            let wanted: Vec<usize> = described
                .iter()
                .map(|(_, earlier)| earlier.titles().min(EARLIER_TITLES / half))
                .collect();
            let shares = fair_shares(&wanted, EARLIER_TITLES_IN_ALL / half);
            for ((mut text, earlier), share) in described.into_iter().zip(shares) {
                list_earlier_weeks(&mut text, earlier, share, &mut context);
                context.blocks.push(Block::Structure(text));
            }
            let unlinked = unlinked_deadlines(store, ahead, at)?;
            if let [(course, NewWeeks::Named(weeks))] = &new_weeks[..]
                && let Some(first) = weeks.first()
                && unlinked.is_empty()
            {
                context.new_materials_of = Some((course.to_string(), first.begins));
            }
            context.deadlines.extend(to_plan_for(&unlinked, ahead, at));
            let unlinked = list_unlinked(&unlinked, ahead, at);
            context.blocks.extend(unlinked.map(Block::Structure));
            context.most_tasks = most_tasks(scope, courses.len());
            let mut facts = plan_facts(scope, context.most_tasks, at);
            name_new_weeks(&mut facts, &new_weeks);
            context.state_first(facts);
            Ok(context)
        })
        .map_err(GateError::from)
}

/// Structure and study-plan progress, for the weekly note, on the days it covers (`note_days`):
/// every visible, active course (lifecycle `is_active`) with its week, the one that begins next,
/// lifecycle and phase, its materials' titles and its deadlines on those days; every other visible
/// course with deadlines on them, with those deadlines only (a course wrongly judged finished
/// still counts); the deadlines no course is linked to; the plan's progress in the last 7 days and
/// today's plan items, where there are any. Hidden and removed courses are left out. A break
/// appears as its kind and days, never its label. Empty (`is_empty`) when there is nothing to
/// write about.
pub fn note_context(store: &Store, at: AsOf) -> Result<GatedContext, GateError> {
    store
        .in_read_transaction(|store| {
            let lends = SessionLends::load(store, at, false, None)?;
            let ahead = Ahead::of_note(at);
            let mut context = GatedContext::empty();
            for summary in views::list_courses(store, false, at)? {
                if !is_active(&summary.lifecycle, at.today) {
                    let deadlines = deadlines_ahead(store, Some(&summary.course), ahead, at)?;
                    if deadlines.is_empty() {
                        continue;
                    }
                    context.summary.courses.push(ContextCourse {
                        course_id: summary.course.id.clone(),
                        state: summary.course.ai_materials(),
                        text_included: false,
                    });
                    // (A missing folder doesn't mean that the course is over.)
                    let state = if summary.course.folder_not_found() {
                        "unknown, its folder can't be found right now (its deadlines only)"
                            .to_string()
                    } else {
                        let state = summary.lifecycle.state.as_str();
                        format!("{state} (not active: its deadlines only)")
                    };
                    let mut text = format!(
                        "Course: {} [course_id: {}]\nLifecycle: {state}\n",
                        one_line(&summary.course.display_name()),
                        summary.course.id,
                    );
                    list_deadlines(&mut text, &deadlines, ahead, at);
                    context.blocks.push(Block::Structure(text));
                    continue;
                }
                let (mut text, timeline) =
                    course_structure(store, &summary.course, at, &lends, ahead, &mut context)?;
                if let Some((week, monday)) = next_teaching_week(&timeline, at.today) {
                    let _ = writeln!(text, "Week {week}: from {}", named_day(monday));
                }
                let _ = writeln!(text, "Lifecycle: {}", summary.lifecycle.state.as_str());
                context.blocks.push(Block::Structure(text));
            }
            let unlinked = unlinked_deadlines(store, ahead, at)?;
            let unlinked = list_unlinked(&unlinked, ahead, at);
            context.blocks.extend(unlinked.map(Block::Structure));
            // Hidden courses' items too: a hidden course is never sent.
            if let Some(plan) = store.latest_visible_study_plan()? {
                let items = &plan.plan.items;
                let today: Vec<_> = items.iter().filter(|i| i.date == at.today).collect();
                let progress = plan_progress(store, at)?;
                let mut text = progress.map(progress_line).unwrap_or_default();
                if !today.is_empty() {
                    text.push_str("Study plan for today:\n");
                }
                for item in &today {
                    let done = if item.done { " (done)" } else { "" };
                    let _ = writeln!(text, "- {}{done}", one_line(&item.title));
                }
                if !text.is_empty() {
                    context.blocks.push(Block::Structure(text));
                }
                context.planned = store.plan_item_course_ids(&today)?;
                let described = &context.summary.courses;
                context
                    .planned
                    .retain(|id| described.iter().all(|course| course.course_id != *id));
            }
            context.state_first(note_facts(at));
            Ok(context)
        })
        .map_err(GateError::from)
}

/// How much of the plans was done in the last 7 days, with the day the count begins when the first
/// plan is younger than that.
fn progress_line(progress: PlanProgress) -> String {
    let span = match progress.since {
        Some(day) => format!("since {}:", named_day(day)),
        None => "last 7 days".to_string(),
    };
    let PlanProgress { planned, done, .. } = progress;
    format!("Study plan progress: {span} {done} of {planned} items done.\n")
}

/// A later week of classes of which the model gets no materials.
struct NewWeek {
    /// `None` where the dates and the course's modules or materials may count differently.
    number: Option<u32>,
    /// Its Monday; of the first week the first class.
    begins: NaiveDate,
}

/// The later weeks of a course on a plan's days that a task for new materials could be for.
enum NewWeeks {
    Named(Vec<NewWeek>),
    /// There are such weeks, but the course has no materials for any week, also none that the model
    /// isn't given: nothing says that they come week by week.
    NoWeekHas,
}

/// The weeks of classes that begin after today, up to `last`, of which no material is listed for the
/// model. A break's week is none of them, also where it has a number, nor is one that may be in the
/// exams. In classes they are named without their numbers where those are in doubt; before the first
/// class and in a break none is then.
fn weeks_without_materials(
    store: &Store,
    course: &Course,
    at: AsOf,
    lends: &SessionLends,
    timeline: &CourseTimeline,
    last: NaiveDate,
    context: &GatedContext,
) -> crate::Result<NewWeeks> {
    let term = &timeline.term;
    let current = timeline.current_week;
    let by_dates = |day: NaiveDate| teaching_week_on(term, day);
    let this_monday = monday_of(at.today);
    let after = |monday: NaiveDate| monday + Duration::days(7);
    let is_known = term.anchor_confidence != Confidence::Low;
    let mondays = || iter::successors(Some(after(this_monday)), |monday| Some(after(*monday)));
    let in_classes = timeline.phase == CoursePhase::Teaching;
    let fits = match timeline.phase {
        CoursePhase::Teaching => {
            // Next week's module may open on the Friday, the Saturday or the Sunday before.
            let ends = at.today >= this_monday + Duration::days(4);
            let has_next_open =
                ends && current.is_some() && by_dates(after(this_monday)) == current;
            by_dates(at.today) == current || has_next_open
        }
        CoursePhase::NotStarted | CoursePhase::Break => true,
        _ => return Ok(NewWeeks::Named(Vec::new())),
    };
    // The end of a term that nobody gave as the last class has the exams in it.
    let end = term.teaching.last().and_then(|half| half.last_class);
    let classes_to = end.map(|end| match is_stated_last_class(timeline, end) {
        true => end,
        false => end - Duration::days(EXAM_PERIOD_DAYS),
    });
    // So may the last weeks that are counted where nobody gave an end.
    let may_have_exams = |monday: NaiveDate| {
        let mut weeks = (0..=EXAM_PERIOD_DAYS / 7).map(|n| monday + Duration::days(7 * n));
        classes_to.is_some_and(|end| monday > end) || weeks.any(|day| open_term_may_end(term, day))
    };
    let begins = |monday: NaiveDate| {
        let mut firsts = term.teaching.iter().map(|half| half.first_class);
        let first = firsts.find(|first| week_one_monday(*first) == monday);
        first.map_or(monday, |first| first.max(monday))
    };
    let data = CourseData::load(store, course)?;
    let (resolved, ..) = data.state(course, at, lends.for_course(course).as_ref(), true);
    let listed = &context.manifest.materials;
    let listed: HashSet<&str> = listed.iter().map(|m| m.material_id.as_str()).collect();
    let listed = data.materials.iter().filter(|m| listed.contains(&*m.id));
    let listed: BTreeSet<i64> = listed
        .filter_map(|m| data.week_of(&resolved, m).map(i64::from))
        .collect();
    // Where the two count differently, the course's next week is the one after its current.
    let ahead = match fits {
        true => Some(0),
        false => mondays()
            .take_while(|monday| *monday <= last)
            .find_map(by_dates)
            .zip(current)
            .map(|(next, current)| i64::from(current) + 1 - i64::from(next)),
    };
    let is_listed = |dated: u32| ahead.is_some_and(|by| listed.contains(&(i64::from(dated) + by)));
    let is_break = |monday: NaiveDate| {
        let mut breaks = term.breaks.iter();
        breaks.any(|b| makes_break_week(&b.span, monday))
    };
    let weeks: Vec<NewWeek> = mondays()
        .take_while(|monday| *monday <= last && !may_have_exams(*monday))
        .filter(|monday| !is_break(*monday))
        .filter_map(|monday| Some((by_dates(monday)?, begins(monday))))
        .filter(|(dated, begins)| *begins <= last && !is_listed(*dated))
        .map(|(dated, begins)| NewWeek {
            number: (fits && is_known).then_some(dated),
            begins,
        })
        .collect();
    let has_a_week = |material| data.week_of(&resolved, material).is_some();
    if !weeks.is_empty() && !data.materials.iter().any(has_a_week) {
        return Ok(NewWeeks::NoWeekHas);
    }
    Ok(NewWeeks::Named(match in_classes || is_known {
        true => weeks,
        false => Vec::new(),
    }))
}

/// The last of a plan's facts: what the model can't count for itself.
fn name_new_weeks(facts: &mut String, courses: &[(&str, NewWeeks)]) {
    facts.push_str("\nLater weeks of classes in the plan with no materials listed:");
    for (course_id, weeks) in courses {
        let weeks = match weeks {
            NewWeeks::NoWeekHas => "no week has materials listed".to_string(),
            NewWeeks::Named(weeks) if weeks.is_empty() => "none".to_string(),
            NewWeeks::Named(weeks) => {
                let named = weeks.iter().map(|week| {
                    let from = named_day(week.begins);
                    match week.number {
                        Some(number) => format!("week {number} (from {from})"),
                        None => format!("the week from {from}"),
                    }
                });
                named.collect::<Vec<_>>().join(", ")
            }
        };
        // (A folder's course has its name in the id. The model may copy it from here: but for a
        // line of its own, it is the structure's.)
        let breaks_a_line = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
        let course_id = course_id.replace(breaks_a_line, " ");
        let _ = write!(facts, "\n- [course_id: {course_id}] {weeks}");
    }
}

/// The teaching week that begins next Monday, with that day, of a course that is in classes or
/// starts then and whose dates are known well enough: a note of a Saturday is about that week, and
/// "Current week" isn't. `None` when it is a break's and has no number, and where the dates can't
/// tell: they put today in another week than the course's modules do, or the course has no last
/// class and may be over by then.
fn next_teaching_week(timeline: &CourseTimeline, today: NaiveDate) -> Option<(u32, NaiveDate)> {
    let term = &timeline.term;
    let dates_tell = match timeline.phase {
        CoursePhase::NotStarted => true,
        CoursePhase::Teaching => teaching_week_on(term, today) == timeline.current_week,
        _ => false,
    };
    let monday = monday_of(today) + Duration::days(7);
    if !dates_tell || term.anchor_confidence == Confidence::Low || open_term_may_end(term, monday) {
        return None;
    }
    Some((teaching_week_on(term, monday)?, monday))
}

/// Whether somebody stated `day` as the last day of classes: the course, its calendar, the school's
/// or the student. A term's end is the school's, with the exams in it; an end that was replaced by
/// the session's, or that a start of the student's borrowed, is nobody's.
fn is_stated_last_class(timeline: &CourseTimeline, day: NaiveDate) -> bool {
    let term = &timeline.term;
    if timeline.phase_confidence == Confidence::Low {
        return false;
    }
    if term.student_end == Some(day) {
        return true;
    }
    match term.anchor {
        TermAnchorSource::LmsTerm => false,
        // The school's calendar lends the end of exams with the last class.
        TermAnchorSource::StudentConfirmed => term.own_calendar || term.exams_end.is_some(),
        _ => true,
    }
}

/// Material text of one course week, for an explanation: blocked unless the course is visible
/// and `readable`, has readable materials that week (`week`: default the current week), and its
/// text may go to `destination` (question (b)).
pub fn week_context(
    store: &Store,
    course: &str,
    week: Option<u32>,
    at: AsOf,
    destination: Destination,
    budget: ContextBudget,
) -> Result<GatedContext, GateError> {
    week_context_including(store, course, week, at, destination, budget, &[])
}

/// `week_context` with the materials in `include` sent although they look like assessments
/// (the left-out list's "include"). Materials without text and external links stay out.
pub fn week_context_including(
    store: &Store,
    course: &str,
    week: Option<u32>,
    at: AsOf,
    destination: Destination,
    budget: ContextBudget,
    include: &[String],
) -> Result<GatedContext, GateError> {
    let result = store.in_read_transaction(|store| {
        let course = store.resolve_course_with(course, true)?;
        if let Some(reason) = course_block(&course) {
            return Ok(Err(reason));
        }
        let listed = views::week_materials(store, &course.id, week, true, at)?;
        let mut context = GatedContext::empty();
        let mut candidates = Vec::new();
        for view in &listed.materials {
            // "Include" lifts only an includable reason: `left_out` decides every other reason
            // (no readable text first) before it.
            let reason = left_out(store, view)?
                .filter(|reason| !(reason.includable() && include.contains(&view.id)));
            if let Some(reason) = reason {
                context
                    .summary
                    .left_out
                    .push(LeftOutMaterial::new(&view.id, &view.title, reason));
                continue;
            }
            let chunks = store.get_chunks(&view.id, 0, None)?;
            let hash = store.get_material(&view.id)?.and_then(|m| m.content_hash);
            candidates.push((view, hash, chunks));
        }
        let sizes: Vec<usize> = candidates
            .iter()
            .map(|(_, _, chunks)| chunks.iter().map(|c| c.text.len()).sum())
            .collect();
        let shares = fair_shares(&sizes, budget.max_chars);

        // The whole chunks from the start that fit a material's share.
        let chosen: Vec<&[Chunk]> = candidates
            .iter()
            .zip(shares)
            .map(|((_, _, chunks), share)| {
                let mut used = 0;
                let fitting = chunks.iter().take_while(|chunk| {
                    used += chunk.text.len();
                    used <= share
                });
                &chunks[..fitting.count()]
            })
            .collect();
        if chosen.iter().all(|chunks| chunks.is_empty()) {
            return Ok(Err(BlockReason::NoReadableMaterials));
        }
        let cleared = match Cleared::text_of(&course, destination) {
            Ok(cleared) => cleared,
            Err(reason) => return Ok(Err(reason)),
        };

        let mut header = format!("Course: {}\n", one_line(&course.display_name()));
        match listed.week {
            Some(n) => {
                let _ = write!(header, "Week: {n}");
            }
            None => header.push_str("Week: unknown (recent materials)"),
        }
        context.blocks.push(Block::Structure(header));
        let mut cut = String::new();
        for ((view, hash, chunks), chosen) in candidates.iter().zip(chosen) {
            if chosen.is_empty() {
                context.summary.left_out.push(LeftOutMaterial::new(
                    &view.id,
                    &view.title,
                    LeftOutReason::OverBudget,
                ));
                continue;
            }
            push_chunks(
                &mut context,
                cleared,
                &view.id,
                &view.title,
                view.url.as_deref(),
                hash.clone(),
                chosen.iter(),
            );
            context.summary.materials_included += 1;
            if chosen.len() < chunks.len() {
                context.summary.materials_trimmed += 1;
                let _ = write!(cut, "\n- {}", one_line(&view.title));
            }
        }
        // Text that stops in the middle of a thought isn't all the course says about it.
        if !cut.is_empty() {
            context.blocks.push(Block::Structure(format!(
                "Only the first part of these materials is given, the rest was too long:{cut}"
            )));
        }
        context.summary.courses.push(ContextCourse {
            course_id: course.id.clone(),
            state: AiMaterialsState::Readable,
            text_included: true,
        });
        Ok(Ok(context))
    })?;
    result.map_err(GateError::Blocked)
}

/// Whether an explanation of a course week is out of date (design §5.2): a material it was
/// written from changed (`content_hash`) or is gone, or the week now lists (`listed`: the ids of
/// its materials now, `views::week_materials`) a material it didn't consider (`considered`: the
/// ids it included or left out). The caller reads `listed` once per week, in the same read
/// transaction.
pub fn week_changed(
    store: &Store,
    manifest: &ContextManifest,
    considered: &[String],
    listed: &[String],
) -> crate::Result<bool> {
    for entry in &manifest.materials {
        let now = store.get_material(&entry.material_id)?;
        if now.is_none_or(|material| material.content_hash != entry.content_hash) {
            return Ok(true);
        }
    }
    Ok(listed.iter().any(|id| !considered.contains(id)))
}

impl GatedContext {
    /// How many citation handles the context has so far.
    fn handles(&self) -> usize {
        self.blocks
            .iter()
            .filter(|block| matches!(block, Block::Material { .. }))
            .count()
    }

    /// Put `facts` before everything else. A context without course data stays empty
    /// (`is_empty`: there is nothing to write about).
    fn state_first(&mut self, facts: String) {
        if !self.is_empty() {
            self.blocks.insert(0, Block::Facts(facts));
        }
    }
}

/// The visible courses among `wanted` (ids or codes; empty: all visible), in list order.
fn scoped_courses(store: &Store, wanted: &[String]) -> crate::Result<Vec<Course>> {
    if wanted.is_empty() {
        return store.list_courses(false);
    }
    let mut courses = Vec::new();
    for query in wanted {
        let course = store.resolve_course_with(query, true)?;
        if !course.hidden && !courses.iter().any(|c: &Course| c.id == course.id) {
            courses.push(course);
        }
    }
    Ok(courses)
}

/// The structure block of one course, and the timeline it was written from: its state, week, this
/// and next week's materials, the phase of its term and the deadlines `ahead`. Adds the course to
/// the summary and its listed materials to the manifest (ids only).
fn course_structure(
    store: &Store,
    course: &Course,
    at: AsOf,
    lends: &SessionLends,
    ahead: Ahead,
    context: &mut GatedContext,
) -> crate::Result<(String, CourseTimeline)> {
    let state = course.ai_materials();
    context.summary.courses.push(ContextCourse {
        course_id: course.id.clone(),
        state,
        text_included: false,
    });
    // What the course's settings let AI read, never sent here (structure only): until question
    // (b) is answered "allowed", a course keeps its materials on this computer (`text_block`).
    let mut text = format!(
        "Course: {} [course_id: {}]\nAI may read its materials: {}\n",
        one_line(&course.display_name()),
        course.id,
        match (state, course.material_sharing) {
            (AiMaterialsState::Readable, MaterialSharing::NotAllowed) => {
                "on this computer only (the student said they may not be shared with an AI service)"
            }
            (AiMaterialsState::Readable, MaterialSharing::NotSure) => {
                "on this computer only (the student isn't sure they may be shared with an AI service)"
            }
            (AiMaterialsState::Readable, MaterialSharing::Unanswered) => {
                "on this computer only (the student hasn't said whether they may be shared with an \
                 AI service)"
            }
            (AiMaterialsState::Readable, MaterialSharing::Allowed) => "yes",
            (AiMaterialsState::TurnedOff, _) => "no (turned off in PageLamp)",
            (AiMaterialsState::WithheldByPolicy, _) => "no (the course does not allow AI use)",
        }
    );
    let this_week = views::week_materials_with(store, &course.id, None, true, at, Some(lends))?;
    match this_week.week {
        Some(n) => {
            let _ = writeln!(text, "Current week: {n}");
            list_materials(
                &mut text,
                &format!("Week {n} materials"),
                &this_week.materials,
                context,
            );
            let next =
                views::week_materials_with(store, &course.id, Some(n + 1), true, at, Some(lends))?;
            list_materials(
                &mut text,
                &format!("Week {} materials", n + 1),
                &next.materials,
                context,
            );
        }
        None => {
            text.push_str("Current week: unknown\n");
            list_materials(&mut text, "Recent materials", &this_week.materials, context);
        }
    }
    list_phase(&mut text, &this_week.timeline, at.today, ahead.last);
    let deadlines = deadlines_ahead(store, Some(course), ahead, at)?;
    list_deadlines(&mut text, &deadlines, ahead, at);
    Ok((text, this_week.timeline))
}

/// Where a course is in its term and, when its dates are known well enough, the breaks, the last
/// class and the end of exams on the days from `today` to `last`; also a break that ended just
/// before. Kinds and days only: a break's label is material text (rule 8).
fn list_phase(text: &mut String, timeline: &CourseTimeline, today: NaiveDate, last: NaiveDate) {
    let _ = write!(text, "Phase: {}", timeline.phase.as_str());
    if let Some(kind) = timeline.current_break_kind {
        let _ = write!(text, " ({})", kind.as_str());
    }
    if let Some(week) = timeline.last_teaching_week {
        let _ = write!(text, " (after week {week})");
    }
    text.push('\n');
    let term = &timeline.term;
    if term.anchor_confidence == Confidence::Low {
        return;
    }
    for (kind, span) in breaks_of(term) {
        let kind = kind.as_str();
        let end = named_day(span.end);
        if span.end < today {
            if span.end >= today - Duration::days(JUST_ENDED_DAYS) {
                let _ = writeln!(text, "Break: {kind}, until {end}");
            }
        } else if span.start == span.end && span.start <= last {
            let _ = writeln!(text, "Break: {kind}, {end}");
        } else if span.start <= last {
            let _ = writeln!(text, "Break: {kind}, {} to {end}", named_day(span.start));
        }
    }
    let ahead = DateSpan {
        start: today,
        end: last,
    };
    let last_classes = term.teaching.iter().filter_map(|part| part.last_class);
    for day in last_classes {
        if ahead.contains(day) && is_stated_last_class(timeline, day) {
            let _ = writeln!(text, "Last class: {}", named_day(day));
        }
    }
    if let Some(day) = term.exams_end.filter(|day| ahead.contains(*day)) {
        let _ = writeln!(text, "Exams until: {}", named_day(day));
    }
}

/// The breaks of a term in order. The weeks between the two parts of a full-year course are one
/// too, as in its phase (`phase_on`), in place of any the calendar has inside them: without it,
/// the first part's last class would pass for the course's.
fn breaks_of(term: &TermResolution) -> Vec<(BreakKind, DateSpan)> {
    let between: Vec<DateSpan> = term
        .teaching
        .windows(2)
        .filter_map(|parts| {
            let start = parts[0].last_class? + Duration::days(1);
            let end = week_one_monday(parts[1].first_class) - Duration::days(1);
            (start <= end).then_some(DateSpan { start, end })
        })
        .collect();
    let inside = |span: &DateSpan| {
        let mut between = between.iter();
        between.any(|b| b.contains(span.start) && b.contains(span.end))
    };
    let mut breaks: Vec<(BreakKind, DateSpan)> = term
        .breaks
        .iter()
        .map(|b| (b.kind, b.span))
        .filter(|(_, span)| !inside(span))
        .collect();
    breaks.extend(between.iter().map(|span| (BreakKind::WinterBreak, *span)));
    breaks.sort_by_key(|(_, span)| span.start);
    breaks
}

/// Most titles of earlier weeks in a study plan's context, of one course and of all of them
/// [tunable]. A model on this computer gets half (`PlanScope::small_window`).
const EARLIER_TITLES: usize = 40;
const EARLIER_TITLES_IN_ALL: usize = 160;

/// A course's earlier weeks.
#[derive(Default)]
struct EarlierWeeks {
    /// With their materials, the newest first, then those of no week.
    weeks: Vec<(Option<u32>, Vec<MaterialView>)>,
    /// Without dates, which weeks were taught isn't known, and these are all the course has.
    maybe_later: bool,
}

impl EarlierWeeks {
    fn titles(&self) -> usize {
        self.weeks.iter().map(|(_, all)| all.len()).sum()
    }
}

/// What a course had before this week and isn't in `context` yet, for a study plan with a quiz or
/// an exam to review for (`for_a_test`) or in the course's exam period: without it a plan for the
/// finals knows the last two weeks' materials or, two weeks after the last class, none. (Where the
/// week numbers start again in a second half, as everywhere, weeks of one number are one week: the
/// first half's weeks numbered from this week on count as still to come, until the exam period.)
fn earlier_weeks(
    store: &Store,
    course: &Course,
    at: AsOf,
    lends: &SessionLends,
    for_a_test: bool,
    context: &GatedContext,
) -> crate::Result<EarlierWeeks> {
    let data = CourseData::load(store, course)?;
    let lend = lends.for_course(course);
    let (resolved, timeline, lifecycle) = data.state(course, at, lend.as_ref(), true);
    let begins_later = timeline.default_week.is_none()
        && (timeline.phase == CoursePhase::NotStarted
            || lifecycle.state == LifecycleState::Upcoming);
    if begins_later || !(for_a_test || timeline.phase == CoursePhase::ExamPeriod) {
        return Ok(EarlierWeeks::default());
    }
    let listed = &context.manifest.materials;
    let listed: HashSet<&str> = listed.iter().map(|m| m.material_id.as_str()).collect();
    // (No week sorts last.)
    let mut weeks: BTreeMap<Reverse<Option<u32>>, Vec<MaterialView>> = BTreeMap::new();
    for material in &data.materials {
        let week = data.week_of(&resolved, material);
        let before = match (week, timeline.default_week) {
            (Some(week), Some(current)) => week < current,
            _ => true,
        };
        let known = listed.contains(material.id.as_str());
        if before && !known && material.kind != MaterialKind::Announcement {
            weeks
                .entry(Reverse(week))
                .or_default()
                .push(data.view(material));
        }
    }
    if let Some(of_no_week) = weeks.get_mut(&Reverse(None)) {
        of_no_week.sort_by_key(|material| Reverse(material.published_at));
    }
    let weeks = weeks.into_iter();
    Ok(EarlierWeeks {
        weeks: weeks.map(|(Reverse(week), all)| (week, all)).collect(),
        maybe_later: timeline.default_week.is_none() && timeline.phase == CoursePhase::Unknown,
    })
}

/// `room` titles of `earlier`. A review covers them all, so every week's first title comes before
/// any week's second, and a model is told when there are more.
fn list_earlier_weeks(
    text: &mut String,
    earlier: EarlierWeeks,
    room: usize,
    context: &mut GatedContext,
) {
    let all = earlier.titles();
    if all == 0 {
        return;
    }
    text.push_str(if earlier.maybe_later {
        "Materials by week, the last first (which weeks were taught isn't known):\n"
    } else {
        "Earlier weeks, the newest first:\n"
    });
    let sizes: Vec<usize> = earlier.weeks.iter().map(|(_, all)| all.len()).collect();
    let shares = week_shares(&sizes, room);
    if shares.contains(&0) {
        let _ = writeln!(
            text,
            "The list isn't complete: {room} of {all} titles, the first one of each week below. \
             There are more weeks, or materials of no week, that aren't listed."
        );
    } else if room < all {
        let _ = writeln!(
            text,
            "The list isn't complete: {room} of {all} titles, the first ones of each week."
        );
    }
    for ((week, mut materials), share) in earlier.weeks.into_iter().zip(shares) {
        materials.truncate(share);
        if materials.is_empty() {
            continue;
        }
        let heading = match week {
            Some(week) => format!("Week {week} materials"),
            None => "Materials of no week".to_string(),
        };
        list_materials(text, &heading, &materials, context);
    }
}

/// `room` shared among weeks of `sizes` titles one by one, beginning with the first week.
fn week_shares(sizes: &[usize], room: usize) -> Vec<usize> {
    let mut shares = vec![0; sizes.len()];
    let mut left = room.min(sizes.iter().sum());
    while left > 0 {
        for (share, size) in shares.iter_mut().zip(sizes) {
            if left > 0 && *share < *size {
                *share += 1;
                left -= 1;
            }
        }
    }
    shares
}

/// The deadlines `ahead` of `course`, soonest first, or those no course is linked to. Classes
/// aren't any (`deadline_kind`): with a timetable in the calendar, "the nearest deadline" would
/// always be the next lecture. Nor is what is done (`Deadline::done`): no work is left for it,
/// and a plan or a note that lists it would have the student do it again.
fn deadlines_ahead(
    store: &Store,
    course: Option<&Course>,
    ahead: Ahead,
    at: AsOf,
) -> crate::Result<Vec<views::Deadline>> {
    let days = (ahead.deadlines_to - at.today).num_days();
    let days = u32::try_from(days).unwrap_or_default();
    let course = course.map(|course| course.id.as_str());
    let mut deadlines = views::deadlines(store, course, days, 0, true, at)?;
    deadlines.retain(|deadline| {
        let event = &deadline.event;
        event.course_id.as_deref() == course && deadline_kind(event).is_some() && deadline.is_open()
    });
    Ok(deadlines)
}

/// Those of `deadlines` that a plan can have a task for: what is due, up to the plan's last day, and
/// a quiz or an exam with a day of the plan before it. (Not a "calendar_entry", see `deadline_kind`:
/// that may be no deadline.)
fn to_plan_for(deadlines: &[views::Deadline], ahead: Ahead, at: AsOf) -> Vec<PlanDeadline> {
    let of = |deadline: &views::Deadline| {
        let event = &deadline.event;
        let due = at.local_date(event.when()?);
        let kind = match event.kind {
            // (An assignment that an earlier version stored as a class.)
            EventKind::ClassEvent if deadline_kind(event) == Some("assignment_due") => {
                EventKind::AssignmentDue
            }
            kind => kind,
        };
        let has_days = match kind {
            EventKind::QuizDue | EventKind::Exam => at.today < due,
            _ => due <= ahead.last,
        };
        (kind.is_deadline() && has_days).then(|| PlanDeadline {
            course_id: event.course_id.clone(),
            title: one_line(&event.title),
            kind,
            due,
        })
    };
    deadlines.iter().filter_map(of).collect()
}

/// The deadlines no course is linked to: a calendar names its courses otherwise than PageLamp, or
/// not at all. Without them, every course says "none" and nothing seems to be due. Left out are
/// those that name a course the student hid or removed, and none they see ("DEMO101: Quiz 2",
/// `entry_names_course`). One that names no course at all can't be told apart.
fn unlinked_deadlines(
    store: &Store,
    ahead: Ahead,
    at: AsOf,
) -> crate::Result<Vec<views::Deadline>> {
    let (hidden, seen): (Vec<Course>, Vec<Course>) = store
        .list_courses(true)?
        .into_iter()
        .partition(|c| c.hidden);
    let called = |courses: Vec<Course>| courses.into_iter().map(|c| (c.code, c.name));
    let removed = store.tombstones()?.into_iter().map(|t| (t.code, t.name));
    let withheld: Vec<(Option<String>, String)> = called(hidden).chain(removed).collect();
    let seen: Vec<(Option<String>, String)> = called(seen).collect();
    let mut deadlines = deadlines_ahead(store, None, ahead, at)?;
    deadlines.retain(|deadline| {
        let event = &deadline.event;
        let names = |(code, name): &(Option<String>, String)| {
            let hint = event.course_hint.as_deref();
            entry_names_course(&event.title, hint, code.as_deref(), name)
        };
        !withheld.iter().any(names) || seen.iter().any(names)
    });
    Ok(deadlines)
}

/// The block of the deadlines no course is linked to, `None` when there are none.
fn list_unlinked(deadlines: &[views::Deadline], ahead: Ahead, at: AsOf) -> Option<String> {
    if deadlines.is_empty() {
        return None;
    }
    let mut text = "No course is linked to these entries of the student's calendar:\n".to_string();
    list_deadlines(&mut text, deadlines, ahead, at);
    Some(text)
}

/// The longest title that is written out, in characters: no ordinary one is cut.
const MAX_TITLE_CHARS: usize = 300;

/// A title as it stands in a line of a context. Line breaks and other white space become one space,
/// so that no title can begin a line of its own, and a very long one is cut with "…".
pub fn one_line(title: &str) -> String {
    let is_gap = |c: char| c.is_whitespace() || c.is_control();
    let words: Vec<&str> = title
        .split(is_gap)
        .filter(|word| !word.is_empty())
        .collect();
    let mut line = words.join(" ");
    if let Some((end, _)) = line.char_indices().nth(MAX_TITLE_CHARS) {
        line.truncate(end);
        line.push('…');
    }
    line
}

/// "- Tuesday, 2026-12-22, 09:00: Final exam (exam)": the student's day and time, as their
/// calendar shows them (not in UTC), and the day's name, so that the model has none to work out.
/// One on the day after a plan says so. tools/eval reads this line back (`Facts::sent_as`).
fn list_deadlines(text: &mut String, deadlines: &[views::Deadline], ahead: Ahead, at: AsOf) {
    let (from, to) = (named_day(at.today), named_day(ahead.deadlines_to));
    let _ = writeln!(text, "Deadlines from {from} to {to}:");
    if deadlines.is_empty() {
        text.push_str("- none\n");
    }
    for deadline in deadlines {
        let event = &deadline.event;
        let when = event.when().map(|when| at.local(when));
        let (Some(when), Some(kind)) = (when, deadline_kind(event)) else {
            continue;
        };
        let _ = write!(text, "- {}", named_day(when.date_naive()));
        // An exam isn't at 23:59 either: that is how its day was written down.
        let end_of_day = matches!(event.kind, EventKind::QuizDue | EventKind::Exam)
            && (when.hour(), when.minute()) == (23, 59);
        if !end_of_day && !is_all_day(event, when.time()) {
            let _ = write!(text, ", {}", when.format("%H:%M"));
        }
        let _ = write!(text, ": {} ({kind})", one_line(&event.title));
        let after = when.date_naive() > ahead.last;
        text.push_str(if after {
            ", after the plan's last day\n"
        } else {
            "\n"
        });
    }
}

fn list_materials(
    text: &mut String,
    heading: &str,
    materials: &[MaterialView],
    context: &mut GatedContext,
) {
    let _ = writeln!(text, "{heading}:");
    if materials.is_empty() {
        text.push_str("- none\n");
    }
    for material in materials {
        let _ = writeln!(
            text,
            "- [{}] {} ({})",
            material.id,
            one_line(&material.title),
            material.kind.as_str()
        );
        if !context
            .manifest
            .materials
            .iter()
            .any(|m| m.material_id == material.id)
        {
            context.manifest.materials.push(ManifestEntry {
                material_id: material.id.clone(),
                content_hash: None,
                chunk_ords: Vec::new(),
            });
        }
    }
}

/// Why a week material stays out of an explanation, in this order: an external link, no
/// readable text (not `ok`, or no chunks), then a title that looks like an assessment. Only the
/// last one can be lifted ("include"), so an included material always has readable text.
fn left_out(store: &Store, view: &MaterialView) -> crate::Result<Option<LeftOutReason>> {
    if view.kind == MaterialKind::ExternalLink {
        return Ok(Some(LeftOutReason::ExternalLink));
    }
    let readable = store
        .get_material(&view.id)?
        .is_some_and(|m| m.text_status == TextStatus::Ok);
    if !readable || store.chunk_count(&view.id)? == 0 {
        return Ok(Some(LeftOutReason::NoText));
    }
    if looks_like_assessment(&view.title) {
        return Ok(Some(LeftOutReason::LooksLikeAssessment));
    }
    Ok(None)
}

/// A title with an assessment word and no study word (whole words, any case; a number may follow
/// without a space, "hw3"), or one that names graded work in a language of `graded`.
///
/// The English words come first and decide alone: "Corrigé du quiz 2" is a quiz, whatever the
/// French word says. So a list of another language can hold a title back, and never lets go one
/// that an English word holds back.
pub(crate) fn looks_like_assessment(title: &str) -> bool {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let joined = format!(" {} ", words.join(" "));
    let says = |phrase: &&str| joined.contains(&format!(" {phrase} "));
    let for_study = STUDY_WORDS.iter().any(&says);
    let text = graded::Text::new(title);
    if ASSESSMENT_WORDS
        .iter()
        .any(|phrase| says(phrase) || text.has(phrase))
    {
        return !for_study;
    }
    text.names_graded_work() && !for_study && !text.is_for_study()
}

/// The rule by which a calendar reading tells graded work from an outline in a material's title
/// (`calendar::candidates`): an assessment word and no study word, in whole words of any case;
/// "hw" may have its number right behind it ("hw3"). Unlike `looks_like_assessment`, a word glued
/// to its number is no assessment word ("TEST101" is a course's code), and other languages are
/// left to the candidates' own rules, which know an outline that names the work it lists
/// ("课程信息及作业", "Seminarplan und Klausur") and a course named like graded work.
pub(crate) fn has_an_assessment_word(title: &str) -> bool {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let joined = format!(" {} ", words.join(" "));
    let has = |phrase: &&str| {
        joined.contains(&format!(" {phrase} "))
            || (*phrase == "hw"
                && words.iter().any(|w| {
                    w.strip_prefix("hw").is_some_and(|rest| {
                        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                    })
                }))
    };
    ASSESSMENT_WORDS.iter().any(&has) && !STUDY_WORDS.iter().any(&has)
}

/// Most week-numbered material titles in a calendar reading's structure block.
const CALENDAR_STRUCTURE_TITLES: usize = 40;
/// Most class events in a calendar reading's structure block.
const CALENDAR_STRUCTURE_EVENTS: usize = 20;

/// A syllabus reading's context (calendar design §7.3): gated like an explanation (visible,
/// `readable`, something to read, question (b)), then the course's candidates (§7.1), each
/// with the chunks that say most about dates within a fair share of `budget`, up to 8 dated
/// chunks of other materials (`dated_parts`) in what is left of it, and a structure block
/// (term, session window, modules, week numbers, class events) that only helps the model tell
/// which year the materials are for. `NoReadableMaterials` when no candidate has text, or none
/// of it fits the budget (dated chunks alone are no reading); `SourceChoicesUnreadable` when
/// what the student removed can't be told.
///
/// Every material whose text is in it is one the student sees listed (`course_sources`). What
/// is left out, and what it still gives:
/// - a material the student removed (`signals.choices`), candidate or not: nothing at all, not
///   even its title;
/// - a candidate past the limit, without text or scanned: no text. The summary says why, and
///   its title can still be in the structure block;
/// - a copy (same content hash) that isn't listed itself: nothing at all if the original was
///   removed, else no text either.
pub fn calendar_context(
    store: &Store,
    course: &str,
    at: AsOf,
    destination: Destination,
    budget: ContextBudget,
    signals: &CandidateSignals,
) -> Result<GatedContext, GateError> {
    let result = store.in_read_transaction(|store| {
        let course = store.resolve_course_with(course, true)?;
        if let Some(reason) = course_block(&course) {
            return Ok(Err(reason));
        }
        if signals.choices_unreadable {
            return Ok(Err(BlockReason::SourceChoicesUnreadable));
        }
        let mut data = CourseData::load(store, &course)?;
        // As `course_candidates` works them out (a model never learns a hidden lender's name).
        let lend = data.session_lend(store, &course, at, false)?;
        let (resolved, _, lifecycle) = data.state(&course, at, lend.as_ref(), false);
        let candidates = candidates_in(store, &course, &data, &resolved, &lifecycle, signals)?;
        let parts = dated_parts(store, &course, &data, &candidates, signals)?;
        // From here on the student's removed materials don't exist, nor do copies of them that
        // nothing lists: everything below that names or reads a material takes it from `data`.
        let listed: BTreeSet<&str> = candidates
            .iter()
            .chain(&parts.listed)
            .map(|c| c.candidate.material_id.as_str())
            .collect();
        let (removed, mut rest): (Vec<Material>, Vec<Material>) = data
            .materials
            .drain(..)
            .partition(|m| signals.choice_of(m) == Some(false));
        let removed_content: BTreeSet<&str> = removed
            .iter()
            .filter_map(|m| m.content_hash.as_deref())
            .collect();
        rest.retain(|m| {
            let copy = m.content_hash.as_deref();
            listed.contains(m.id.as_str()) || !copy.is_some_and(|h| removed_content.contains(h))
        });
        data.materials = rest;
        let mut context = GatedContext::empty();
        let mut read = Vec::new();
        for scored in &candidates {
            let candidate = &scored.candidate;
            let reason = match candidate.left_out {
                None => {
                    read.push(candidate);
                    continue;
                }
                Some(CandidateLeftOut::NoText | CandidateLeftOut::Scanned) => LeftOutReason::NoText,
                Some(CandidateLeftOut::OverBudget) => LeftOutReason::OverBudget,
                Some(CandidateLeftOut::ExcludedByStudent) => continue,
            };
            context.summary.left_out.push(LeftOutMaterial::new(
                &candidate.material_id,
                &candidate.title,
                reason,
            ));
        }
        let texts = read
            .iter()
            .map(|c| store.get_chunks(&c.material_id, 0, None))
            .collect::<crate::Result<Vec<_>>>()?;
        let sizes: Vec<usize> = texts
            .iter()
            .map(|chunks| chunks.iter().map(|c| c.text.chars().count()).sum())
            .collect();
        let selections: Vec<ChunkSelection> = texts
            .iter()
            .zip(fair_shares(&sizes, budget.max_chars))
            .map(|(chunks, share)| select_chunks(chunks, share))
            .collect();
        // No candidate with text, or none that fits: the dated parts only go along with one.
        if selections.iter().all(|s| s.chosen.is_empty()) {
            return Ok(Err(BlockReason::NoReadableMaterials));
        }
        let cleared = match Cleared::text_of(&course, destination) {
            Ok(cleared) => cleared,
            Err(reason) => return Ok(Err(reason)),
        };

        context.blocks.push(Block::Structure(calendar_structure(
            &course, &data, &resolved, at,
        )));
        let mut left_chars = budget.max_chars;
        for ((candidate, chunks), selection) in read.iter().zip(&texts).zip(selections) {
            if selection.chosen.is_empty() {
                context.summary.left_out.push(LeftOutMaterial::new(
                    &candidate.material_id,
                    &candidate.title,
                    LeftOutReason::OverBudget,
                ));
                continue;
            }
            let material = data
                .materials
                .iter()
                .find(|m| m.id == candidate.material_id);
            let chosen: Vec<&Chunk> = chunks
                .iter()
                .filter(|chunk| selection.chosen.contains(&chunk.ord))
                .collect();
            left_chars -= chosen.iter().map(|c| c.text.chars().count()).sum::<usize>();
            push_chunks(
                &mut context,
                cleared,
                candidate.material_id.as_str(),
                &candidate.title,
                candidate.url.as_deref(),
                material.and_then(|m| m.content_hash.clone()),
                chosen.into_iter(),
            );
            context.summary.materials_included += 1;
            if !selection.skipped.is_empty() {
                context.summary.materials_trimmed += 1;
            }
        }
        // Dated parts of other materials, the best first, in what the candidates left.
        let mut fitting: Vec<&Chunk> = Vec::new();
        for chunk in &parts.chunks {
            let size = chunk.text.chars().count();
            if size <= left_chars {
                left_chars -= size;
                fitting.push(chunk);
            }
        }
        fitting.sort_by_key(|chunk| chunk.ord);
        for source in parts.listed.iter().filter(|s| s.candidate.included) {
            let source = &source.candidate;
            let chosen: Vec<&Chunk> = fitting
                .iter()
                .copied()
                .filter(|chunk| chunk.material_id == source.material_id)
                .collect();
            if chosen.is_empty() {
                context.summary.left_out.push(LeftOutMaterial::new(
                    &source.material_id,
                    &source.title,
                    LeftOutReason::OverBudget,
                ));
                continue;
            }
            let material = data.materials.iter().find(|m| m.id == source.material_id);
            push_chunks(
                &mut context,
                cleared,
                &source.material_id,
                &source.title,
                source.url.as_deref(),
                material.and_then(|m| m.content_hash.clone()),
                chosen.into_iter(),
            );
            context.summary.materials_included += 1;
            context.summary.materials_trimmed += 1;
        }
        context.summary.courses.push(ContextCourse {
            course_id: course.id.clone(),
            state: AiMaterialsState::Readable,
            text_included: true,
        });
        Ok(Ok(context))
    })?;
    result.map_err(GateError::Blocked)
}

/// Add `chunks` of one material, each with its own handle, and its manifest entry: the only
/// place that puts material text into a context.
fn push_chunks<'a>(
    context: &mut GatedContext,
    cleared: Cleared,
    material_id: &str,
    title: &str,
    url: Option<&str>,
    content_hash: Option<String>,
    chunks: impl Iterator<Item = &'a Chunk>,
) {
    let mut ords = Vec::new();
    for chunk in chunks {
        ords.push(chunk.ord);
        let handle = format!("c{}", context.handles() + 1);
        context.blocks.push(Block::Material {
            cleared,
            handle,
            target: CitationTarget {
                material_id: material_id.to_string(),
                title: title.to_string(),
                locator: chunk.locator.clone(),
                url: url.map(str::to_string),
            },
            text: chunk.text.clone(),
        });
    }
    context.manifest.materials.push(ManifestEntry {
        material_id: material_id.to_string(),
        content_hash,
        chunk_ords: ords,
    });
}

/// The structure a syllabus reading gets (rule 8 structure, wrapped as data): it only helps
/// the model tell which year the materials are for.
fn calendar_structure(
    course: &Course,
    data: &CourseData,
    resolved: &ResolvedTerm,
    at: AsOf,
) -> String {
    let name = one_line(&course.display_name());
    let mut text = format!("Course: {name}\nToday: {}\n", at.today);
    let lms = &data.term_data.lms;
    if let Some(name) = &lms.term_name {
        let _ = write!(text, "LMS term: {}", one_line(name));
        if let (Some(start), Some(end)) = (lms.term_start, lms.term_end) {
            let _ = write!(text, " ({start} to {end})");
        }
        text.push('\n');
    }
    if let Some(session) = &resolved.session {
        let _ = writeln!(
            text,
            "Session {}: {} to {}",
            session.session, session.window.start, session.window.end
        );
    }
    let unlocking: Vec<&Module> = data
        .modules
        .iter()
        .filter(|m| m.unlock_at.is_some())
        .collect();
    if !unlocking.is_empty() {
        text.push_str("Modules:\n");
        for module in unlocking {
            if let Some(unlock) = module.unlock_at {
                let _ = writeln!(
                    text,
                    "- {} (unlocks {})",
                    one_line(&module.name),
                    course_date(unlock, resolved.tz)
                );
            }
        }
    }
    let mut numbered: Vec<(u32, NaiveDate, &str)> = data
        .materials
        .iter()
        .filter_map(|m| {
            Some((
                m.week_hint?,
                course_date(m.published_at?, resolved.tz),
                m.title.as_str(),
            ))
        })
        .collect();
    numbered.sort();
    if !numbered.is_empty() {
        text.push_str("Materials with week numbers:\n");
        for (week, posted, title) in numbered.iter().take(CALENDAR_STRUCTURE_TITLES) {
            let _ = writeln!(text, "- Week {week}: {} (posted {posted})", one_line(title));
        }
    }
    let mut classes: Vec<(NaiveDate, &str)> = data
        .events
        .iter()
        .filter(|event| event.kind == EventKind::ClassEvent)
        .filter_map(|event| {
            let instant = event.starts_at.or(event.due_at)?;
            Some((class_day(instant, resolved, at), event.title.as_str()))
        })
        .collect();
    classes.sort();
    if !classes.is_empty() {
        text.push_str("Class events:\n");
        for (day, title) in classes.iter().take(CALENDAR_STRUCTURE_EVENTS) {
            let _ = writeln!(text, "- {day}: {}", one_line(title));
        }
    }
    text.trim_end().to_string()
}

/// Split `budget` characters fairly: every material gets the same share, and what a small one
/// doesn't need goes to the others.
fn fair_shares(sizes: &[usize], budget: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| sizes[i]);
    let mut shares = vec![0; sizes.len()];
    let mut remaining = budget;
    for (position, &i) in order.iter().enumerate() {
        let left = sizes.len() - position;
        let share = (remaining / left).min(sizes[i]);
        shares[i] = share;
        remaining -= share;
    }
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_are_fair_and_small_materials_give_back() {
        assert_eq!(fair_shares(&[100, 100], 100), vec![50, 50]);
        assert_eq!(fair_shares(&[10, 1000, 1000], 310), vec![10, 150, 150]);
        assert_eq!(fair_shares(&[10, 20], 1000), vec![10, 20]);
        assert_eq!(fair_shares(&[], 1000), Vec::<usize>::new());
    }

    #[test]
    fn every_week_keeps_its_first_titles_before_any_gets_more() {
        assert_eq!(week_shares(&[30, 1, 8, 2], 10), vec![4, 1, 3, 2]);
        assert_eq!(week_shares(&[2, 3], 40), vec![2, 3]);
        assert_eq!(week_shares(&[5, 5, 5], 2), vec![1, 1, 0]);
        assert_eq!(week_shares(&[], 40), Vec::<usize>::new());
    }
}
