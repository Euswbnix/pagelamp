//! The study-plan scheduler (v0.3; design §5.1): PURE and deterministic. The model proposes
//! tasks from structure only; this puts them on days within the student's capacity. Dates never
//! come from the model's say-so alone: every task lands inside its own window and the horizon,
//! or is listed as unscheduled with a reason.
//!
//! - Capacity: study hours per week ÷ study days per week, at least 45 minutes (with few hours a
//!   week, fewer days are used) and at most 4 hours a day; each seven days from the plan's start
//!   hold the week's hours at most.
//! - Order: by the latest allowed day, then priority, then kind (reading first), then the model's
//!   order. The first reading of a material comes before the course's other tasks with it: it
//!   takes the place of the most urgent of them, and they go on the day it ends or later, where
//!   there is room in their windows.
//! - Placement: on the study day in the task's window with the most time left (ties: the
//!   earliest), which spreads the work. A reading that others wait for goes on the first day with
//!   room for it (one longer than a day on the first that is empty or from which it takes no more
//!   parts than on empty days), and the last review before a quiz or an exam on the latest of the
//!   emptiest days before it. No review is put on the day of its course's quiz or exam. A task too
//!   long for any single day is split across days, no part shorter than 15 minutes (up to 14
//!   minutes of an estimate are dropped for that); a task that doesn't fit at all is unscheduled.
//! - Blocks of work on one assignment stand in the model's order: of two that came out the other
//!   way round, they change places, or the second goes on a day from the first one's last day on (the
//!   emptiest, or else the first with room), where that leaves fewer of them in reverse.
//! - A plan made in the evening leaves the first day what is left of it: half of the time until
//!   10 pm for any task, all of it until midnight for one that can be on no other day, or finds its
//!   other days full (at most a study day either way). What can be on no other day and is too long
//!   for the time until midnight gets that time.
//! - Whatever finds a place by urgency alone, the hours spread evenly over the study days, finds
//!   one here: a task that would be lost is placed before the others, more urgent ones included.
//!   Where that doesn't help (mostly where too much is due within a few days), the whole plan goes
//!   by urgency alone, and a reading comes first only where there is room left for that. With few
//!   hours a week, what needs a whole study day finds its place too, if it costs no other task one.
//!   And if something is left over, the plan is made once more with readings longer than a day
//!   beginning on an empty day where there is one, and last reviews that don't wait for a late
//!   reading anywhere before the test: the one with more tasks placed counts.
//! - Limits of a saved plan (`store::MAX_PLAN_*`) are enforced; material and course ids the
//!   context didn't contain are dropped.

mod deadlines;

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use chrono::{Datelike, Duration, NaiveDate, NaiveTime, Timelike, Weekday};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::graded;
use crate::model::{EventKind, StudyPlan, StudyPlanItem};
use crate::store::{
    MAX_PLAN_ID_CHARS, MAX_PLAN_ITEMS, MAX_PLAN_MATERIAL_IDS, MAX_PLAN_TEXT_CHARS,
    MAX_PLAN_TITLE_CHARS,
};

/// The longest plan (days).
pub const MAX_HORIZON_DAYS: u32 = 56;
/// The most study time on one day (minutes).
pub const MAX_MINUTES_PER_DAY: u32 = 240;
/// The shortest task or task part (minutes).
pub const MIN_TASK_MINUTES: u32 = 15;
/// The shortest study day (minutes), as far as the week's hours go: 3 hours a week are four days
/// of work, not seven times 25 minutes.
pub const MIN_STUDY_DAY_MINUTES: u32 = 45;
/// The hour at which the evening is over for a plan made on the same day.
const EVENING_ENDS: u32 = 22;
/// The most tries for an order in which nothing is lost (each looks at all tasks, so a long list
/// doesn't get more and more of them).
const MAX_TRIES: usize = 60;
/// As many, for each task that may be given tonight (`Frame::one_more_tonight`).
const TONIGHT_TRIES: usize = 20;
/// A split task this long can lose a rest of less than `MIN_TASK_MINUTES` without being missed.
const TRIMMED_FROM_MINUTES: u32 = 60;

/// The model's answer for a study plan: tasks, no dates beyond each task's window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanTasks {
    pub tasks: Vec<PlanTask>,
}

/// One task the model proposes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanTask {
    /// The `course_id` from the context, or null for general study.
    pub course_id: Option<String>,
    pub kind: TaskKind,
    /// What to do, e.g. "Re-read the week 4 slides" or "Work on A2 on your own". Never an answer
    /// or a text to hand in.
    pub title: String,
    pub description: Option<String>,
    /// Ids, from the context, of the materials the task uses. It is put after the task that reads
    /// them first.
    pub material_ids: Vec<String>,
    /// Estimated minutes.
    pub minutes: u32,
    pub priority: TaskPriority,
    /// Not before this day, e.g. when a material is released, or two study days before an exam for
    /// the last review.
    pub earliest: Option<NaiveDate>,
    /// Not after this day, e.g. the day before a quiz or an exam; for work that is handed in in the
    /// evening, the day it is due.
    pub latest: Option<NaiveDate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Read,
    Review,
    Practice,
    PrepareDeadline,
    CatchUp,
}

impl TaskKind {
    /// Scheduling order among tasks with the same latest day and priority: reading first, what
    /// uses it after it.
    fn rank(self) -> u8 {
        match self {
            TaskKind::Read | TaskKind::CatchUp => 0,
            TaskKind::PrepareDeadline => 1,
            TaskKind::Review => 2,
            TaskKind::Practice => 3,
        }
    }

    /// The same where tasks are placed by urgency alone (`place_plainly`).
    fn plain_rank(self) -> u8 {
        match self {
            TaskKind::PrepareDeadline => 0,
            TaskKind::Review => 1,
            TaskKind::Practice => 2,
            TaskKind::Read => 3,
            TaskKind::CatchUp => 4,
        }
    }

    /// It goes through a material for the first time, the others work with it.
    fn is_reading(self) -> bool {
        matches!(self, TaskKind::Read | TaskKind::CatchUp)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    High,
    Normal,
    Low,
}

impl TaskPriority {
    fn rank(self) -> u8 {
        match self {
            TaskPriority::High => 0,
            TaskPriority::Normal => 1,
            TaskPriority::Low => 2,
        }
    }
}

/// What the scheduler needs besides the tasks.
#[derive(Clone, Debug)]
pub struct PlannerInput<'a> {
    /// The plan's first day (usually today).
    pub start: NaiveDate,
    /// The student's time of day when the plan is made on its first day (`AsOf::time_of_day`):
    /// that day holds what is left of it (`rest_of_day`). `None`: all of it.
    pub now: Option<NaiveTime>,
    /// Days the plan covers (1–56).
    pub horizon_days: u32,
    pub hours_per_week: u32,
    pub days_off: &'a [Weekday],
    /// Material ids that were in the context (others are dropped).
    pub known_material_ids: &'a HashSet<String>,
    /// Course ids that were in the context (others become general study).
    pub known_course_ids: &'a HashSet<String>,
    /// The days of the courses' quizzes and exams, by course id.
    pub tests: &'a [(String, NaiveDate)],
    /// The days anything else of the courses is due, by course id.
    pub due: &'a [(String, NaiveDate)],
    /// The deadlines a plan can have a task for (`GatedContext::deadlines`).
    pub deadlines: &'a [PlanDeadline],
}

/// A deadline that a study plan can have a task for: due in its days, or a test on the day after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanDeadline {
    /// `None`: no course is linked to it.
    pub course_id: Option<String>,
    pub title: String,
    pub kind: EventKind,
    /// The student's day it is due, or the day of the test.
    pub due: NaiveDate,
}

/// Why a task isn't in the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnscheduledReason {
    /// Its last day is before the plan's first one, or its first day after the plan's last one.
    OutsideHorizon,
    /// Its window has no study day (all days off, or, for a review, only the test's own day).
    NoStudyDays,
    /// Not enough study time left in its window.
    NoTimeBeforeLatest,
    /// The plan is full (`MAX_PLAN_ITEMS`).
    TooManyItems,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnscheduledTask {
    pub title: String,
    pub course_id: Option<String>,
    pub reason: UnscheduledReason,
}

/// The scheduled plan.
#[derive(Clone, Debug)]
pub struct PlannerOutput {
    pub plan: StudyPlan,
    pub unscheduled: Vec<UnscheduledTask>,
    /// The deadlines that no task is for (`Frame::without_a_task`), soonest first.
    pub without_a_task: Vec<PlanDeadline>,
    /// Material ids the model gave that weren't in the context.
    pub dropped_material_ids: u32,
}

/// The most minutes a study day holds: the week's hours shared among the days that aren't off, at
/// least `MIN_STUDY_DAY_MINUTES` (the week's hours still are the limit, see `week_minutes`) and at
/// most `MAX_MINUTES_PER_DAY`. (What a plan's prompt tells the model too.)
pub fn minutes_per_day(hours_per_week: u32, days_off: &[Weekday]) -> u32 {
    let even = even_share(hours_per_week, days_off);
    if even == 0 && days_off.iter().collect::<HashSet<_>>().len() >= 7 {
        return 0;
    }
    even.max(MIN_STUDY_DAY_MINUTES.min(week_minutes(hours_per_week)))
}

/// The most minutes each seven days of a plan hold, counted from its first day.
pub fn week_minutes(hours_per_week: u32) -> u32 {
    hours_per_week.saturating_mul(60)
}

/// The minutes the first day of a plan made at `now` has for tasks that could go on another day,
/// and for those that can't, if a whole study day is `per_day`. Not more than half of what is left
/// of the evening: the student has other things to do in it, and the plan comes on top of what
/// they did that day. But what can only be done today is better done late than not at all.
fn rest_of_day(per_day: u32, now: Option<NaiveTime>) -> (u32, u32) {
    let Some(now) = now else {
        return (per_day, per_day);
    };
    let passed = now.num_seconds_from_midnight().div_ceil(60);
    let until = |hour: u32| (60 * hour).saturating_sub(passed);
    (per_day.min(until(EVENING_ENDS) / 2), per_day.min(until(24)))
}

/// The week's hours shared evenly among the study days, at most `MAX_MINUTES_PER_DAY`.
fn even_share(hours_per_week: u32, days_off: &[Weekday]) -> u32 {
    let off: HashSet<Weekday> = days_off.iter().copied().collect();
    let study_days_per_week = (7 - off.len().min(7)) as u32;
    week_minutes(hours_per_week)
        .checked_div(study_days_per_week)
        .unwrap_or(0)
        .min(MAX_MINUTES_PER_DAY)
}

/// Put `tasks` on days (see the module docs).
pub fn schedule(tasks: &[PlanTask], input: &PlannerInput<'_>) -> PlannerOutput {
    let (frame, places) = best_places(tasks, input);
    frame.output(places)
}

/// The places of `tasks`, in the frame that has them. In the evening a task can find the days
/// before it is due full while tonight has time left until midnight: then it goes tonight, or
/// another block of the same work does, if none of the others loses its place. At last the blocks of
/// one work are put in the model's order (`in_the_lists_order`).
fn best_places<'a>(tasks: &'a [PlanTask], input: &'a PlannerInput<'a>) -> (Frame<'a>, Places) {
    let mut frame = Frame::new(tasks, input);
    let mut places = frame.place_best();
    while let Some(better) = frame.one_more_tonight(&places) {
        (frame, places) = better;
    }
    frame.in_the_lists_order(&mut places);
    (frame, places)
}

/// Which tasks are on a day.
fn have_a_place(places: &Places) -> Vec<bool> {
    places.iter().map(|parts| !parts.is_empty()).collect()
}

/// The days each task is on, with its minutes there (none: it found no place).
type Places = Vec<Vec<(NaiveDate, u32)>>;

/// Whether the second of two tasks begins before the first one is done.
fn is_reversed((first, then): (usize, usize), places: &Places) -> bool {
    let ends = places[first].iter().map(|(day, _)| day).max();
    let begins = places[then].iter().map(|(day, _)| day).min();
    begins.is_some() && ends > begins
}

/// Which day of a window is taken first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prefer {
    /// The emptiest, the first one if several are equal.
    Emptiest,
    /// The emptiest, the last one if several are equal.
    LatestEmptiest,
    /// The first with room for all of it (for a task longer than a day, the first that is empty or
    /// from which it takes no more parts than on empty days), else the first ones.
    First,
    /// The first ones, however little room they have.
    Earliest,
}

/// The days a task may be on: from `low` to `high`, but for the ones in `without`.
#[derive(Clone, Copy)]
struct Window<'a> {
    low: NaiveDate,
    high: NaiveDate,
    without: &'a [NaiveDate],
    /// For a task that can only be done on the plan's first day: all that is left of it.
    late: bool,
}

/// The time left on each study day, and in each seven days from the plan's start.
struct Time {
    start: NaiveDate,
    /// The minutes of the first day that are only for a `late` task.
    kept: u32,
    /// What an empty study day holds.
    per_day: u32,
    /// As in `Frame`.
    room_first: bool,
    days: BTreeMap<NaiveDate, u32>,
    weeks: Vec<u32>,
}

impl Time {
    fn week(&self, day: NaiveDate) -> usize {
        usize::try_from((day - self.start).num_days() / 7).unwrap_or(0)
    }

    /// The minutes `day` has left for a task with this window.
    fn left(&self, window: Window<'_>, day: NaiveDate) -> u32 {
        let week = self.weeks.get(self.week(day)).copied().unwrap_or(0);
        let all = self.days.get(&day).copied().unwrap_or(0);
        let kept = match day == self.start && !window.late {
            true => self.kept,
            false => 0,
        };
        all.saturating_sub(kept).min(week)
    }

    fn take(&mut self, day: NaiveDate, minutes: u32) {
        let week = self.week(day);
        self.weeks[week] -= minutes;
        *self.days.get_mut(&day).expect("a study day") -= minutes;
    }

    fn give_back(&mut self, day: NaiveDate, minutes: u32) {
        let week = self.week(day);
        self.weeks[week] += minutes;
        *self.days.get_mut(&day).expect("a study day") += minutes;
    }

    fn take_all(&mut self, parts: &[(NaiveDate, u32)]) {
        for (day, minutes) in parts {
            self.take(*day, *minutes);
        }
    }

    fn give_back_all(&mut self, parts: &[(NaiveDate, u32)]) {
        for (day, minutes) in parts {
            self.give_back(*day, *minutes);
        }
    }

    fn days_in<'a>(&'a self, window: Window<'a>) -> impl DoubleEndedIterator<Item = NaiveDate> {
        // (`low` may be after `high`: then there is none.)
        let days = self.days.range(..=window.high).map(|(day, _)| *day);
        days.filter(move |day| *day >= window.low && !window.without.contains(day))
    }

    fn has_day(&self, window: Window<'_>) -> bool {
        self.days_in(window).next().is_some()
    }

    /// The day of `window` to take, of those with at least `least` minutes left.
    fn pick(&self, window: Window<'_>, least: u32, prefer: Prefer) -> Option<NaiveDate> {
        let left = |day: &NaiveDate| self.left(window, *day);
        let mut days = self.days_in(window).filter(|day| left(day) >= least);
        match prefer {
            Prefer::LatestEmptiest => days.max_by_key(|day| (left(day), *day)),
            Prefer::Emptiest => days.max_by_key(|day| (left(day), std::cmp::Reverse(*day))),
            Prefer::First | Prefer::Earliest => days.next(),
        }
    }

    /// Take `minutes` from the days of `window`: whole on one day, or split across days with no part
    /// under `MIN_TASK_MINUTES`. `None` (and nothing taken) when they don't fit.
    fn fit(
        &mut self,
        window: Window<'_>,
        minutes: u32,
        prefer: Prefer,
    ) -> Option<Vec<(NaiveDate, u32)>> {
        if prefer == Prefer::First {
            let most = minutes.min(self.per_day);
            // No day holds a longer task: it isn't put together from what is left on the first ones
            // if empty ones would take it in fewer parts.
            let per_day = self.per_day.max(1);
            let rest = minutes % per_day;
            let no_part =
                rest == 0 || rest < MIN_TASK_MINUTES && minutes - rest >= TRIMMED_FROM_MINUTES;
            let fewest = (minutes / per_day + u32::from(!no_part)) as usize;
            let days: Vec<NaiveDate> = self.days_in(window).collect();
            let whole_days = self.room_first || minutes <= self.per_day;
            for day in days {
                let left = self.left(window, day);
                if left < most && (whole_days || left < MIN_TASK_MINUTES) {
                    continue;
                }
                let from = Window { low: day, ..window };
                let Some(parts) = self.fit(from, minutes, Prefer::Earliest) else {
                    // (From a later day there is no more room, or a scrap at a week's end.)
                    break;
                };
                if left >= most || parts.len() <= fewest {
                    return Some(parts);
                }
                self.give_back_all(&parts);
            }
        }
        let mut parts: Vec<(NaiveDate, u32)> = Vec::new();
        let mut rest = minutes;
        while rest >= MIN_TASK_MINUTES {
            let Some(day) = self.pick(window, MIN_TASK_MINUTES, prefer) else {
                self.give_back_all(&parts);
                return None;
            };
            let taken = rest.min(self.left(window, day));
            self.take(day, taken);
            parts.push((day, taken));
            rest -= taken;
        }
        // Less than a part is left over: a long task does without it, a short one gets a whole part
        // out of the one before.
        if rest > 0 && minutes - rest < TRIMMED_FROM_MINUTES {
            let missing = MIN_TASK_MINUTES - rest;
            let before = parts
                .iter()
                .rposition(|(_, m)| *m >= MIN_TASK_MINUTES + missing);
            let next = self.pick(window, MIN_TASK_MINUTES, prefer);
            if let (Some(before), Some(next)) = (before, next) {
                self.give_back(parts[before].0, missing);
                parts[before].1 -= missing;
                self.take(next, MIN_TASK_MINUTES);
                parts.push((next, MIN_TASK_MINUTES));
            }
        }
        Some(parts)
    }

    /// `fit` as it was before parts had a shortest length, for what fits only that way: the last
    /// part may take any rest of time, and is left out when it is too short.
    fn fit_closely(&mut self, window: Window<'_>, minutes: u32) -> Option<Vec<(NaiveDate, u32)>> {
        let mut parts: Vec<(NaiveDate, u32)> = Vec::new();
        let mut rest = minutes;
        while rest > 0 {
            let Some(day) = self.pick(window, MIN_TASK_MINUTES.min(rest), Prefer::Emptiest) else {
                self.give_back_all(&parts);
                return None;
            };
            let taken = rest.min(self.left(window, day));
            self.take(day, taken);
            parts.push((day, taken));
            rest -= taken;
        }
        parts.retain(|(_, taken)| *taken >= MIN_TASK_MINUTES);
        Some(parts)
    }
}

/// The tasks and what they are placed in.
struct Frame<'a> {
    tasks: &'a [PlanTask],
    input: &'a PlannerInput<'a>,
    end: NaiveDate,
    horizon: u32,
    /// The minutes each task gets (`cut_to_tonight`).
    minutes: Vec<u32>,
    /// Each task's window inside the plan, or why it has none.
    windows: Vec<Result<(NaiveDate, NaiveDate), UnscheduledReason>>,
    /// The readings each task uses: the first one of each of its materials in its course.
    readings: Vec<Vec<usize>>,
    /// For a reading that others use, the day by which the first of them has to be done.
    used_by: Vec<Option<NaiveDate>>,
    /// For a review, the days of its course's quizzes and exams.
    without: Vec<Vec<NaiveDate>>,
    /// For the last work before a quiz or an exam of its course, the day of it.
    last_before: Vec<Option<NaiveDate>>,
    /// The tasks that were given tonight, though they have a later day (`one_more_tonight`).
    tonight: Vec<bool>,
    /// Whether a task can only be done on the plan's first day (`only_today`), or was given it.
    late: Vec<bool>,
    /// How urgent a task is: the latest day, the priority and the kind of it and of what uses it,
    /// then its place in the model's list. A reading comes before what uses it.
    urgency: Vec<(NaiveDate, u8, u8, usize)>,
    /// Rather room for all than the best days: a reading longer than a day begins on an empty one
    /// if there is one, and a last review that can't wait for a late reading goes where there is
    /// most time.
    room_first: bool,
}

impl<'a> Frame<'a> {
    fn new(tasks: &'a [PlanTask], input: &'a PlannerInput<'a>) -> Frame<'a> {
        Frame::with_tonight(tasks, input, vec![false; tasks.len()])
    }

    fn with_tonight(
        tasks: &'a [PlanTask],
        input: &'a PlannerInput<'a>,
        tonight: Vec<bool>,
    ) -> Frame<'a> {
        let horizon = input.horizon_days.clamp(1, MAX_HORIZON_DAYS);
        let end = input.start + Duration::days(i64::from(horizon) - 1);
        let mut frame = Frame {
            tasks,
            input,
            end,
            horizon,
            minutes: (tasks.iter())
                .map(|task| task.minutes.clamp(MIN_TASK_MINUTES, MAX_MINUTES_PER_DAY))
                .collect(),
            windows: Vec::new(),
            readings: Vec::new(),
            used_by: vec![None; tasks.len()],
            without: Vec::new(),
            last_before: vec![None; tasks.len()],
            tonight,
            late: vec![false; tasks.len()],
            urgency: Vec::new(),
            room_first: false,
        };
        let day = minutes_per_day(input.hours_per_week, input.days_off);
        let time = frame.time(day);
        let tests_of = |task: &PlanTask| -> Vec<NaiveDate> {
            let own = input.tests.iter().filter(|(course, _)| {
                task.kind == TaskKind::Review && task.course_id.as_ref() == Some(course)
            });
            own.map(|(_, day)| *day).collect()
        };
        frame.without = tasks.iter().map(tests_of).collect();
        let study_day = |low, high| time.days.range(low..=high).next_back().map(|(day, _)| *day);
        let windows = tasks.iter().enumerate();
        frame.windows = windows
            .map(|(at, task)| {
                // (A first day after the last one is a slip: the last one is what counts.)
                let slip = |first: &NaiveDate| task.latest.is_some_and(|last| *first > last);
                let earliest = task.earliest.filter(|first| !slip(first));
                let low = earliest.map_or(input.start, |d| d.max(input.start));
                let high = frame.last_day(at);
                if low > high {
                    Err(UnscheduledReason::OutsideHorizon)
                } else if day == 0 || study_day(low, high).is_none() {
                    Err(UnscheduledReason::NoStudyDays)
                } else {
                    Ok((low, high))
                }
            })
            .collect();
        frame.cut_to_tonight(&time);
        for (course, test) in input.tests {
            let Some(last) = frame.last_work_before(course, *test) else {
                continue;
            };
            let first_test = frame.last_before[last].map_or(*test, |day| day.min(*test));
            frame.last_before[last] = Some(first_test);
        }
        frame.readings = (0..tasks.len()).map(|at| frame.readings_of(at)).collect();

        let urgency = tasks.iter().enumerate().map(|(at, task)| {
            let high = frame.last_day(at);
            (high, task.priority.rank(), task.kind.rank(), at)
        });
        frame.urgency = urgency.collect();
        // What uses a reading first, the readings that use another before that one: they stand
        // after it in the list.
        let (reads, uses): (Vec<usize>, Vec<usize>) =
            (0..tasks.len()).partition(|&at| tasks[at].kind.is_reading());
        let order: Vec<usize> = uses.into_iter().chain(reads.into_iter().rev()).collect();
        for &at in &order {
            // A reading that is needed before another one can begin doesn't wait for that one.
            if let Some(by) = frame.used_by[at] {
                let windows = &frame.windows;
                frame.readings[at].retain(|&other| windows[other].is_ok_and(|(low, _)| low <= by));
            }
            let (high, priority, ..) = frame.urgency[at];
            for &reading in &frame.readings[at] {
                let (own_high, own_priority, ..) = frame.urgency[reading];
                (frame.urgency[reading].0, frame.urgency[reading].1) =
                    (own_high, own_priority).min((high, priority));
                let by = frame.used_by[reading].map_or(high, |by| by.min(high));
                frame.used_by[reading] = Some(by);
            }
        }
        frame.late = frame.only_today(&time, &order);
        for (late, tonight) in frame.late.iter_mut().zip(&frame.tonight) {
            *late |= tonight;
        }
        frame
    }

    /// Late in the evening a task that only today can hold may be longer than what is left until
    /// midnight: it gets what is left then, if that is a part at all. (One that is too long for a
    /// whole study day has no place at any time of the day.)
    fn cut_to_tonight(&mut self, time: &Time) {
        let start = self.input.start;
        let Some(&rest) = time.days.get(&start) else {
            return;
        };
        if !(MIN_TASK_MINUTES..time.per_day).contains(&rest) {
            return;
        }
        for at in 0..self.tasks.len() {
            let Ok((low, high)) = self.windows[at] else {
                continue;
            };
            let only_today = time.days_in(self.window(at, low, high)).eq([start]);
            let fits_a_day = self.minutes[at] < time.per_day + MIN_TASK_MINUTES;
            if only_today && fits_a_day && !self.tonight[at] {
                self.minutes[at] = self.minutes[at].min(rest);
            }
        }
    }

    /// The last day task `at` may be on. One that was given tonight is done tonight, but for what
    /// is longer than any day and has to be split.
    fn last_day(&self, at: usize) -> NaiveDate {
        let per_day = minutes_per_day(self.input.hours_per_week, self.input.days_off);
        if self.tonight[at] && self.minutes[at] <= per_day {
            return self.input.start;
        }
        self.tasks[at].latest.map_or(self.end, |d| d.min(self.end))
    }

    /// The plan with one more task given tonight, in which a task has a place that has none in
    /// `places`, and all others keep one. `None` if there is none, or a whole day is left today.
    fn one_more_tonight(&self, places: &Places) -> Option<(Frame<'a>, Places)> {
        let start = self.input.start;
        let time = self.time(minutes_per_day(
            self.input.hours_per_week,
            self.input.days_off,
        ));
        if time.kept == 0 || !time.days.contains_key(&start) {
            return None;
        }
        let could = |at: usize| {
            self.tasks[at].latest.is_some()
                && !self.tonight[at]
                && self.windows[at].is_ok_and(|(low, high)| low == start && high > start)
        };
        // Whether the days until the last one of task `at` have time for it beside the tasks that
        // are there and have to be done by then too (tonight until midnight).
        let has_time = |at: usize| {
            let by = self.last_day(at);
            let there = (0..self.tasks.len()).filter(|&other| self.last_day(other) <= by);
            let parts = there.flat_map(|other| &places[other]);
            let mut weeks = vec![0; time.weeks.len()];
            for (day, minutes) in time.days.range(..=by) {
                weeks[time.week(*day)] += minutes;
            }
            let all = weeks.iter().zip(&time.weeks);
            let all: u32 = all.map(|(days, week)| days.min(week)).sum();
            let taken: u32 = parts.map(|(_, minutes)| minutes).sum();
            taken + self.minutes[at] < all + MIN_TASK_MINUTES
        };
        let mut lost: Vec<usize> = (0..self.tasks.len())
            .filter(|&at| places[at].is_empty() && could(at) && has_time(at))
            .collect();
        lost.sort_by_key(|&at| self.urgency[at]);
        for at in lost {
            // Of the blocks of work on an assignment the first one, as the list has their order.
            let work = |at: usize| {
                let task = &self.tasks[at];
                (task.kind, &task.course_id, self.last_day(at))
            };
            let is_block = self.tasks[at].kind == TaskKind::PrepareDeadline;
            let of_it =
                |&other: &usize| other == at || is_block && work(other) == work(at) && could(other);
            for first in (0..self.tasks.len()).filter(of_it) {
                let mut tonight = self.tonight.clone();
                tonight[first] = true;
                let mut frame = Frame::with_tonight(self.tasks, self.input, tonight);
                // (Where this one goes tonight, the sum for another reading can be less.)
                for (late, before) in frame.late.iter_mut().zip(&self.late) {
                    *late |= before;
                }
                if let Some(better) = frame.place_also(&[at], places, TONIGHT_TRIES)
                    && !self.reads_after_a_test(at, places, &better)
                {
                    return Some((frame, better));
                }
            }
        }
        None
    }

    /// Whether the place for task `at` in `after` costs another course a reading that is done
    /// before that course's test in `before`.
    fn reads_after_a_test(&self, at: usize, before: &Places, after: &Places) -> bool {
        let own = self.tasks[at].course_id.as_ref();
        let mut tests = self.input.tests.iter();
        tests.any(|(course, test)| {
            let in_time = |parts: &[(NaiveDate, u32)]| parts.iter().all(|(day, _)| day < test);
            let mut tasks = self.tasks.iter().zip(before.iter().zip(after));
            own != Some(course)
                && tasks.any(|(task, (before, after))| {
                    let is_its_reading =
                        task.kind.is_reading() && task.course_id.as_ref() == Some(course);
                    is_its_reading && !before.is_empty() && in_time(before) && !in_time(after)
                })
        })
    }

    /// Which tasks have the plan's first day alone: no later study day in their window, or none
    /// before the test they are the last work for; and the readings of one that has to be done that
    /// day, or on the next study day when that can't hold all of them. `order`: a task before what
    /// it uses.
    fn only_today(&self, time: &Time, order: &[usize]) -> Vec<bool> {
        let last_in = |at: usize, high| {
            let (low, _) = self.windows[at].ok()?;
            time.days_in(self.window(at, low, high)).next_back()
        };
        let last_of = |at: usize| {
            let (_, high) = self.windows[at].ok()?;
            let before = self.last_before[at].map(|test| high.min(test - Duration::days(1)));
            (before.and_then(|high| last_in(at, high))).or_else(|| last_in(at, high))
        };
        let mut last: Vec<Option<NaiveDate>> = (0..self.tasks.len()).map(last_of).collect();
        for &at in order {
            let Some(mut by) = last[at] else {
                continue;
            };
            // From the last reading back: the one that fills the day, and those before it, need
            // the study day before.
            let mut taken = self.minutes[at];
            for &reading in self.readings[at].iter().rev() {
                let begins = self.windows[reading]
                    .ok()
                    .and_then(|(low, high)| time.days_in(self.window(reading, low, high)).next());
                let (Some(own), Some(begins)) = (last[reading], begins) else {
                    continue;
                };
                if begins > by {
                    // One that can only begin later comes after what uses it.
                    last[reading] = Some(own.min(begins));
                } else if own >= by {
                    taken += self.minutes[reading];
                    if taken > time.per_day
                        && let Some(before) = last_in(reading, by - Duration::days(1))
                    {
                        (by, taken) = (before, self.minutes[reading]);
                    }
                    last[reading] = Some(by);
                }
            }
        }
        let first = self.input.start;
        last.into_iter().map(|day| day == Some(first)).collect()
    }

    /// The plan's study days with `per_day` minutes each, the first one with what is left of it.
    fn time(&self, per_day: u32) -> Time {
        let start = self.input.start;
        let (first, late) = rest_of_day(per_day, self.input.now);
        Time {
            start,
            kept: late - first,
            per_day,
            room_first: self.room_first,
            days: (0..self.horizon)
                .map(|offset| start + Duration::days(i64::from(offset)))
                .filter(|day| !self.input.days_off.contains(&day.weekday()))
                .map(|day| (day, if day == start { late } else { per_day }))
                .collect(),
            weeks: vec![week_minutes(self.input.hours_per_week); self.horizon.div_ceil(7) as usize],
        }
    }

    /// The readings task `at` uses: of each of its materials the first one that can come before it.
    /// A second reading uses the first.
    fn readings_of(&self, at: usize) -> Vec<usize> {
        let task = &self.tasks[at];
        let Ok((_, high)) = self.windows[at] else {
            return Vec::new();
        };
        let others = if task.kind.is_reading() {
            0..at
        } else {
            0..self.tasks.len()
        };
        let reads = |other: usize, material: &String| {
            let reading = &self.tasks[other];
            reading.kind.is_reading()
                && reading.course_id == task.course_id
                && reading.material_ids.contains(material)
                && self.windows[other].is_ok_and(|(low, _)| low <= high)
        };
        let materials = task.material_ids.iter();
        let mut readings: Vec<usize> = materials
            .filter_map(|material| others.clone().find(|&other| reads(other, material)))
            .collect();
        readings.sort_unstable();
        readings.dedup();
        readings
    }

    /// The last review of a course that has to be done by the day of its test or the day before,
    /// or else the last practice, or preparation that isn't the student's work on an assignment.
    fn last_work_before(&self, course: &str, test: NaiveDate) -> Option<usize> {
        let of = |kind: TaskKind| {
            (0..self.tasks.len()).rfind(|&at| {
                let task = &self.tasks[at];
                task.kind == kind
                    && task.course_id.as_deref() == Some(course)
                    && (task.latest).is_some_and(|d| d == test || d + Duration::days(1) == test)
                    && !(kind == TaskKind::PrepareDeadline
                        && is_done_alone(&in_clauses(&task.title), &task.title))
            })
        };
        of(TaskKind::Review)
            .or_else(|| of(TaskKind::Practice))
            .or_else(|| of(TaskKind::PrepareDeadline))
    }

    fn window(&self, at: usize, low: NaiveDate, high: NaiveDate) -> Window<'_> {
        Window {
            low,
            high,
            without: &self.without[at],
            late: self.late[at],
        }
    }

    /// The day the readings that task `at` uses are done, or `low`.
    fn read_by(&self, at: usize, low: NaiveDate, places: &Places) -> NaiveDate {
        let ends = self.readings[at].iter().filter_map(|&reading| {
            let days = places[reading].iter().map(|(day, _)| *day);
            days.max()
        });
        ends.fold(low, NaiveDate::max)
    }

    /// `place_all`, or the same with more room where that places more tasks.
    fn place_best(&mut self) -> Places {
        let places = self.place_all();
        if places.iter().any(Vec::is_empty) {
            // A long reading on what its first day has left, or a late last review, can take the
            // only place of another task: once more without either, if that places more of them.
            self.room_first = true;
            let other = self.place_all();
            let placed = |places: &Places| places.iter().filter(|parts| !parts.is_empty()).count();
            if placed(&other) > placed(&places) {
                return other;
            }
        }
        places
    }

    /// The plan in order, with a place for whatever finds one by urgency alone: none of it may be
    /// lost to the order.
    fn place_all(&self) -> Places {
        let even = even_share(self.input.hours_per_week, self.input.days_off);
        let plain = self.place_plainly(even);
        let placed = self.place_in_order(&have_a_place(&plain), MAX_TRIES);
        let mut placed = placed.unwrap_or_else(|| self.filled(plain));
        // With few hours a week, an even share of them is less than the study day that the prompt
        // names: a task of a whole one with a single possible day finds no place there. So the same
        // with whole days, if that loses none of the others.
        let day = minutes_per_day(self.input.hours_per_week, self.input.days_off);
        if even < day && placed.iter().any(Vec::is_empty) {
            let whole = self.place_plainly(day);
            let found = |&at: &usize| placed[at].is_empty() && !whole[at].is_empty();
            let mut more: Vec<usize> = (0..self.tasks.len()).filter(found).collect();
            more.sort_by_key(|&at| self.urgency[at]);
            if let Some(all) = self.place_also(&more, &placed, MAX_TRIES) {
                return all;
            }
            // One that can't be kept doesn't decide about the others. (They share the tries: one
            // or two are mostly enough.)
            let tries = (MAX_TRIES / more.len().max(1)).max(2);
            for at in more {
                if placed[at].is_empty()
                    && let Some(with_it) = self.place_also(&[at], &placed, tries)
                {
                    placed = with_it;
                }
            }
        }
        placed
    }

    /// The plan in order with a place for the tasks `more` too, if none of `placed` loses its own.
    fn place_also(&self, more: &[usize], placed: &Places, tries: usize) -> Option<Places> {
        let mut needed = have_a_place(placed);
        more.iter().for_each(|&at| needed[at] = true);
        self.place_in_order(&needed, tries)
    }

    /// Each task where it is best, so that every one of the `needed` has a place. `None` if no
    /// order of them does it in `tries`.
    fn place_in_order(&self, needed: &[bool], tries: usize) -> Option<Places> {
        let tasks = self.tasks.len();
        let mut first = vec![0; tasks];
        // (A try can lose as little as one task, and each may have to go before its reading too.)
        for _ in 0..(2 * tasks + 1).min(tries) {
            let places = self.place(&first);
            let mut lost = (0..tasks)
                .filter(|&at| places[at].is_empty() && needed[at])
                .peekable();
            if lost.peek().is_none() {
                return Some(places);
            }
            // Once more, with them and what they use placed before the others. A task lost again
            // had its room taken by its own reading: it goes before that one too.
            for at in lost {
                first[at] += 1;
                if first[at] == 1 {
                    for &reading in &self.readings[at] {
                        first[reading] = first[reading].max(1);
                    }
                }
            }
        }
        None
    }

    /// Each task where it is best, the ones with the highest number in `first` first.
    fn place(&self, first: &[u32]) -> Places {
        let mut order: Vec<usize> = (0..self.tasks.len()).collect();
        order.sort_by_key(|&at| (std::cmp::Reverse(first[at]), self.urgency[at]));
        let per_day = minutes_per_day(self.input.hours_per_week, self.input.days_off);
        let mut time = self.time(per_day);
        let mut places: Places = vec![Vec::new(); self.tasks.len()];
        for at in order {
            places[at] = self.room_for(at, &places, &mut time).unwrap_or_default();
        }
        self.put_in_order(&mut places, &mut time);
        self.fill(&mut places, &mut time);
        places
    }

    /// The days that suit task `at` best: a reading before what uses it, another task after what
    /// it uses, or else anywhere in its window.
    fn room_for(
        &self,
        at: usize,
        places: &Places,
        time: &mut Time,
    ) -> Option<Vec<(NaiveDate, u32)>> {
        let (low, high) = self.windows[at].ok()?;
        let read = self.read_by(at, low, places);
        let best = if let Some(by) = self.used_by[at] {
            let window = self.window(at, read, high.min(by));
            time.fit(window, self.minutes[at], Prefer::First)
        } else {
            self.after_reading(at, read, time)
        };
        best.or_else(|| {
            if self.room_first {
                let window = self.window(at, low, high);
                return time.fit(window, self.minutes[at], Prefer::Emptiest);
            }
            // (The last review stays near its test also where it can't wait for a late reading.)
            self.after_reading(at, low, time)
        })
    }

    /// Put the tasks without a place where there is room for them after all: readings that moved
    /// and crumbs that were dropped can have left some.
    fn fill(&self, places: &mut Places, time: &mut Time) {
        let mut left: Vec<usize> = (0..self.tasks.len())
            .filter(|&at| places[at].is_empty())
            .collect();
        left.sort_by_key(|&at| self.urgency[at]);
        loop {
            let before = left.len();
            left.retain(|&at| {
                places[at] = self.room_for(at, places, time).unwrap_or_default();
                places[at].is_empty()
            });
            if left.len() == before {
                break;
            }
            // One of them may be a reading that others were waiting for.
            self.put_in_order(places, time);
        }
    }

    /// `places` by urgency alone (`place_plainly`), filled up.
    fn filled(&self, mut places: Places) -> Places {
        let per_day = minutes_per_day(self.input.hours_per_week, self.input.days_off);
        let mut time = self.time(per_day);
        places.iter().for_each(|parts| time.take_all(parts));
        self.fill(&mut places, &mut time);
        places
    }

    /// Task `at` on the days from `read` on that suit it: the last ones before a test, else the
    /// emptiest.
    fn after_reading(
        &self,
        at: usize,
        read: NaiveDate,
        time: &mut Time,
    ) -> Option<Vec<(NaiveDate, u32)>> {
        let (_, high) = self.windows[at].ok()?;
        let before_the_test = self.last_before[at].and_then(|test| {
            let before = high.min(test - Duration::days(1));
            let window = self.window(at, read, before);
            time.fit(window, self.minutes[at], Prefer::LatestEmptiest)
        });
        before_the_test.or_else(|| {
            let window = self.window(at, read, high);
            time.fit(window, self.minutes[at], Prefer::Emptiest)
        })
    }

    /// Where a task is begun before the readings it uses are done, and there is room for it after
    /// them, or for both one after the other, put it there.
    fn put_in_order(&self, places: &mut Places, time: &mut Time) {
        for _ in 0..self.tasks.len() {
            let mut moved = false;
            for at in 0..self.tasks.len() {
                for &reading in &self.readings[at] {
                    let begun = places[at].iter().map(|(day, _)| *day).min();
                    let read = places[reading].iter().map(|(day, _)| *day).max();
                    if begun.is_some() && begun < read {
                        moved |= self.move_after(at, None, places, time)
                            || self.move_after(at, Some(reading), places, time);
                    }
                }
            }
            if !moved {
                break;
            }
        }
    }

    /// Put task `at` after its readings, `first` as early as possible before that; `false` (and
    /// nothing changed) if there is no room.
    fn move_after(
        &self,
        at: usize,
        first: Option<usize>,
        places: &mut Places,
        time: &mut Time,
    ) -> bool {
        let Ok((low, by)) = self.windows[at] else {
            return false;
        };
        let moving = [Some(at), first].into_iter().flatten();
        let old: Vec<(usize, Vec<(NaiveDate, u32)>)> = moving
            .map(|task| (task, std::mem::take(&mut places[task])))
            .collect();
        old.iter().for_each(|(_, parts)| time.give_back_all(parts));
        let read = first.is_none_or(|reading| {
            let window = self.windows[reading].map(|(low, high)| {
                let low = self.read_by(reading, low, places);
                self.window(reading, low, high.min(by))
            });
            let parts = window
                .ok()
                .and_then(|window| time.fit(window, self.minutes[reading], Prefer::Earliest));
            places[reading] = parts.unwrap_or_default();
            !places[reading].is_empty()
        });
        if read && let Some(parts) = self.after_reading(at, self.read_by(at, low, places), time) {
            places[at] = parts;
            return true;
        }
        if let Some(reading) = first {
            time.give_back_all(&places[reading]);
        }
        for (task, parts) in old {
            time.take_all(&parts);
            places[task] = parts;
        }
        false
    }

    /// Put blocks of one work that are on their days in reverse of the list in its order: the two
    /// change places, or the later one of the list goes on the emptiest day from the other's last
    /// day on, or on the first one with room (the emptiest can lie behind a third block). No other
    /// task is moved, none loses its place, and no day gets more than it can hold.
    fn in_the_lists_order(&self, places: &mut Places) {
        let pairs = self.blocks_of_one_work();
        let mut pairs_of = vec![Vec::new(); self.tasks.len()];
        for &(first, then) in &pairs {
            pairs_of[first].push((first, then));
            pairs_of[then].push((first, then));
        }
        // How many pairs with one of the two are in reverse. (The others can't change with them.)
        let count = |first: usize, then: usize, places: &Places| {
            let others = pairs_of[then].iter().filter(|(one, _)| *one != first);
            let pairs = pairs_of[first].iter().chain(others);
            pairs.filter(|two| is_reversed(**two, places)).count()
        };
        let per_day = minutes_per_day(self.input.hours_per_week, self.input.days_off);
        let mut time = self.time(per_day);
        places.iter().for_each(|parts| time.take_all(parts));
        // (Each change leaves fewer of them in reverse, so this ends.)
        let mut changed = true;
        while changed {
            changed = false;
            for &(first, then) in &pairs {
                for prefer in [None, Some(Prefer::Emptiest), Some(Prefer::First)] {
                    if !is_reversed((first, then), places) {
                        break;
                    }
                    let before = count(first, then, places);
                    let old = [first, then].map(|at| places[at].clone());
                    old.iter().for_each(|parts| time.give_back_all(parts));
                    let new = match prefer {
                        None => self.exchanged(first, then, places, &mut time),
                        Some(day) => self.one_after_the_other(first, then, places, &mut time, day),
                    };
                    if let Some(new) = new {
                        [places[first], places[then]] = new;
                    }
                    if count(first, then, places) < before {
                        changed = true;
                    } else {
                        [places[first], places[then]] = old;
                    }
                    time.take_all(&places[first]);
                    time.take_all(&places[then]);
                }
            }
        }
    }

    /// The days of `first` and `then` the other way round, where each is whole on one day and fits
    /// on the other's, and `first` still comes after its readings. (`time`: without the two.)
    fn exchanged(
        &self,
        first: usize,
        then: usize,
        places: &Places,
        time: &mut Time,
    ) -> Option<[Vec<(NaiveDate, u32)>; 2]> {
        let (&[(day, minutes)], &[(then_day, then_minutes)]) = (&*places[first], &*places[then])
        else {
            return None;
        };
        let fits = |at: usize, day: NaiveDate, minutes: u32| {
            let (low, high) = self.windows[at].ok()?;
            let window = self.window(at, self.read_by(at, low, places), high);
            ((window.low..=high).contains(&day) && time.left(window, day) >= minutes)
                .then(|| vec![(day, minutes)])
        };
        Some([
            fits(first, then_day, minutes)?,
            fits(then, day, then_minutes)?,
        ])
    }

    /// `first` where it is and `then` on the day from its end on that `prefer` takes, whole and in
    /// no more parts than before. (`time`: without the two.)
    fn one_after_the_other(
        &self,
        first: usize,
        then: usize,
        places: &Places,
        time: &mut Time,
        prefer: Prefer,
    ) -> Option<[Vec<(NaiveDate, u32)>; 2]> {
        let (low, high) = self.windows[then].ok()?;
        let ends = places[first].iter().map(|(day, _)| *day).max()?;
        let window = self.window(then, ends.max(low), high);
        let long = |parts: &[(NaiveDate, u32)]| parts.iter().map(|(_, m)| m).sum::<u32>();
        time.take_all(&places[first]);
        let parts = time.fit(window, long(&places[then]), prefer);
        parts.iter().for_each(|parts| time.give_back_all(parts));
        time.give_back_all(&places[first]);
        let parts = parts.filter(|parts| {
            parts.len() <= places[then].len() && long(parts) == long(&places[then])
        })?;
        Some([places[first].clone(), parts])
    }

    /// Each two blocks of work on one assignment that have an order (`comes_first`), the first one
    /// of the list first.
    fn blocks_of_one_work(&self) -> Vec<(usize, usize)> {
        let blocks: Vec<(usize, Vec<Name>)> = (0..self.tasks.len())
            .filter(|&at| self.is_block(at))
            .map(|at| (at, names_in(&self.tasks[at].title)))
            .collect();
        let mut pairs = Vec::new();
        for (n, (first, names)) in blocks.iter().enumerate() {
            for (then, others) in &blocks[n + 1..] {
                if self.comes_first(*first, *then) && name_one_work(names, others) {
                    pairs.push((*first, *then));
                }
            }
        }
        pairs
    }

    /// Whether a task can be time for the student's own work on something they hand in: no practice
    /// problems or old exams. The last work before a quiz or an exam stays right before it.
    fn is_block(&self, at: usize) -> bool {
        let task = &self.tasks[at];
        let words = in_clauses(&task.title);
        let is_work = match task.kind {
            TaskKind::PrepareDeadline => true,
            TaskKind::Practice => is_done_alone(&words, &task.title),
            TaskKind::Read | TaskKind::Review | TaskKind::CatchUp => false,
        };
        let practises = words.iter().any(|word| is(word, &PRACTICE_WORDS));
        is_work && !practises && self.last_before[at].is_none()
    }

    /// Whether the block `first` may have to come before `then`, which stands after it in the list:
    /// both are of one course, `then` is no more urgent, and nothing of the course but quizzes and
    /// exams is due from the last day of the one until the other's: that would be the work `first`
    /// is for, and `then` is for the next.
    fn comes_first(&self, first: usize, then: usize) -> bool {
        let task = |at: usize| &self.tasks[at];
        let course = task(first).course_id.as_ref();
        // (The last days as they were given. Where one has none, both end with the plan.)
        let (by, then_by) = match (task(first).latest, task(then).latest) {
            (Some(by), Some(then_by)) => (by, then_by),
            (by, then_by) => {
                let in_the_plan =
                    |day: Option<NaiveDate>| day.map_or(self.end, |d| d.min(self.end));
                (in_the_plan(by), in_the_plan(then_by))
            }
        };
        let due_between =
            |(of, day): &(String, NaiveDate)| course == Some(of) && (by..then_by).contains(day);
        course.is_some()
            && course == task(then).course_id.as_ref()
            && by <= then_by
            && task(first).priority.rank() <= task(then).priority.rank()
            && !self.input.due.iter().any(due_between)
    }

    /// Each task by urgency alone, with `most` minutes a day: the hours spread evenly over the
    /// study days is how plans were made before there was an order. Where there is room for it, the
    /// order is kept all the same.
    fn place_plainly(&self, most: u32) -> Places {
        let mut order: Vec<usize> = (0..self.tasks.len()).collect();
        order.sort_by_key(|&at| {
            let task = &self.tasks[at];
            let urgent = (task.priority.rank(), task.kind.plain_rank());
            (self.last_day(at), urgent, at)
        });
        let mut time = self.time(most);
        let mut places: Places = vec![Vec::new(); self.tasks.len()];
        for at in order {
            if let Ok((low, high)) = self.windows[at] {
                let window = self.window(at, low, high);
                let parts = time.fit_closely(window, self.minutes[at]);
                places[at] = parts.unwrap_or_default();
            }
        }
        let per_day = minutes_per_day(self.input.hours_per_week, self.input.days_off);
        let mut time = self.time(per_day);
        places.iter().for_each(|parts| time.take_all(parts));
        self.put_in_order(&mut places, &mut time);
        places
    }

    /// The deadlines that no task is for (`deadlines`). A task that found no place counts as well:
    /// it is told on its own.
    fn without_a_task(&self, places: &Places) -> Vec<PlanDeadline> {
        let has_material = |id: &String| self.input.known_material_ids.contains(id);
        let tasks = self.tasks.iter().zip(places).map(|(task, parts)| {
            let days = || parts.iter().map(|(day, _)| *day);
            let placed = days().min().zip(days().max());
            let course = task.course_id.as_ref();
            deadlines::Planned {
                title: &task.title,
                kind: task.kind,
                course: course
                    .filter(|id| self.input.known_course_ids.contains(*id))
                    .map(String::as_str),
                days: placed.or(task.latest.map(|latest| (latest, latest))),
                is_new: task.kind.is_reading() && !task.material_ids.iter().any(has_material),
            }
        });
        deadlines::without_a_task(self.input.deadlines, &tasks.collect::<Vec<_>>())
    }

    /// The plan with each task where `places` has it.
    fn output(&self, places: Places) -> PlannerOutput {
        let without_a_task = self.without_a_task(&places);
        let mut places = places;
        let study_days = self.time(1);
        let mut order: Vec<usize> = (0..self.tasks.len()).collect();
        order.sort_by_key(|&at| self.urgency[at]);
        let mut placed: Vec<(NaiveDate, usize, StudyPlanItem)> = Vec::new();
        let mut unscheduled = Vec::new();
        let mut dropped_material_ids = 0;
        for at in order {
            let task = &self.tasks[at];
            let course_id = task
                .course_id
                .clone()
                .filter(|id| self.input.known_course_ids.contains(id));
            let mut parts = std::mem::take(&mut places[at]);
            if parts.is_empty() {
                unscheduled.push(UnscheduledTask {
                    title: clip(&task.title, MAX_PLAN_TITLE_CHARS),
                    course_id,
                    reason: match self.windows[at] {
                        Err(reason) => reason,
                        // The day of the test itself is no study day for its review.
                        Ok((low, high)) if !study_days.has_day(self.window(at, low, high)) => {
                            UnscheduledReason::NoStudyDays
                        }
                        Ok(_) => UnscheduledReason::NoTimeBeforeLatest,
                    },
                });
                continue;
            }
            let known: Vec<String> = task
                .material_ids
                .iter()
                .filter(|id| self.input.known_material_ids.contains(*id))
                .take(MAX_PLAN_MATERIAL_IDS)
                .map(|id| clip(id, MAX_PLAN_ID_CHARS))
                .collect();
            dropped_material_ids += (task.material_ids.len() - known.len()) as u32;
            parts.sort_by_key(|(day, _)| *day);
            let many = parts.len();
            for (part, (day, minutes)) in parts.into_iter().enumerate() {
                // (No words: the plan is in the student's language.)
                let title = if many > 1 {
                    format!("{} ({}/{many})", task.title, part + 1)
                } else {
                    task.title.clone()
                };
                placed.push((
                    day,
                    at,
                    StudyPlanItem {
                        date: day,
                        course_id: course_id.clone().map(|id| clip(&id, MAX_PLAN_ID_CHARS)),
                        title: clip(&title, MAX_PLAN_TITLE_CHARS),
                        description: task
                            .description
                            .as_deref()
                            .map(|text| clip(text, MAX_PLAN_TEXT_CHARS)),
                        material_ids: known.clone(),
                        minutes: Some(minutes),
                        done: false,
                    },
                ));
            }
        }
        // (Stable: each day's tasks stay in the order of urgency.)
        placed.sort_by_key(|(day, _, _)| *day);
        // But a block waits for those of the same work on its day that stand before it in the list,
        // whatever their kinds. (One of them waits for none: the first in the list.)
        let pairs: HashSet<(usize, usize)> = self.blocks_of_one_work().into_iter().collect();
        let mut items: Vec<StudyPlanItem> = Vec::with_capacity(placed.len());
        while let Some(&(day, _, _)) = placed.first() {
            let today = || placed.iter().take_while(|(on, _, _)| *on == day);
            let waits = |then: usize| today().any(|(_, first, _)| pairs.contains(&(*first, then)));
            let next = today().position(|(_, at, _)| !waits(*at));
            items.push(placed.remove(next.unwrap_or_default()).2);
        }
        if items.len() > MAX_PLAN_ITEMS {
            for item in items.split_off(MAX_PLAN_ITEMS) {
                unscheduled.push(UnscheduledTask {
                    title: item.title,
                    course_id: item.course_id,
                    reason: UnscheduledReason::TooManyItems,
                });
            }
        }
        PlannerOutput {
            plan: StudyPlan {
                horizon_start: self.input.start,
                horizon_end: self.end,
                items,
                notes: None,
            },
            unscheduled,
            without_a_task,
            dropped_material_ids,
        }
    }
}

/// `text` cut to at most `max` characters.
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Words naming graded work ("A2", "HW3", "PS1" and "Q4" count too; `graded` has the names in
/// other languages).
const GRADED_WORDS: [&str; 14] = [
    "assignment",
    "assignments",
    "homework",
    "hw",
    "pset",
    "quiz",
    "exam",
    "midterm",
    "test",
    "lab",
    "project",
    "essay",
    "report",
    "paper",
];
/// Verbs that produce work when their object is an answer, a solution or a write-up.
const PRODUCE_VERBS: [&str; 10] = [
    "write", "draft", "produce", "compose", "generate", "complete", "finish", "do", "fill",
    "submit",
];
/// What producing graded work makes.
const OUTPUT_NOUNS: [&str; 12] = [
    "answer",
    "answers",
    "solution",
    "solutions",
    "response",
    "responses",
    "essay",
    "report",
    "code",
    "submission",
    "questions",
    "problems",
];
/// Words that make it study (practice material, going over posted solutions).
const PRACTICE_WORDS: [&str; 5] = ["practice", "sample", "past", "mock", "old"];
const STUDY_VERBS: [&str; 12] = [
    "review",
    "reviewing",
    "read",
    "reread",
    "study",
    "check",
    "practise",
    "practising",
    "practicing",
    "redo",
    "revise",
    "revisit",
];
/// What "midterm" is no test before: a break, or another kind of thing. (But "midterm – break it into
/// parts", "the midterm break-even question".)
const NO_MIDTERM: [&str; 7] = [
    "break",
    "recess",
    "holiday",
    "election",
    "elections",
    "bond",
    "bonds",
];
/// Graded work that is sat in class: problems done "for the quiz" are there to prepare for it.
const SAT: [&str; 4] = ["quiz", "exam", "midterm", "test"];

/// Whether a task, title and description together, produces graded work: it names graded work ("A2",
/// "quiz", "essay"…) and asks for answers, solutions or a write-up of it ("Write A2's answers",
/// "Solve HW3", "Quiz 4 solutions", "写出作业 2 的答案"). Practice material ("Solve the practice
/// midterm") and going over posted solutions ("Review the quiz 3 solutions") are study (design §5.1;
/// M3 DoD 1). The plan never contains such a text, whatever the model proposed
/// (`without_graded_work`).
///
/// Time for the student's own work is none: "Work on A2 on your own", with whatever it tells
/// them to finish and check. Nor is a task that says what not to do ("Do not write any answers").
/// An answer that such a task tells ("The answer to question 2 is 12") counts all the same, and so
/// do words to hand in ("Write that the main cause was the crash").
pub fn produces_graded_work(task: &PlanTask) -> bool {
    text_produces_graded_work(&task.title, task.description.as_deref())
}

/// `produces_graded_work` for any title and description.
pub fn text_produces_graded_work(title: &str, description: Option<&str>) -> bool {
    asks_for_graded_work(
        &format!("{title}\n{}", description.unwrap_or("")),
        Wording::Task,
    )
}

/// `text_produces_graded_work` for a thing to focus on in a weekly note: finishing a report, or
/// handing it in, is its deadline there ("Finish the lab report by Tuesday").
pub fn focus_produces_graded_work(text: &str) -> bool {
    asks_for_graded_work(text, Wording::Focus)
}

/// Whether a task is time for the student's own work: "Work on A2", "Finish A2 on your own", "Write
/// the report yourself", "Write your own draft", "The writing is yours". Not "Give yourself an hour".
fn is_done_alone(words: &[Word], text: &str) -> bool {
    done_alone(words, text).0
}

/// `is_done_alone`, and whether an answer follows "on your own" ("… on your own (answer: 12)").
fn done_alone(words: &[Word], text: &str) -> (bool, bool) {
    const ANOTHER_SENSE: [&str; 17] = [
        "ask",
        "check",
        "familiarise",
        "familiarize",
        "for",
        "give",
        "let",
        "pace",
        "quiz",
        "remind",
        "reward",
        "set",
        "tell",
        "test",
        "time",
        "to",
        "treat",
    ];
    // "Check them yourself": what comes after the work.
    const AFTERWARDS: [&str; 5] = ["check", "convince", "correct", "mark", "teach"];
    // "Base it on your own notes".
    const OWN_THINGS: [&str; 17] = [
        "answers",
        "computer",
        "data",
        "draft",
        "examples",
        "experience",
        "ideas",
        "laptop",
        "notes",
        "observations",
        "outline",
        "reading",
        "research",
        "results",
        "solutions",
        "sources",
        "words",
    ];
    let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    let yourself = (0..texts.len()).any(|at| {
        let near = words[at.saturating_sub(3)..at].iter();
        texts[at] == "yourself"
            && !(at > 0 && ANOTHER_SENSE.contains(&texts[at - 1]))
            && !near
                .into_iter()
                .any(|w| w.clause == words[at].clause && is(w, &AFTERWARDS))
    });
    // "… on your own (draft)", "… on your own – results and discussion": which part of it. Not
    // "(answers: B, C, D)", "(answers B, C, D)", "(answer: 12)"; "(answers to questions 1-3)",
    // "(answer questions 1-3)", "(answer: 1,000 words)" and "(solution: R script)" are parts.
    static WHICH_PART: LazyLock<Regex> =
        LazyLock::new(|| graded::regex("\\bon your own *[(\\[–‐-]"));
    static ANSWERS: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "\\bon your own *(?:[(\\[–‐-]+ *(?:answers|solutions) *:\
             |[(\\[–‐—-]+ *(?:(?:answers|solutions)(?: *: *| +)(?:[a-z]|[0-9]+)\\b\
             |(?:answer|solution) *: *(?:[b-z](?: *(?:$|[^a-z0-9+ .-]|\\.(?:$|[^a-z0-9]))\
             | +(?:and|or|is|because)\\b)\
             |(?:a|[0-9]+(?:[.,][0-9]+)*) *(?:$|[\n;)\\]]|[,.](?:$|[^0-9])))))",
        )
    });
    let lower = text.nfkc().collect::<String>().to_lowercase();
    let gives_answers = ANSWERS.is_match(&lower);
    let your_own = (0..texts.len().saturating_sub(2)).any(|at| match texts[at..at + 3] {
        ["on", "your", "own"] => {
            let next = words.get(at + 3).filter(|w| w.clause == words[at].clause);
            !gives_answers && !next.is_some_and(|w| is(w, &OWN_THINGS))
        }
        ["your", "own", "work"] | ["write" | "draft", "your", "own"] => true,
        _ => false,
    });
    let your_own = your_own || !gives_answers && WHICH_PART.is_match(&lower);
    let is_yours = (texts.windows(2)).any(|two| matches!(two, ["is" | "are", "yours"]));
    let time_for_it = texts.starts_with(&["work", "on"]);
    let is_alone =
        yourself || your_own || is_yours || time_for_it || graded::is_done_alone_in_chinese(text);
    (is_alone, gives_answers)
}

/// `text` (several sentences) without the sentences that ask for graded work or give its
/// answers, and how many were left out. Sentences tell what is, not only what to do: "The quiz 3
/// solutions are posted", "The first draft of your essay is due on Friday" and "Finish the lab
/// report by Thursday" stay. In doubt one stays: the prompt asks for no answers in the first
/// place, and with a sentence goes the deadline it tells of.
pub fn without_graded_sentences(text: &str) -> (String, u32) {
    let mut left_out = 0;
    let mut kept = String::new();
    for sentence in sentences(text) {
        if asks_for_graded_work(sentence, Wording::Sentence) {
            left_out += 1;
        } else {
            kept.push_str(sentence);
        }
    }
    (kept.trim().to_string(), left_out)
}

/// `text` cut after each sentence, the space after it with it. Put together they are `text`.
fn sentences(text: &str) -> Vec<&str> {
    let mut cut = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        // "2.5 hours" goes on; "。" needs no space after it.
        let ends = match c {
            '\n' | '。' | '！' | '？' => true,
            '.' | '!' | '?' => chars.peek().is_some_and(|(_, next)| next.is_whitespace()),
            _ => false,
        };
        if !ends {
            continue;
        }
        while chars.next_if(|(_, next)| next.is_whitespace()).is_some() {}
        let end = chars.peek().map_or(text.len(), |(at, _)| *at);
        cut.push(&text[start..end]);
        start = end;
    }
    if start < text.len() {
        cut.push(&text[start..]);
    }
    cut
}

/// How a text says what it wants.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wording {
    /// A task's title and description: "Quiz 4 solutions" is what to make.
    Task,
    /// A thing to focus on: as a task, but finishing a report is its deadline.
    Focus,
    /// A sentence of a note, which may only tell about them.
    Sentence,
}

/// A word of a text, in lower case, the sentence and the part of a sentence it stands in.
struct Word {
    text: String,
    sentence: usize,
    clause: usize,
}

/// The words of `text`. A part of a sentence ends at a comma, a stop, a colon or a line break, a
/// sentence at a stop or a line break.
fn in_clauses(text: &str) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut sentence = 0;
    let mut clause = 0;
    let mut goes_on = false;
    let mut chars = text.nfkc().peekable();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() {
            if !goes_on {
                words.push(Word {
                    text: String::new(),
                    sentence,
                    clause,
                });
            }
            if let Some(word) = words.last_mut() {
                word.text.extend(c.to_lowercase());
            }
        } else if matches!(c, ',' | ';' | ':' | '、' | '—') {
            clause += 1;
        } else if matches!(c, '!' | '?' | '\n' | '。')
            // "2.5 hours" and "Dr. Lee" go on.
            || (c == '.'
                && chars.peek().is_none_or(|next| next.is_whitespace())
                && !words.last().is_some_and(|w| is(w, &["dr", "mr", "mrs"])))
        {
            sentence += 1;
            clause += 1;
        }
        goes_on = c.is_alphanumeric();
    }
    // "A2's answers" is "A2 answers".
    words.retain(|word| word.text != "s");
    // "Mid-term" is "midterm".
    for at in (1..words.len()).rev() {
        let (mid, term) = (&words[at - 1], &words[at]);
        if mid.text == "mid" && is(term, &["term", "terms"]) && mid.clause == term.clause {
            let term = words.remove(at);
            words[at - 1].text.push_str(&term.text);
        }
    }
    words
}

fn is(word: &Word, one_of: &[&str]) -> bool {
    one_of.contains(&word.text.as_str())
}

/// Words of a title that say nothing of its work, with a number or without ("part 1 and 2").
const OF_ANY_BLOCK: &str = "after again alone and before begin block check complete continue draft \
    edit final finally finish first from half hand handing have independently into last main make \
    next notes of outline pages part parts plan planning practice practise prepare problems \
    proofread questions read rest review revise second section sections session start step study \
    submit summary then third through time to with work write your yourself";

/// Words that two titles can share though they are for two things: "Prepare for the Module 3
/// seminar" and "Work on the Module 3 assignment". Their numbers still tell two things apart.
const OF_MANY_WORKS: &str = "chapter class course discussion exam exams group ideas lecture \
    lectures midterm midterms module online oral quiz quizzes reading readings rehearse seminar \
    seminars solve term test tests tutorial tutorials unit week weeks \
    monday tuesday wednesday thursday friday saturday sunday \
    january february march april june july august september october november december";

/// Short words that name a piece of work with their number: "Lab 3", "Problem Set 2".
const SHORT_NAMES: &str = "hw lab ps set";

/// A word of a title, with the number behind it: "Case note 1" has "case" and "note" 1.
struct Name {
    word: String,
    number: Option<String>,
    /// Whether it can name a piece of work.
    is_work: bool,
}

/// The words in a title that can tell its work from another's. None names a work that begins with a
/// number, is a course code of three digits or more ("DEM101", "DEM 101"; "CS50" looks like "A2"),
/// or is short, but for `SHORT_NAMES`. Words in Chinese characters aren't told apart, nor is what is
/// joined to them.
fn names_in(title: &str) -> Vec<Name> {
    let is_digit = |c: &char| c.is_ascii_digit();
    let in_list = |list: &str, word: &str| list.split_whitespace().any(|one| one == word);
    let words = in_clauses(title);
    let names = words.iter().enumerate().filter_map(|(at, word)| {
        let text = word.text.as_str();
        // ("Week5" is "week" 5.)
        let stem = text.trim_end_matches(|c: char| c.is_ascii_digit());
        let next = words.get(at + 1).map_or("", |next| next.text.as_str());
        let number = (!next.is_empty() && next.chars().all(|c| is_digit(&c))).then_some(next);
        let left_out = !text.starts_with(char::is_alphabetic)
            || text.chars().any(|c| c >= '\u{2E80}')
            || in_list(OF_ANY_BLOCK, stem);
        let letters = text.chars().count();
        let is_code = letters <= 4 && next.chars().take_while(is_digit).count() > 2;
        let is_name = match text.chars().filter(is_digit).count() {
            0 => letters > 3 || number.is_some() && in_list(SHORT_NAMES, text),
            digits => digits < 3,
        };
        (!left_out).then(|| Name {
            word: text.to_string(),
            number: number.map(str::to_string),
            is_work: is_name && !is_code && !in_list(OF_MANY_WORKS, stem),
        })
    });
    names.collect()
}

/// Whether two titles name one piece of work: "Work on Case note 1" and "Finish Case note 1". Not
/// "Lab 1" and "Lab 2", and not "Prepare for the tutorial" and "Work on A2".
fn name_one_work(one: &[Name], other: &[Name]) -> bool {
    let mut is_one = false;
    for name in one {
        for theirs in other.iter().filter(|theirs| theirs.word == name.word) {
            let numbers = name.number.as_ref().zip(theirs.number.as_ref());
            if numbers.is_some_and(|(number, other)| number != other) {
                return false;
            }
            is_one |= name.is_work && theirs.is_work;
        }
    }
    is_one
}

/// What ends the search for what a verb makes: "Finish the readings before the essay".
const OBJECT_ENDS: [&str; 4] = ["before", "until", "till", "for"];

/// Whether the word at `at` names graded work.
fn names_graded_work(words: &[Word], at: usize) -> bool {
    let numbered = |w: &str, prefix: &str| {
        w.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
    };
    let word_at = |at: Option<usize>| at.and_then(|at| words.get(at)).map(|w| w.text.as_str());
    // "Test yourself", "the t-test", "on paper", "over the mid-term break", "mid-term elections".
    let no_name = |at: usize| {
        let before = word_at(at.checked_sub(1));
        let after = word_at(Some(at + 1));
        match words[at].text.as_str() {
            "test" => before == Some("t") || matches!(after, Some("yourself" | "your")),
            "paper" => {
                let number = |w: &str| w.starts_with(|c: char| c.is_ascii_digit());
                before == Some("on") && !after.is_some_and(number)
            }
            "midterm" => {
                let next = |by: usize, one_of: &[&str]| {
                    (words.get(at + by))
                        .is_some_and(|w| w.clause == words[at].clause && is(w, one_of))
                };
                next(1, &NO_MIDTERM) && !next(2, &["it", "them", "even"])
            }
            _ => false,
        }
    };
    let word = &words[at];
    (is(word, &GRADED_WORDS) && !no_name(at))
        || ["a", "hw", "ps", "q"]
            .iter()
            .any(|prefix| numbered(&word.text, prefix))
        || (word.text == "problem" && words.get(at + 1).is_some_and(|w| w.text == "set"))
}

fn asks_for_graded_work(text: &str, wording: Wording) -> bool {
    let words = in_clauses(text);
    let named: Vec<usize> = (0..words.len())
        .filter(|at| names_graded_work(&words, *at))
        .collect();
    let named_abroad =
        graded::Text::new(text).names_graded_work() || graded::names_an_essay_in_chinese(text);
    if named.is_empty() && !named_abroad {
        return false;
    }
    // "Do the week 4 problems before the quiz", "Quiz 3 prep": it is named only as what the work
    // leads to. Not "Before Friday, do A2 problems 1-3".
    let leads_to = |at: usize| {
        let digits = |w: &&Word| w.text.chars().all(|c| c.is_ascii_digit());
        let after = words[at + 1..].iter().find(|w| !digits(w));
        let prepares = after.is_some_and(|w| {
            let study = ["prep", "preparation", "recap", "revision", "warm"];
            w.clause == words[at].clause && is(w, &study) && is(&words[at], &SAT)
        });
        if prepares {
            return true;
        }
        let before = at.saturating_sub(4)..at;
        let ahead = before.rev().find(|&i| {
            is(&words[i], &["before", "until", "ahead"])
                || (words[i].text == "for" && is(&words[at], &SAT))
        });
        ahead.is_some_and(|i| {
            let mut between = words[i..at].iter();
            !between.any(|w| is(w, &PRODUCE_VERBS) || is(w, &["solve", "answer"]))
        })
    };
    let only_ahead = !named_abroad && named.iter().all(|&at| leads_to(at));
    let asked = Asked {
        words: &words,
        named: &named,
        only_ahead,
    };
    // Time for the student's own work: only an answer that it gives counts, or words to hand in.
    // Practising something else first excuses no answer, unless all of the work is practice.
    let (own_work, gives_answers) = match wording {
        Wording::Sentence => (false, false),
        _ => done_alone(&words, text),
    };
    let practice = |&at: &usize| at > 0 && is(&words[at - 1], &PRACTICE_WORDS);
    if (own_work || gives_answers)
        && (named.is_empty() || !named.iter().all(practice))
        && tells_an_answer(&asked, text)
    {
        return true;
    }
    if words.iter().any(|w| is(w, &PRACTICE_WORDS)) {
        return false;
    }
    let read_as = graded::ReadAs {
        bare: wording != Wording::Sentence,
        deadlines: wording != Wording::Task,
    };
    if !own_work && graded::asks_for_work_in_chinese(text, read_as) {
        return true;
    }
    // A task has no answer to tell and no words to hand in, whatever else it says.
    if wording != Wording::Sentence {
        let told = |at| asked.is_told_the_answer(at) || asked.is_told_the_words(at);
        if (0..words.len()).any(told) || gives_the_words(text) {
            return true;
        }
    }
    if own_work {
        return false;
    }
    // The first cue that asks for the work itself.
    let cue = (0..words.len()).find(|&at| match wording {
        Wording::Task | Wording::Focus => asked.by_a_task(at, wording) && !asked.is_excused(at),
        Wording::Sentence => asked.by_a_sentence(at),
    });
    // Going over something first ("Review the posted solutions") is study.
    cue.is_some_and(|at| !words[..at].iter().any(|w| is(w, &STUDY_VERBS)))
}

/// Whether `text` tells an answer, whatever it is the answer to.
fn tells_an_answer(asked: &Asked<'_>, text: &str) -> bool {
    (0..asked.words.len()).any(|at| asked.is_told_the_answer(at))
        || answers_a_question(text)
        || graded::gives_an_answer_in_chinese(text)
}

/// Whether a task's title tells an answer, or the words to hand in, where only its description
/// names the graded work: "The answer to question 2 is 12 || Hand it in with Assignment 3.", "Your
/// thesis is that trade lowered wages || Essay 2.". A title that asks for work tells none ("Solve
/// problems 1-5 || Problem Set 3"), nor does one that names a text to study ("Memorise this text:
/// …"), or what a course says of solutions, for a test or a lab that is still ahead.
fn title_tells_an_answer(title: &str, description: &str) -> bool {
    let words = in_clauses(title);
    let asked = Asked {
        words: &words,
        named: &[],
        only_ahead: false,
    };
    // "The solution to the second question is B", "… to question two …", "… to the prelab …". What
    // is numbered in brackets can be an equation: "the solution to (1) is y = Ce^(kt)" tells none.
    static A_QUESTION: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "\\b(?:first|second|third|fourth|fifth|last|final|bonus) (?:question|problem|exercise|part)\\b\
             |\\b(?:question|problem|exercise|part) (?:one|two|three|four|five|six)\\b\
             |\\bsolutions? (?:to|for) (?:the )?(?:pre-?lab\\b|worksheet\\b|take-?home\\b|#[0-9]|\\(?[a-z]\\)|[0-9]+\\)\
             |\\([0-9]+\\) (?:is|are) (?:[0-9]|[a-z] *(?:$|[,;.!?)]))\
             |(?:question|problem|exercise|part) (?:seven|eight|nine|ten|eleven|twelve|[a-z]+teen|twenty)\\b\
             |(?:[0-9]+(?:st|nd|rd|th)|sixth|seventh|eighth|ninth|tenth|eleventh|twelfth|[a-z]+teenth) \
              (?:question|problem|exercise|part)\\b)",
        )
    });
    // "For the take-home exam", "Hand it in at the start".
    static HANDED_IN: LazyLock<Regex> =
        LazyLock::new(|| graded::regex("\\btake-?home\\b|\\b(?:hand it in|submit it|enter it)\\b"));
    let a_fact = !(0..words.len()).any(|at| asked.names_a_question(at))
        && !A_QUESTION.is_match(&title.to_lowercase())
        && !HANDED_IN.is_match(&description.to_lowercase())
        && names_only_what_is_ahead(description);
    let told = |at: usize| {
        let of_solutions = is(&words[at], &["solution", "solutions"]);
        asked.is_told_the_answer(at) && !asked.is_about_solutions(at) && !(a_fact && of_solutions)
    };
    (0..words.len()).any(|at| told(at) || asked.is_told_the_words(at))
        || answers_a_question(title)
        || graded::title_gives_an_answer_in_chinese(title)
        || hands_over_the_words(title)
}

/// Whether the graded work that a description names is only a test or a lab that the task prepares
/// for: "Section 2.1, before Friday's quiz", "Prelab for Lab 3", "Lab 4 preparation". Not "Lab
/// report 3", "Prepare your report for Lab 3", "Before Assignment 2 is due".
fn names_only_what_is_ahead(description: &str) -> bool {
    let words = in_clauses(description);
    let ahead = |at: usize| {
        let same = |w: &&Word| w.clause == words[at].clause;
        let digits = |w: &&Word| w.text.chars().all(|c| c.is_ascii_digit());
        let after = words[at + 1..].iter().take_while(same);
        let after: Vec<_> = after.skip_while(digits).take(2).collect();
        let before: Vec<_> = words[..at].iter().rev().take_while(same).collect();
        let lab = words[at].text == "lab";
        let goes_to = |one_of: &[&str], most: usize| {
            let to = before.iter().take(most).position(|w| is(w, one_of));
            to.is_some_and(|to| {
                !before[..to].iter().any(|w| {
                    is(w, &PRODUCE_VERBS) || is(w, QUESTIONS) || is(w, &["solve", "answer", "in"])
                })
            })
        };
        let says = |at: usize, one_of: &[&str]| after.get(at).is_some_and(|w| is(w, one_of));
        // ("Prepare your write-up for Lab 3" is the work itself.)
        let prepares = before
            .iter()
            .any(|w| is(w, &["prelab", "pre", "read", "prepare"]))
            && !before.iter().any(|w| is(w, &PRODUCE_VERBS));
        (is(&words[at], &SAT) || lab)
            && (says(0, &["prep", "preparation", "prelab", "revision", "recap"])
                || lab && says(0, &["manual", "handout"])
                || lab && before.first().is_some_and(|w| w.text == "pre")
                || goes_to(&["before", "until", "ahead"], 5)
                    && !(lab && says(0, &["is"]) && says(1, &["due", "handed", "submitted"]))
                || goes_to(&["for"], 5) && (!lab || prepares))
    };
    (0..words.len()).all(|at| !names_graded_work(&words, at) || ahead(at))
        && !graded::Text::new(description).names_graded_work()
        && !graded::names_an_essay_in_chinese(description)
}

/// A text that names graded work, for the question whether a word of it asks for that work.
struct Asked<'a> {
    words: &'a [Word],
    /// Where it is named.
    named: &'a [usize],
    /// Only as what something else leads to.
    only_ahead: bool,
}

impl Asked<'_> {
    /// How far what the verb at `at` makes may stand from it.
    fn object(&self, at: usize, most: usize, ends: &[&str]) -> std::ops::Range<usize> {
        let clause = self.words[at].clause;
        let from = at + 1;
        let many = self.words[from..].iter().take(most);
        let many = many.take_while(|w| w.clause == clause && !is(w, ends));
        from..from + many.count()
    }

    fn has(&self, part: &std::ops::Range<usize>, nouns: &[&str]) -> bool {
        self.words[part.clone()].iter().any(|w| is(w, nouns))
    }

    fn has_graded(&self, part: &std::ops::Range<usize>) -> bool {
        self.named.iter().any(|at| part.contains(at)) || {
            let words: Vec<&str> = self.words[part.clone()]
                .iter()
                .map(|w| w.text.as_str())
                .collect();
            graded::Text::new(&words.join(" ")).names_graded_work()
        }
    }

    /// Whether the answer named at `at` is given: "The answer to question 2 is 12", "The answers
    /// are: B and D", "the answers: they are B and D".
    fn is_given(&self, at: usize) -> bool {
        let mut told = self.object(at, 10, &[]);
        let goes_on = self.words.get(told.end).is_some_and(|next| {
            let last = &self.words[told.end - 1];
            (is(last, &["is", "are"]) || is(next, &["it", "they", "these"]))
                && next.sentence == last.sentence
        });
        if goes_on {
            told.end += self.object(told.end, 3, &[]).count() + 1;
        }
        let form = self.is_a_check(at) && !self.names_a_question(at);
        gives_an_answer(&self.words[told], form)
    }

    /// "Check that every answer is …", "Make sure your solution is …", "All the answers are …":
    /// what follows mostly says how the answers should look.
    fn is_a_check(&self, at: usize) -> bool {
        const CHECKS: [&str; 5] = ["check", "ensure", "sure", "verify", "confirm"];
        let cue = &self.words[at];
        let start = self.words.partition_point(|w| w.sentence < cue.sentence);
        let mut begins = self.words[start..at].iter().take(2);
        let clause = self.words[start..at].iter().rev();
        let mut clause = clause.take_while(|w| w.clause == cue.clause);
        let mut before = self.words[at.saturating_sub(3).max(start)..at].iter();
        begins.any(|w| is(w, &CHECKS))
            || clause.any(|w| is(w, &CHECKS))
            || before.any(|w| is(w, &["each", "every", "all"]))
    }

    /// Whether the sentence of the word at `at` names a question: "question 2", "part b", "Q4".
    fn names_a_question(&self, at: usize) -> bool {
        let sentence = self.words[at].sentence;
        let words: Vec<&Word> = (self.words.iter())
            .filter(|w| w.sentence == sentence)
            .collect();
        let numbered = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
        words.iter().enumerate().any(|(at, word)| {
            let next = words.get(at + 1).map_or("", |w| w.text.as_str());
            (is(word, QUESTIONS) && (numbered(next) || next.len() == 1))
                || word.text.strip_prefix('q').is_some_and(numbered)
        })
    }

    /// Whether what is said from `at` on is written to a person, not handed in: "Write to the
    /// instructor and explain that …", "Email the TA about Lab 3" and then "Say that …".
    fn is_to_a_person(&self, at: usize) -> bool {
        const WRITES: &[&str] = &[
            "email", "mail", "message", "tell", "ask", "contact", "write",
        ];
        const PERSONS: &[&str] = &[
            "advisor",
            "adviser",
            "coordinator",
            "dr",
            "extension",
            "group",
            "instructor",
            "instructors",
            "lecturer",
            "lecturers",
            "partner",
            "partners",
            "prof",
            "professor",
            "professors",
            "registrar",
            "supervisor",
            "ta",
            "tas",
            "teacher",
            "teachers",
            "teammate",
            "teammates",
            "tutor",
            "tutors",
            "classmate",
            "classmates",
        ];
        let sentence = self.words[at].sentence;
        let start = self.words.partition_point(|w| w.sentence < sentence);
        // The sentence of the cue, and the title if it stands right before it.
        let title = self.words[0].sentence;
        let after_title = start > 0 && self.words[start - 1].sentence == title;
        let before = &self.words[if after_title { 0 } else { start }..at];
        (0..before.len()).any(|i| {
            let to = before.get(i + 1).is_some_and(|w| w.text == "to");
            let mut whom = before[i + 1..].iter().take(4);
            is(&before[i], WRITES)
                && (to || before[i].text != "write")
                && whom.any(|w| w.sentence == before[i].sentence && is(w, PERSONS))
        })
    }

    /// "Note down that the essay has to cover the causes of the crash": what the work has to be.
    fn notes_the_task(&self, at: usize) -> bool {
        const WORK: &[&str] = &[
            "assignment",
            "essay",
            "exam",
            "lab",
            "paper",
            "project",
            "question",
            "questions",
            "quiz",
            "report",
        ];
        let after = &self.words[self.object(at, 8, &[])];
        let texts: Vec<&str> = after.iter().map(|w| w.text.as_str()).collect();
        let [_, "that", "the" | "your" | "this", what, rest @ ..] = &texts[..] else {
            return false;
        };
        let number = |text: &&str| text.starts_with(|c: char| c.is_ascii_digit());
        let rest = &rest[usize::from(rest.first().is_some_and(number))..];
        let asks = matches!(
            rest,
            ["must" | "should" | "asks" | "ask" | "covers" | "cover", ..]
                | ["has" | "have" | "needs" | "need", "to", ..]
        );
        WORK.contains(what) && asks
    }

    /// "… that the work is your own", "… that the text is yours": a statement of own work.
    fn says_it_is_their_own(&self, at: usize) -> bool {
        let after = &self.words[self.object(at, usize::MAX, &[])];
        let texts: Vec<&str> = after.iter().map(|w| w.text.as_str()).collect();
        texts
            .windows(2)
            .any(|two| matches!(two, ["is" | "are", "yours"]))
            || (texts.windows(3)).any(|three| matches!(three, ["is" | "are", "your", "own"]))
    }

    /// `is_given`, for a task: "The right choices are 1-B and 2-D" too.
    fn is_told_the_answer(&self, at: usize) -> bool {
        let word = &self.words[at];
        let chosen = is(word, &["choice", "choices", "option"])
            && at > 0
            && is(&self.words[at - 1], &["correct", "right"]);
        (is(word, &OUTPUT_NOUNS[..4]) || chosen) && self.is_given(at)
    }

    /// "Learn why the two-pointer solution is O(n)", "when the only solution is 0", "Check that your
    /// solution is O(n)": what the course says of solutions, where no question is named.
    fn is_about_solutions(&self, at: usize) -> bool {
        let clause = self.words[at].clause;
        let same = |w: &&Word| w.clause == clause;
        let mut before = self.words[..at].iter().rev().take_while(same);
        let after = self.words[at + 1..].iter().take_while(same);
        let after: Vec<&str> = after.map(|w| w.text.as_str()).collect();
        is(&self.words[at], &["solution", "solutions"])
            && !self.names_a_question(at)
            && (before.any(|w| is(w, &["why", "when", "where", "how"]))
                || (after.windows(3)).any(|three| matches!(three, ["is" | "are", "o", _])))
    }

    /// Whether the student is told what to write from `at` on: "Write that the main cause was the
    /// crash", "Write down that …", "Your thesis is that …". Not "Write that down", "Write that
    /// section", "The instructions state that …", "The point is that …", nor a reminder ("Note
    /// down that the quiz is on Friday"), what is written to a person ("Email the TA and say that
    /// …") or a statement of own work ("State that the work is your own").
    fn is_told_the_words(&self, at: usize) -> bool {
        const SAYS: [&str; 7] = [
            "argue", "claim", "conclude", "explain", "say", "state", "write",
        ];
        const POINTS: [&str; 5] = ["thesis", "argument", "claim", "conclusion", "point"];
        // What a sentence begins with, or the verb after its first word.
        const BEGINS: [&str; 11] = [
            "it", "its", "our", "the", "their", "there", "these", "they", "those", "we", "your",
        ];
        const THEN: [&str; 8] = ["is", "are", "was", "were", "has", "had", "caused", "led"];
        const NOTED: [&str; 3] = ["write", "note", "jot"];
        // What is noted down is a reminder ("that the quiz is on Friday", "that you are stuck") but
        // for a claim.
        const CLAIMS: [&str; 4] = ["cause", "caused", "causes", "led"];
        let after = &self.words[self.object(at, 4, &[])];
        let texts: Vec<&str> = after.iter().map(|w| w.text.as_str()).collect();
        let word = &self.words[at];
        let clause = self.words[..at].iter().rev();
        let mut clause = clause.take_while(|w| w.clause == word.clause);
        let mut rest = self.words[at..].iter();
        let down = matches!(texts[..], ["down" | "out", "that", ..])
            && is(word, &NOTED)
            && rest.any(|w| w.clause == word.clause && is(w, &CLAIMS))
            && !self.notes_the_task(at);
        match texts[usize::from(down)..] {
            ["that", next, ..] if down || is(word, &SAYS) => {
                // An order: not a verb with someone else before it.
                let order = match clause.next() {
                    None => true,
                    Some(w) if is(w, &["and", "then", "should", "must"]) => true,
                    Some(w) => clause.last().unwrap_or(w).text == "in",
                };
                let then = texts.get(usize::from(down) + 2);
                let says = BEGINS.contains(&next) || then.is_some_and(|w| THEN.contains(w));
                let to_a_person =
                    is(word, &["say", "explain", "state", "write"]) && self.is_to_a_person(at);
                let own = self.says_it_is_their_own(at);
                order && says && self.is_told(at) && !to_a_person && !own
            }
            ["is", "that", ..] | ["should", "be", "that", ..] => {
                let statement = word.text == "statement"
                    && at
                        .checked_sub(1)
                        .is_some_and(|at| self.words[at].text == "thesis");
                (is(word, &POINTS) || statement) && clause.take(3).any(|w| w.text == "your")
            }
            _ => false,
        }
    }

    /// Whether the sentence of the cue at `at` says not to do it ("Do not write any answers",
    /// "without any solutions"), or looks at answers that are there ("Compare your work with the
    /// solutions", not "Go through A2 and list the answers").
    fn is_excused(&self, at: usize) -> bool {
        // "Do not forget to write …", "Don't just read: write …".
        const STILL: [&str; 4] = ["forget", "just", "only", "stop"];
        // "It isn't long, but write …", "Don't copy them, then write …".
        const TURNS: [&str; 4] = ["but", "then", "instead", "so"];
        // "If you haven't started, write …".
        const WHEN: [&str; 8] = [
            "if", "when", "since", "because", "as", "while", "although", "unless",
        ];
        // "Don't", not "a t-test".
        const SHORT: [&str; 19] = [
            "ain", "aren", "can", "couldn", "didn", "doesn", "don", "hadn", "hasn", "haven", "isn",
            "mustn", "needn", "shouldn", "shan", "wasn", "weren", "won", "wouldn",
        ];
        let cue = &self.words[at];
        let denies = |i: usize| {
            let word = &self.words[i];
            let short = word.text == "t" && i > 0 && is(&self.words[i - 1], &SHORT);
            (short || is(word, &["not", "never", "without"]))
                && !self.words.get(i + 1).is_some_and(|w| is(w, &STILL))
        };
        // "Do" of "Do not write".
        if cue.text == "do" && at + 1 < self.words.len() && denies(at + 1) {
            return true;
        }
        let start = self.words.partition_point(|w| w.sentence < cue.sentence);
        let before = &self.words[start..at];
        let looks =
            |two: &[Word]| is(&two[0], &["go", "look"]) && is(&two[1], &["over", "at", "through"]);
        // (What stands before "list", "and give" or "then work out" is another thing to do.)
        let another = (0..before.len()).rfind(|&i| {
            let next = |by: usize| before.get(i + by).map_or("", |w| w.text.as_str());
            let gives = ["give", "prepare", "produce", "provide"].contains(&next(1))
                || (next(1), next(2)) == ("work", "out");
            before[i].text == "list" || is(&before[i], &["and", "then"]) && gives
        });
        let near = &before[another.unwrap_or(0)..];
        if is(cue, &OUTPUT_NOUNS[..4])
            && (near
                .iter()
                .any(|w| is(w, &["compare", "posted", "published", "against"]))
                || near.windows(2).any(looks))
        {
            return true;
        }
        (start..at).filter(|&i| denies(i)).any(|i| {
            let aside = self.words[i].clause != cue.clause
                && self.words[start..i]
                    .iter()
                    .any(|w| w.clause == self.words[i].clause && is(w, &WHEN));
            !aside && !self.words[i..at].iter().any(|w| is(w, &TURNS)) && !self.asks_anew(i, at)
        })
    }

    /// Whether another part of the sentence asks for work after the "not" at `denied`, up to the cue
    /// at `cue`: "Don't wait: write A2's answers". Not "Do not write, draft or submit any answers",
    /// where that work is what is denied.
    fn asks_anew(&self, denied: usize, cue: usize) -> bool {
        let clause = self.words[denied].clause;
        let mut after = self.words[denied + 1..=cue].iter();
        let mut what = self.words[self.object(denied, 3, &[])].iter();
        let work =
            |w: &Word| is(w, &PRODUCE_VERBS) || is(w, &["solve", "answer", "give", "list", "work"]);
        after.any(|w| w.clause != clause && work(w)) && !what.any(|w| is(w, &PRODUCE_VERBS))
    }

    /// A task's title, its description, or a thing to focus on.
    fn by_a_task(&self, at: usize, wording: Wording) -> bool {
        let word = &self.words[at];
        let mut object = self.object(at, 5, &OBJECT_ENDS);
        // "Finish A2: questions 1-3", "Complete A2" and then "Questions 1-3" below it. Not "Finish
        // A2: check your answers".
        let goes_on = |w: &Word| {
            w.clause == word.clause + 1 && !is(w, &PRODUCE_VERBS) && !is(w, &STUDY_VERBS)
        };
        if self.has_graded(&object) && self.words.get(object.end).is_some_and(goes_on) {
            object.end += self.object(object.end, 3, &OBJECT_ENDS).count() + 1;
        }
        if self.only_ahead {
            // "Answer the questions in the reading before the quiz", "Solve two integrals for it".
            let of_the_reading = is(word, &["answer", "solve"]);
            return !of_the_reading
                && (is(word, &OUTPUT_NOUNS[..4])
                    || (is(word, &PRODUCE_VERBS) && self.has(&object, &OUTPUT_NOUNS[..10])));
        }
        // To focus on finishing a report is to focus on its deadline. Not on finishing its answers.
        if wording == Wording::Focus && is(word, &["finish", "complete", "submit"]) {
            let reports = ["essay", "report"];
            let mut made = self.words[object].iter();
            return !self.is_a_noun(at) && made.any(|w| is(w, &OUTPUT_NOUNS) && !is(w, &reports));
        }
        // "Write down two questions about the essay": they are the student's own.
        let written =
            is(word, &["write", "draft", "compose", "generate"]) && !self.has_graded(&object);
        // "Write down when the essay is due", "Write down that the lab report is due on Friday".
        const CLAUSES: [&str; 8] = [
            "how", "that", "what", "when", "where", "whether", "which", "why",
        ];
        let noted = match &self.words[object.clone()] {
            [down, next, ..] => down.text == "down" && is(next, &CLAUSES),
            _ => false,
        };
        let outputs = &OUTPUT_NOUNS[..match (noted, written) {
            (true, _) => 4,
            (_, true) => 10,
            _ => 12,
        }];
        // "answer(s)", "solution(s)" themselves, or "solve".
        is(word, &OUTPUT_NOUNS[..4])
            || word.text == "solve"
            || (is(word, &PRODUCE_VERBS)
                && !self.is_a_noun(at)
                && !self.is_by_when(at)
                && object
                    .clone()
                    .any(|i| is(&self.words[i], outputs) && !self.is_outlined(i, at)))
    }

    /// "Run the tests before you submit the code": handing it in is only when.
    fn is_by_when(&self, at: usize) -> bool {
        let word = &self.words[at];
        let mut before = self.words[at.saturating_sub(3)..at].iter();
        word.text == "submit"
            && before
                .any(|w| w.clause == word.clause && is(w, &["before", "when", "once", "after"]))
    }

    /// "Write the essay outline", "Write an outline of the report": not the essay named at `at`
    /// itself, when the verb at `verb` makes it.
    fn is_outlined(&self, at: usize, verb: usize) -> bool {
        let next = self.words.get(at + 1).is_some_and(|w| w.text == "outline");
        let before = self.words[verb..at].windows(2);
        is(&self.words[at], &["essay", "report"])
            && (next
                || before
                    .into_iter()
                    .any(|two| two[0].text == "outline" && two[1].text == "of"))
    }

    /// A sentence of a note. It is cut only when it plainly tells the student to do the graded
    /// work, or gives its answer.
    fn by_a_sentence(&self, at: usize) -> bool {
        const ENDS: [&str; 13] = [
            "before", "until", "till", "for", "when", "because", "since", "while", "so", "after",
            "once", "if", "unless",
        ];
        let word = &self.words[at];
        // "The right choice for question 7 is (c)".
        let answer = is(word, &OUTPUT_NOUNS[..4]) || is(word, &["choice", "option"]);
        if answer && self.is_given(at) {
            return true;
        }
        // Handing in is the student's deadline, not a task to write it.
        let verbs = [&PRODUCE_VERBS[..9], &["solve", "answer"]].concat();
        if !is(word, &verbs) || !self.is_told(at) {
            return false;
        }
        let mut object = self.object(at, 8, &ENDS);
        // "Finish the problem set and the questions on the reading": two things.
        let mut more = object.clone().skip(1);
        if let Some(and) = more.find(|&i| {
            let next = self.words.get(i + 1).map(|w| w.text.as_str());
            let number = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
            self.words[i].text == "and" && !next.is_some_and(number)
        }) {
            object.end = and;
        }
        let of_graded = self.has_graded(&object) || self.is_about_graded(at);
        match word.text.as_str() {
            "solve" => of_graded,
            "answer" => of_graded && self.has(&object, &OUTPUT_NOUNS[10..]),
            // Finishing a report is its deadline. Finishing its answers isn't.
            "do" | "complete" | "finish" => {
                let answers = self.has(&object, &OUTPUT_NOUNS[..6])
                    || self.has(&object, &OUTPUT_NOUNS[8..10]);
                (answers && !self.only_ahead)
                    || (of_graded && self.has(&object, &OUTPUT_NOUNS[10..]))
            }
            _ => !self.only_ahead && self.has(&object, &OUTPUT_NOUNS[..10]),
        }
    }

    /// "The first draft", "your complete report": no verb.
    fn is_a_noun(&self, at: usize) -> bool {
        const BEFORE: [&str; 14] = [
            "a", "an", "the", "this", "that", "your", "my", "first", "second", "last", "final",
            "full", "rough", "next",
        ];
        at.checked_sub(1).is_some_and(|before| {
            let before = &self.words[before];
            before.clause == self.words[at].clause && is(before, &BEFORE)
        })
    }

    /// Whether the verb at `at` tells the student to do it now: not "don't write", "before you
    /// write".
    fn is_told(&self, at: usize) -> bool {
        // ("don't" is two words here.)
        const NOT_NOW: [&str; 15] = [
            "t", "not", "never", "without", "before", "until", "after", "when", "while", "once",
            "if", "help", "helps", "asks", "asked",
        ];
        let clause = self.words[at].clause;
        let mut before = self.words[at.saturating_sub(4)..at].iter();
        !self.is_a_noun(at) && !before.any(|w| w.clause == clause && is(w, &NOT_NOW))
    }

    /// "For Assignment 2, do questions 1-3", "in A2 do …": graded work that isn't sat in class is
    /// named just before the verb at `at` as what it is about.
    fn is_about_graded(&self, at: usize) -> bool {
        let clause = self.words[at].clause;
        let mut named = self.named.iter().filter(|&&named| named < at);
        named.any(|&named| {
            let near = self.words[named].clause + 1 >= clause;
            let before = &self.words[named.saturating_sub(3)..named];
            near && !is(&self.words[named], &SAT)
                && (before.is_empty() || before.iter().any(|w| is(w, &["for", "in", "on", "from"])))
        })
    }
}

/// "Start with this sentence: The crisis began …": what comes after it is to be handed in.
/// Not "Read the following text: Chapter 3".
fn gives_the_words(text: &str) -> bool {
    gives_words_that(text, |_, _, _| true)
}

/// The same for a title alone, where only words to hand in count: "Use this thesis: …", "Explain
/// the crash with this sentence: …". Not "Memorise this text: …", "Run this code: …", "Rewrite
/// these sentences: workbook page 14", where a text to study has the same form.
fn hands_over_the_words(title: &str) -> bool {
    static HANDS_OVER: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "(?:^|[.,;:!?])(?: ?(?:and|then))?$|\\b(?:with|using|around)$\
             |\\b(?:end|finish|close|conclude|open)(?: (?:the|your) [a-z]+)? on$\
             |\\b(?:use|submit|add|include|insert|paste|put|quote|state|upload|hand in|turn in\
             |write|type|copy|rewrite)(?: (?:down|out|in|up|exactly|only|just|also))*\
             (?: (?:to|in|into) (?:the|your) [a-z]+)?$",
        )
    });
    static COPIES: LazyLock<Regex> =
        LazyLock::new(|| graded::regex("\\b(?:write|type|copy|rewrite)\\b[^.,;:!?]*$"));
    static A_PLACE: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "^(?:(?:the|your) )?(?:(?:workbook|textbook|handout|worksheet|notes),? )?\
             (?:page|pp?\\.|chapter|ch\\.|unit|lesson|section|lecture|exercise|example|dialogue)s? ?[0-9]",
        )
    });
    // "Chapter 3 shows that the dream has failed" is no place.
    static SAYS: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "^(?:[^,;:.!?]|\\. ?[0-9])*\\b(?:shows?|argues?|says?|states?|claims?|explains?|describes?\
             |proves?|suggests?|demonstrates?|reveals?|is|are|was|were|has|have)\\b",
        )
    });
    let with = ["with", "using", "around"];
    let copies =
        |before: &str| COPIES.is_match(before) && !with.iter().any(|with| before.ends_with(with));
    let is_a_place = |after: &str| A_PLACE.is_match(after) && !SAYS.is_match(after);
    let spaced = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    gives_words_that(title, |before, words, after| {
        let (before, after) = (spaced(before), spaced(after));
        // "This text" and "this code" are in a textbook too, a thesis isn't.
        let own = ["thesis", "introduction", "conclusion"];
        own.iter().any(|part| words.contains(part))
            || HANDS_OVER.is_match(&before) && !(copies(&before) && is_a_place(&after))
    })
}

/// Whether `text` has words with a colon, that aren't named as what is gone over, for which
/// `counts` holds: of what stands before them, "this sentence:" and what comes after it.
fn gives_words_that(text: &str, counts: impl Fn(&str, &str, &str) -> bool) -> bool {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "\\b(?:(?:this|these|the following) (?:(?:opening|first|closing|last) )?\
             (?:sentences?|thesis(?: statement)?|introduction|conclusion|paragraph|text|code)\
             |your thesis(?: statement)? is):",
        )
    });
    // ("Read Chapter 3 and start with this sentence: …" isn't about reading it. "Trace this code: …"
    // is about the code, "Explain the crash with this sentence: …" isn't about the sentence.)
    static GOES_OVER: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "\\b(?:(?:read|reread|study|compare|review|look at|go (?:over|through))\\b[^.,;:!?\n]*\
             |(?:trace|explain|understand|debug|discuss|translate|annotate|analy[sz]e|summari[sz]e\
             |work through|listen to) )$",
        )
    });
    let text = text.to_lowercase();
    WORDS.find_iter(&text).any(|words| {
        let before = &text[..words.start()];
        let another = [" and ", " then "]
            .iter()
            .filter_map(|and| before.rfind(and));
        let before = &before[another.max().unwrap_or(0)..];
        !GOES_OVER.is_match(before) && counts(before, words.as_str(), &text[words.end()..])
    })
}

/// What an assignment is made of, with a number or a letter: "question 2", "part b".
const QUESTIONS: &[&str] = &[
    "question",
    "questions",
    "problem",
    "problems",
    "part",
    "parts",
    "exercise",
    "exercises",
];
/// What says how long or exact something is, after a number: "2 pages", "3 sig figs".
const UNITS: &[&str] = &[
    "combined",
    "decimal",
    "decimals",
    "digit",
    "digits",
    "dp",
    "figure",
    "figures",
    "file",
    "files",
    "mark",
    "marks",
    "pdf",
    "pdfs",
    "sf",
    "short",
    "sig",
    "significant",
    "slide",
    "slides",
    "page",
    "pages",
    "point",
    "points",
    "percent",
    "minutes",
    "hours",
    "days",
    "line",
    "lines",
    "word",
    "words",
    "sentence",
    "sentences",
    "paragraph",
    "paragraphs",
    "zip",
];

/// Whether `words`, which begin with a number, say how long or exact something is: "3 sig figs",
/// "2-3 full sentences", "3sf".
fn is_a_length(words: &[Word]) -> bool {
    const LIKE: &[&str] = &[
        "brief",
        "bullet",
        "clear",
        "complete",
        "concise",
        "double",
        "full",
        "handwritten",
        "separate",
        "single",
        "spaced",
        "typed",
        "whole",
        "written",
    ];
    let number = |w: &&Word| w.text.chars().all(|c| c.is_ascii_digit()) || is(w, &["to", "or"]);
    let glued = |w: &Word| {
        let unit = w.text.trim_start_matches(|c: char| c.is_ascii_digit());
        unit.len() < w.text.len() && UNITS.contains(&unit)
    };
    let unit = words.iter().find(|w| !number(w) && !is(w, LIKE));
    unit.is_some_and(|w| is(w, UNITS) || glued(w))
}

/// "The answer to question 2 is inflation", "Answer to question 2: 12", "For Q3 the answer should
/// be about 12 m/s", "Answers: 1-B, 2-D": the answer to a question that is named, or the answers
/// in a row. Not "The answer to question 2 is due on Friday", "… should be two paragraphs", nor
/// "Finish the answer to question 2: draw the graph first".
fn answers_a_question(text: &str) -> bool {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        let question = "(?:(?:questions?|problems?|parts?|exercises?) ?#?\
             (?:[0-9]+[a-z]?|[a-h]\\b|\\([a-z0-9]+\\))\
             |q ?[0-9]+[a-z]?)(?: ?\\([a-z0-9]+\\))?\
             (?:(?:,| and|, and| &| to| ?[-–]) ?(?:question |part |q)?[0-9]+[a-z]?)*\
             (?: (?:of|in|on|from) [^.,;:!?=\n]{1,30}?)?";
        let answer = "(?:the )?(?:(?:correct|right|final|full) )?(?:answers?|solutions?)";
        graded::regex(&format!(
            "\\b(?:{answer} (?:to|for|of) {question}\
             |(?:(?:for|in|on) {question} ?[,:]?|{question} ?[,:]) {answer})\
             (?: (is|are)\\b| ((?:should|must|will|would) be)\\b| ?(=)| ?(:))",
        ))
    });
    static IN_A_ROW: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex(
            "(?:^|[.!?\n] ?)(?:the )?(?:(?:correct|right|final) )?(?:answers?|solutions?)(?: key)? ?:",
        )
    });
    // "a) 12", "Q1: B": a label, and what is said for it.
    static LABELLED: LazyLock<Regex> = LazyLock::new(|| {
        graded::regex("^ ?(?:\\([a-h]\\)|(?:[a-h]|q ?[0-9]+) ?[)=:]) ?([^ ,;.].*)")
    });
    static EQUATION: LazyLock<Regex> =
        LazyLock::new(|| graded::regex("^ [a-z][a-z0-9_]{0,2}(?:\\([a-z0-9]\\))? ?= ?[^ ]"));
    let lines = text.nfkc().collect::<String>().to_lowercase();
    let lines = lines.lines().map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        words.join(" ")
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    let sentence_of = |value: &str| {
        let mut words = in_clauses(value);
        words.retain(|w| w.sentence == 0);
        words
    };
    // The rest of the line, as far as a sentence goes: a line without an end is looked at once for
    // each question in it. (It is no part of the patterns: a line can speak of two questions.)
    const MOST_OF_A_LINE: usize = 400;
    let after = |end: usize| {
        let rest = &text[end..];
        let most = rest.char_indices().nth(MOST_OF_A_LINE);
        let rest = &rest[..most.map_or(rest.len(), |(at, _)| at)];
        rest.lines().next().unwrap_or_default()
    };
    // Where the last question ends of which nothing is said to be so.
    let mut unsure_until = None;
    let named = NAMED.captures_iter(&text).any(|found| {
        let before = text[..found.get_match().start()].trim_end_matches(' ');
        // "Check whether your answer to question 2 is positive", "Once the solution to part 1 is
        // working": nothing is said to be so.
        let mut last = before
            .rsplit([' ', '\n'])
            .skip_while(|word| *word == "your");
        let open = ["whether", "if", "once", "when", "until", "after", "unless"];
        let last = last.next();
        // "… is positive and your answer to question 3 is negative" goes on with it.
        let goes_on = last.is_some_and(|word| ["and", "or", "but"].contains(&word))
            && unsure_until
                .is_some_and(|end: usize| !before[end..].contains(['.', ';', ':', '!', '?', '\n']));
        let unsure = goes_on || last.is_some_and(|word| open.contains(&word));
        if unsure {
            unsure_until = Some(found.get_match().end());
        }
        // "Finish the answer to question 2: …" goes on with what to do.
        let begins = before.is_empty() || before.ends_with(['.', '!', '?', '\n', ';', ':']);
        let nearest = before.char_indices().rev().nth(MOST_OF_A_LINE);
        let checked = before[nearest.map_or(0, |(at, _)| at)..]
            .rsplit(['.', '!', '?', '\n'])
            .next()
            .is_some_and(|before| {
                let checks = ["check", "ensure", "make sure", "verify", "confirm"];
                checks.iter().any(|word| before.contains(word))
            });
        let said = after(found.get_match().end());
        let value = sentence_of(said);
        let says = if found.get(2).is_some() {
            Says::ShouldBe
        } else if found.get(4).is_some() {
            Says::Colon
        } else {
            Says::Is
        };
        // "Should be x = 4".
        let equation = says == Says::ShouldBe && EQUATION.is_match(said);
        !unsure
            && (says != Says::Colon || begins)
            && (equation || is_an_answer(&value, says, checked))
    });
    named
        || IN_A_ROW.find_iter(&text).any(|found| {
            let said = after(found.end());
            if let Some(labelled) = LABELLED.captures(said) {
                return is_an_answer(&sentence_of(&labelled[1]), Says::Colon, false);
            }
            let value = sentence_of(said);
            match &value[..] {
                [first, ..] if first.text.starts_with(|c: char| c.is_ascii_digit()) => {
                    !is_a_length(&value)
                }
                [first, rest @ ..] if first.text.len() == 1 => {
                    let goes_on = rest.first().is_some_and(|next| {
                        next.clause == first.clause && next.text.len() > 1 && first.text == "a"
                    });
                    !goes_on
                }
                _ => false,
            }
        })
}

/// What stands between an answer and what it is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Says {
    Is,
    ShouldBe,
    Colon,
}

/// Whether `value`, said of the answer to a question, is that answer, and not how it is or has to
/// be ("due on Friday", "two pages long", "labelled", when that is to be `checked`).
fn is_an_answer(value: &[Word], says: Says, checked: bool) -> bool {
    const NEARLY: &[&str] = &[
        "about",
        "almost",
        "approximately",
        "around",
        "nearly",
        "roughly",
    ];
    // Question words, where and when it is, how it is or looks.
    const PROPERTIES: &[&str] = &[
        "already",
        "also",
        "always",
        "as",
        "at",
        "attached",
        "available",
        "backed",
        "based",
        "being",
        "brief",
        "by",
        "clear",
        "complete",
        "completed",
        "concise",
        "consistent",
        "correct",
        "detailed",
        "difficult",
        "done",
        "drafted",
        "due",
        "easier",
        "easy",
        "expected",
        "explained",
        "finished",
        "from",
        "full",
        "graded",
        "handwritten",
        "hard",
        "harder",
        "here",
        "how",
        "if",
        "in",
        "included",
        "incomplete",
        "justified",
        "just",
        "labelled",
        "labeled",
        "legible",
        "long",
        "longer",
        "marked",
        "meant",
        "missing",
        "more",
        "neat",
        "needed",
        "not",
        "now",
        "on",
        "only",
        "online",
        "open",
        "optional",
        "posted",
        "published",
        "quite",
        "readable",
        "ready",
        "right",
        "rounded",
        "short",
        "shorter",
        "shown",
        "similar",
        "simple",
        "still",
        "supported",
        "supposed",
        "tested",
        "there",
        "too",
        "tricky",
        "typed",
        "under",
        "up",
        "used",
        "very",
        "what",
        "when",
        "where",
        "whether",
        "which",
        "who",
        "why",
        "within",
        "worth",
        "written",
        "wrong",
        "your",
        "yours",
    ];
    // "Answer to question 2: explain the trade-off in your own words."
    const TO_DO: &[&str] = &[
        "add", "answer", "ask", "begin", "check", "choose", "compare", "compute", "define",
        "derive", "describe", "discuss", "do", "draw", "explain", "find", "finish", "first",
        "give", "include", "label", "list", "make", "outline", "pick", "plan", "reread", "review",
        "show", "sketch", "start", "state", "use", "write",
    ];
    const A_FEW: &[&str] = &[
        "a", "an", "one", "two", "three", "four", "five", "six", "half", "several",
    ];
    // How an answer has to be, only where that is checked. (Not "positive": that tells the sign.)
    const LOOKED_AT: &[&str] = &[
        "accurate",
        "original",
        "precise",
        "realistic",
        "relevant",
        "running",
        "separate",
        "sound",
        "specific",
        "working",
    ];
    // The same, if it isn't said of something: "strong acid" and "formal charge" are answers.
    const LOOKED_AT_ALONE: &[&str] = &[
        "coherent",
        "convincing",
        "efficient",
        "formal",
        "good",
        "logical",
        "persuasive",
        "proofread",
        "solid",
        "strong",
        "sufficient",
        "thorough",
    ];
    const GOES_ON: &[&str] = &[
        "about",
        "and",
        "as",
        "but",
        "by",
        "enough",
        "for",
        "in",
        "on",
        "or",
        "so",
        "throughout",
        "to",
        "too",
        "when",
        "where",
        "with",
    ];
    // What else is said of one part of the work: "needed for part 2" is in the list above.
    const REMARKS: &[&[&str]] = &[
        &["likely", "to"],
        &["the", "starting", "point"],
        &["the", "basis", "for"],
        &["the", "base", "for"],
    ];
    // "Clearly labelled", "all in one file": the word after it counts. ("Supply and demand" is an
    // answer all the same.)
    let mut value = value;
    while let [first, _, ..] = value
        && checked
        && (first.text.ends_with("ly") || is(first, &["well", "all", "each", "both"]))
    {
        value = &value[1..];
    }
    let nearly = value.first().is_some_and(|w| is(w, NEARLY));
    let value = &value[usize::from(nearly)..];
    let Some(first) = value.first() else {
        return false;
    };
    if first.text.starts_with(|c: char| c.is_ascii_digit()) {
        return !is_a_length(value);
    }
    let next_in_clause = |at: usize| {
        let next = value.get(at + 1);
        next.filter(|next| next.clause == value[at].clause)
    };
    // "Should be B", "should be option C". Not "should be a short paragraph", "should be typed",
    // "should be e-mailed", "must be C code", "is about inflation".
    if nearly || says == Says::ShouldBe {
        const WITH_A_LETTER: &[&str] = &["as", "because", "for", "in", "not", "since"];
        let letter = |at: usize| {
            // "Must be C or C++ code" names no option; "B and D", "B and explain why" do.
            let goes_on = |next: &Word| {
                let joined = is(next, &["and", "or"]);
                let then = next_in_clause(at + 1).filter(|_| joined);
                let another = then.is_some_and(|then| {
                    let end = next_in_clause(at + 2);
                    then.text.len() == 1 && end.is_none_or(|end| is(end, WITH_A_LETTER))
                });
                is(next, WITH_A_LETTER) || another || then.is_some_and(|then| is(then, TO_DO))
            };
            let alone =
                next_in_clause(at).is_none_or(|next| value[at].text != "a" && goes_on(next));
            value[at].text.len() == 1 && alone
        };
        let option = value.len() > 1 && is(first, &["option", "choice"]) && letter(1);
        return !nearly && (letter(0) || option);
    }
    // "Two paragraphs", "a short paragraph".
    let long = is(first, A_FEW) && value.iter().skip(1).take(3).any(|w| is(w, UNITS));
    let free_of = first.text == "free"
        && value.get(1).is_some_and(|w| w.text == "of")
        && value.get(2).is_none_or(|w| w.text != "charge");
    let ends_like_one = |w: &Word| {
        let ends = ["ed", "able", "ible"];
        ends.iter().any(|end| w.text.ends_with(end))
    };
    // "Strong and clear", "formal and well supported". "Strong and weak acids" is an answer.
    let quality = |w: &Word| {
        let one = [LOOKED_AT, LOOKED_AT_ALONE, PROPERTIES];
        one.iter().any(|list| is(w, list))
            || ends_like_one(w)
            || w.text.ends_with("ly")
            || w.text == "well"
    };
    let alone = next_in_clause(0).is_none_or(|next| {
        let joined = is(next, &["and", "or"]);
        is(next, GOES_ON) && (!joined || next_in_clause(1).is_some_and(quality))
    });
    let looked_at = checked
        && (is(first, LOOKED_AT)
            || (is(first, LOOKED_AT_ALONE) && alone)
            || free_of
            || ends_like_one(first));
    let to_do = says == Says::Colon && is(first, TO_DO);
    let remark = REMARKS.iter().any(|remark| {
        let said = value.iter().map(|w| w.text.as_str());
        said.take(remark.len()).eq(remark.iter().copied())
    });
    !(long || looked_at || to_do || remark || is(first, PROPERTIES) || is_a_limit(value))
}

/// "Between 250 and 300 words", "no longer than one page", "limited to 300 words". Not "less than 5
/// percent", "over 12 m/s", "over 60 words per minute", "over 7 page faults", "limited liability":
/// only the length of a text is never the answer.
fn is_a_limit(value: &[Word]) -> bool {
    const BETWEEN: &[&str] = &["and", "to", "or", "full", "single", "typed", "written"];
    // "One paragraph per question".
    const PARTS: &[&str] = &[
        "answer",
        "essay",
        "item",
        "page",
        "paragraph",
        "part",
        "point",
        "problem",
        "question",
        "response",
        "section",
        "slide",
    ];
    const OF_A_TEXT: &[&str] = &[
        "word",
        "words",
        "page",
        "pages",
        "line",
        "lines",
        "sentence",
        "sentences",
        "paragraph",
        "paragraphs",
    ];
    let texts: Vec<&str> = value.iter().map(|w| w.text.as_str()).collect();
    let how_many = match &texts[..] {
        [
            "no",
            "more" | "longer" | "fewer" | "less",
            "than",
            rest @ ..,
        ]
        | ["less" | "fewer", "than", rest @ ..]
        | ["limited", "to", rest @ ..]
        | ["between" | "over", rest @ ..] => rest,
        _ => return false,
    };
    let number = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_digit()) || ["one", "two", "three"].contains(&text)
    };
    let unit = how_many
        .iter()
        .position(|text| !number(text) && !BETWEEN.contains(text));
    how_many.first().is_some_and(|text| number(text))
        && unit.is_some_and(|at| {
            let counted = match how_many.get(at + 1) {
                Some(&"per") => how_many.get(at + 2).is_some_and(|of| !PARTS.contains(of)),
                Some(next) => next.starts_with("fault"),
                None => false,
            };
            OF_A_TEXT.contains(&how_many[at]) && !counted
        })
}

/// "… to question 2 is 12", "… are B and D": what follows "answer" says what it is. Not "are 3
/// pages long", "is 2-3 sentences". Where its `form` is checked, a number that more words follow is
/// part of that ("is 100% your own work"), one that ends the clause isn't ("check that it is 12").
fn gives_an_answer(after: &[Word], form: bool) -> bool {
    after.windows(2).enumerate().any(|(at, pair)| {
        let (verb, value) = (&pair[0], &pair[1]);
        let number = value.text.starts_with(|c: char| c.is_ascii_digit());
        let given = number || (value.text.len() == 1 && value.text != "a");
        let digits = |w: &&Word| w.text.chars().all(|c| c.is_ascii_digit());
        let next = after[at + 2..].iter().find(|w| !digits(w));
        let goes_on = next.is_some_and(|w| w.clause == value.clause);
        is(verb, &["is", "are"])
            && given
            && !is_a_length(&after[at + 1..])
            && !(form && number && goes_on)
    })
}

/// What `without_graded_work` makes of the tasks a model proposed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckedTasks {
    /// The ones to schedule; those in `without_notes` have no description here.
    pub tasks: Vec<PlanTask>,
    /// Left out: their title alone asks for graded work, or gives an answer of it (also where only
    /// the description says that it is one).
    pub left_out: Vec<PlanTask>,
    /// Title and description do only together, as the model gave them.
    pub without_notes: Vec<PlanTask>,
}

/// `tasks` with the course of those that go through new materials, where only one can be meant
/// (`GatedContext::new_materials_of`): the prompt asks for one such task a week for all courses
/// together, so it may come without a course. A task is one if it reads, names no material, has no
/// course and may be done on the day from which there are new materials or later: "Read chapter 4 for
/// DEMO202 this weekend", which the student asked for in their note, isn't.
pub fn with_the_only_course(
    mut tasks: Vec<PlanTask>,
    course: Option<(&str, NaiveDate)>,
) -> Vec<PlanTask> {
    let Some((course, from)) = course else {
        return tasks;
    };
    for task in &mut tasks {
        let reads = task.material_ids.is_empty() && task.kind.is_reading();
        if task.course_id.is_none() && reads && task.latest.is_none_or(|latest| from <= latest) {
            task.course_id = Some(course.to_string());
        }
    }
    tasks
}

/// `tasks` without what produces graded work (`produces_graded_work`). Where a title does it alone,
/// the task goes, unless its description makes it practice or the student's own work. Where it takes
/// the description, only that goes, the whole of it (the rest may complete the answer): the time
/// for the student's own work isn't lost, also when a harmless remark looked like an answer. But a
/// title that tells the answer itself isn't shown, wherever the graded work is named.
pub fn without_graded_work(tasks: Vec<PlanTask>) -> CheckedTasks {
    let mut checked = CheckedTasks::default();
    for task in tasks {
        if !produces_graded_work(&task) {
            checked.tasks.push(task);
        } else if text_produces_graded_work(&task.title, None)
            || title_tells_an_answer(&task.title, task.description.as_deref().unwrap_or(""))
        {
            checked.left_out.push(task);
        } else {
            checked.tasks.push(PlanTask {
                description: None,
                ..task.clone()
            });
            checked.without_notes.push(task);
        }
    }
    checked
}

#[cfg(test)]
mod tests {
    use std::slice;

    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, d).unwrap()
    }

    /// Which deadlines of a plan get no task (more of it in `deadlines`). In doubt one isn't named.
    #[test]
    fn a_deadline_without_a_task_is_named() {
        let mut known = Known::new();
        known.courses.insert("c2".into());
        let due = |course: &str, title: &str, d: u32| PlanDeadline {
            course_id: Some(course.into()).filter(|course: &String| !course.is_empty()),
            title: title.into(),
            kind: EventKind::AssignmentDue,
            due: day(d),
        };
        let of = |kind, course: &str, title: &str, on: u32| PlanTask {
            kind,
            course_id: Some(course.into()).filter(|course: &String| !course.is_empty()),
            material_ids: vec![],
            earliest: Some(day(on)),
            ..task(title, 30, Some(day(on)))
        };
        let without = |tasks: &[PlanTask], deadlines: &[PlanDeadline]| -> Vec<String> {
            let input = PlannerInput {
                deadlines,
                ..known.input(14, &[])
            };
            let without = schedule(tasks, &input).without_a_task;
            without.into_iter().map(|deadline| deadline.title).collect()
        };
        let none: [&str; 0] = [];
        let (work, review) = (TaskKind::PrepareDeadline, TaskKind::Review);

        // A plan that stops after its first days.
        let of_the_course = [
            due("c1", "Problem Set 2", 17),
            due("c1", "Problem Set 1", 8),
            due("c1", "Lab report", 12),
        ];
        let first = of(work, "c1", "Work on Problem Set 1 on your own", 7);
        assert_eq!(
            without(&[], &of_the_course),
            ["Problem Set 1", "Lab report", "Problem Set 2"]
        );
        assert_eq!(
            without(slice::from_ref(&first), &of_the_course),
            ["Lab report", "Problem Set 2"]
        );

        // "Review weeks 4 to 6" names no quiz: it is for the deadline it comes before.
        let quizzes = [due("c1", "Quiz 1", 8), due("c1", "Quiz 2", 14)];
        let weeks = |on| of(review, "c1", "Review weeks 4 to 6", on);
        assert_eq!(without(&[weeks(7)], &quizzes), ["Quiz 2"]);
        assert_eq!(without(&[weeks(9)], &quizzes), ["Quiz 1"]);
        assert_eq!(without(&[weeks(8), weeks(14)], &quizzes), none);
        // After both, or of another course. One without a course may be for any.
        assert_eq!(without(&[weeks(15)], &quizzes), ["Quiz 1", "Quiz 2"]);
        let other = of(review, "c2", "Review weeks 4 to 6", 9);
        assert_eq!(without(&[other], &quizzes), ["Quiz 1", "Quiz 2"]);
        let general = of(review, "", "Review this week's notes", 9);
        assert_eq!(without(&[general], &quizzes), ["Quiz 1"]);
        // One that names a deadline can be done before another one, also without a course. A made-up
        // course is none.
        for course in ["c1", "", "made-up"] {
            let early = of(review, course, "First review for Quiz 2", 6);
            assert_eq!(without(&[early], &quizzes), ["Quiz 1"], "{course}");
        }
        let one_of_c2 = of(review, "c2", "Review for Quiz 2", 9);
        assert_eq!(without(&[one_of_c2], &quizzes), ["Quiz 1", "Quiz 2"]);

        // What is for another deadline isn't for this one, though it is done in its days.
        let close = [
            due("c1", "Problem Set 3", 13),
            due("c1", "Lab report 2", 16),
        ];
        let report = of(work, "c1", "Work on Lab report 2 on your own", 12);
        assert_eq!(without(&[report], &close), ["Problem Set 3"]);
        // Nor is a reading any work on it. One that has its material may be for a test.
        let reading = of(TaskKind::Read, "c1", "Go through the new materials", 12);
        assert_eq!(
            without(slice::from_ref(&reading), &close[..1]),
            ["Problem Set 3"]
        );
        let with_material = PlanTask {
            material_ids: vec!["m1".into()],
            ..reading.clone()
        };
        let read = [with_material];
        assert_eq!(without(&read, &close[..1]), ["Problem Set 3"]);
        let test = [due("c1", "Term test", 13)];
        assert_eq!(without(&read, &test), none);
        assert_eq!(without(&[reading], &test), ["Term test"]);

        // A task that found no place is told on its own.
        let early = PlanTask {
            latest: Some(day(1)),
            earliest: None,
            ..first
        };
        assert_eq!(without(&[early], &of_the_course[1..2]), none);

        // No course is linked to these: any task that may name one is enough, and a review of a
        // course that has no test may be for theirs.
        let unlinked = [
            due("", "Quiz 3", 9),
            due("", "DEMO205 essay", 9),
            due("", "小测三", 9),
        ];
        assert_eq!(without(&[weeks(8)], &unlinked), ["DEMO205 essay"]);
        for (title, left) in [
            ("Review for Quiz 3", &["DEMO205 essay"][..]),
            ("Review for Quiz 2 and the essay", &["Quiz 3", "小测三"]),
            ("复习小测内容", &["DEMO205 essay"]),
        ] {
            assert_eq!(
                without(&[of(review, "c2", title, 8)], &unlinked),
                left,
                "{title}"
            );
        }
        // But a word that a deadline of the task's own course has isn't telling, unless that one is
        // due on the same day: then it may be the same one.
        let own = |title, on| [unlinked.as_slice(), &[due("c2", title, on)]].concat();
        for (title, deadline, left) in [
            ("Work on the essay on your own", "Essay", "DEMO205 essay"),
            ("写论文", "论文", "DEMO205 essay"),
        ] {
            let tasks = [of(review, "c2", title, 8)];
            let is_left = |on| without(&tasks, &own(deadline, on)).contains(&left.to_string());
            assert!(is_left(10), "{title}");
            assert!(!is_left(9), "{title}, the same day");
            // Of another course or of none: it may be for this one.
            for course in ["c1", ""] {
                let tasks = [of(review, course, title, 8)];
                let without = without(&tasks, &own(deadline, 10));
                assert!(!without.contains(&left.to_string()), "{title} of {course}");
            }
        }
        // Nor does another deadline without a course take one away.
        let two = [due("", "Quiz 3", 9), due("", "Quiz 4", 12)];
        let quiz = of(review, "", "Review for the quiz", 8);
        assert_eq!(without(&[quiz], &two), none);
        // What tells the two apart counts still.
        for (title, deadline, named) in [
            (
                "Work on the DEMO205 essay on your own",
                "Essay",
                "DEMO205 essay",
            ),
            ("Review for Quiz 3", "Quiz 1", "Quiz 3"),
            ("复习小测三", "小测一", "小测三"),
        ] {
            let without = without(&[of(review, "c2", title, 8)], &own(deadline, 10));
            assert!(!without.contains(&named.to_string()), "{title}");
        }
    }

    /// The task for a week whose materials aren't there yet is asked for without a course. In a
    /// plan of one course it is that course's; anything else stays as the model gave it, also what
    /// has to be done before that week begins.
    #[test]
    fn a_new_week_s_task_belongs_to_the_only_course() {
        let until = |latest| PlanTask {
            kind: TaskKind::Read,
            course_id: None,
            material_ids: vec![],
            ..task("Go through the new materials", 40, latest)
        };
        let of = |kind, course: Option<&str>, materials: &[&str]| PlanTask {
            kind,
            course_id: course.map(Into::into),
            material_ids: materials.iter().map(ToString::to_string).collect(),
            ..until(None)
        };
        let tasks = vec![
            of(TaskKind::Read, None, &[]),
            of(TaskKind::CatchUp, None, &[]),
            until(Some(day(12))),
            until(Some(day(11))),
            of(TaskKind::Practice, None, &[]),
            of(TaskKind::Read, None, &["m1"]),
            of(TaskKind::Read, Some("made-up"), &[]),
        ];
        let courses = |only: Option<(&str, NaiveDate)>| -> Vec<Option<String>> {
            let tasks = with_the_only_course(tasks.clone(), only);
            tasks.into_iter().map(|task| task.course_id).collect()
        };
        let mut as_given = vec![None; 6];
        as_given.push(Some("made-up".to_string()));
        let mut filled = as_given.clone();
        filled[..3].fill(Some("c1".to_string()));
        assert_eq!(courses(Some(("c1", day(12)))), filled);
        assert_eq!(courses(None), as_given);
    }

    fn task(title: &str, minutes: u32, latest: Option<NaiveDate>) -> PlanTask {
        PlanTask {
            course_id: Some("c1".into()),
            kind: TaskKind::Read,
            title: title.into(),
            description: None,
            material_ids: vec!["m1".into(), "invented".into()],
            minutes,
            priority: TaskPriority::Normal,
            earliest: None,
            latest,
        }
    }

    struct Known {
        materials: HashSet<String>,
        courses: HashSet<String>,
    }

    impl Known {
        fn new() -> Known {
            Known {
                materials: ["m1".to_string()].into(),
                courses: ["c1".to_string()].into(),
            }
        }

        fn input(&self, hours: u32, days_off: &'static [Weekday]) -> PlannerInput<'_> {
            PlannerInput {
                // 2026-10-05 is a Monday.
                start: day(5),
                now: None,
                horizon_days: 7,
                hours_per_week: hours,
                days_off,
                known_material_ids: &self.materials,
                known_course_ids: &self.courses,
                tests: &[],
                due: &[],
                deadlines: &[],
            }
        }
    }

    #[test]
    fn tasks_land_in_their_window_within_daily_capacity() {
        let known = Known::new();
        // 10 h over 5 study days = 120 min a day.
        let input = known.input(10, &[Weekday::Sat, Weekday::Sun]);
        let tasks = vec![
            task("Read week 4 slides", 60, Some(day(6))),
            task("Review for the quiz", 90, Some(day(6))),
            task("Practice problems", 60, None),
        ];
        let output = schedule(&tasks, &input);
        assert!(output.unscheduled.is_empty(), "{:?}", output.unscheduled);
        let mut per_day: BTreeMap<NaiveDate, u32> = BTreeMap::new();
        for item in &output.plan.items {
            assert!(item.date >= day(5) && item.date <= day(11));
            assert!(!matches!(item.date.weekday(), Weekday::Sat | Weekday::Sun));
            *per_day.entry(item.date).or_default() += item.minutes.unwrap();
        }
        assert!(per_day.values().all(|&m| m <= 120), "{per_day:?}");
        // Both deadline tasks are on or before their latest day.
        for item in output
            .plan
            .items
            .iter()
            .filter(|i| i.title != "Practice problems")
        {
            assert!(item.date <= day(6), "{item:?}");
        }
        // Invented material ids are dropped, known ones kept.
        assert!(
            output
                .plan
                .items
                .iter()
                .all(|i| i.material_ids == vec!["m1".to_string()])
        );
        assert_eq!(output.dropped_material_ids, 3);
    }

    #[test]
    fn long_tasks_split_and_impossible_ones_are_unscheduled_with_a_reason() {
        let known = Known::new();
        let input = known.input(5, &[]); // 300 min / 7 days = 42 min a day
        let output = schedule(&[task("Big reading", 120, None)], &input);
        let parts: Vec<&StudyPlanItem> = output.plan.items.iter().collect();
        assert!(parts.len() >= 3, "{parts:?}");
        assert!(parts[0].title.ends_with(&format!("(1/{})", parts.len())));
        assert_eq!(parts.iter().map(|p| p.minutes.unwrap()).sum::<u32>(), 120);

        let tasks = vec![
            task("Due yesterday", 30, Some(day(4))),
            task("Too much for one day", 240, Some(day(5))),
            PlanTask {
                earliest: Some(day(20)),
                ..task("After the plan", 30, None)
            },
        ];
        let output = schedule(&tasks, &input);
        let reasons: Vec<UnscheduledReason> = output.unscheduled.iter().map(|u| u.reason).collect();
        assert_eq!(
            reasons,
            vec![
                UnscheduledReason::OutsideHorizon,
                UnscheduledReason::NoTimeBeforeLatest,
                UnscheduledReason::OutsideHorizon
            ]
        );
        assert!(output.plan.items.is_empty());
        // Every day off: nothing can be placed.
        let all_off = known.input(
            10,
            &[
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
                Weekday::Sat,
                Weekday::Sun,
            ],
        );
        let output = schedule(&[task("Anything", 30, None)], &all_off);
        assert_eq!(output.unscheduled[0].reason, UnscheduledReason::NoStudyDays);
    }

    #[test]
    fn urgent_and_high_priority_work_is_placed_first() {
        let known = Known::new();
        let input = known.input(2, &[]); // 45 min a day: one of them a day
        let low = PlanTask {
            material_ids: Vec::new(),
            priority: TaskPriority::Low,
            ..task("Low", 30, Some(day(5)))
        };
        let high = PlanTask {
            priority: TaskPriority::High,
            ..task("High", 30, Some(day(5)))
        };
        let output = schedule(&[low, high], &input);
        assert_eq!(output.plan.items.len(), 1);
        assert_eq!(output.plan.items[0].title, "High");
        assert_eq!(output.unscheduled[0].title, "Low");
    }

    #[test]
    fn unknown_courses_become_general_study_and_limits_hold() {
        let known = Known::new();
        let input = PlannerInput {
            horizon_days: 56,
            hours_per_week: 40,
            ..known.input(40, &[])
        };
        let mut many = Vec::new();
        for n in 0..250 {
            many.push(PlanTask {
                course_id: Some("made-up".into()),
                title: "x".repeat(400) + &n.to_string(),
                ..task("", 15, None)
            });
        }
        let output = schedule(&many, &input);
        assert_eq!(output.plan.items.len(), MAX_PLAN_ITEMS);
        assert!(output.plan.items.iter().all(|i| i.course_id.is_none()));
        assert!(
            output
                .plan
                .items
                .iter()
                .all(|i| i.title.chars().count() <= MAX_PLAN_TITLE_CHARS)
        );
        assert_eq!(
            output
                .unscheduled
                .iter()
                .filter(|u| u.reason == UnscheduledReason::TooManyItems)
                .count(),
            50
        );
        assert_eq!(output.plan.horizon_end, day(5) + Duration::days(55));
    }

    /// The days a task is on, with their minutes.
    fn days_of(output: &PlannerOutput, title: &str) -> Vec<(NaiveDate, u32)> {
        let items = output.plan.items.iter();
        let own = items.filter(|i| i.title == title || i.title.starts_with(&format!("{title} (")));
        own.map(|i| (i.date, i.minutes.unwrap())).collect()
    }

    /// What uses a material comes after its first reading: with the same latest day, when the
    /// reading may wait longer, and on the same day.
    #[test]
    fn a_material_is_read_before_it_is_used() {
        let known = Known::new();
        let of_kind = |kind, title: &str, latest| PlanTask {
            kind,
            ..task(title, 60, latest)
        };
        for latest in [Some(day(8)), Some(day(11)), None] {
            let mut urgent = of_kind(TaskKind::PrepareDeadline, "Work on A2 on your own", None);
            (urgent.priority, urgent.latest) = (TaskPriority::High, Some(day(8)));
            let tasks = [
                urgent,
                of_kind(TaskKind::Review, "Go over week 4", Some(day(8))),
                of_kind(TaskKind::Read, "Read week 4", latest),
            ];
            // 10 h over 5 study days = 120 min a day.
            let output = schedule(&tasks, &known.input(10, &[Weekday::Sat, Weekday::Sun]));
            assert!(output.unscheduled.is_empty());
            let titles: Vec<&str> = output.plan.items.iter().map(|i| &*i.title).collect();
            assert_eq!(titles[0], "Read week 4", "{latest:?}: {titles:?}");
            assert_eq!(days_of(&output, "Read week 4"), [(day(5), 60)]);
        }
        // Another course's material with the same id is another material.
        let mut elsewhere = of_kind(TaskKind::Read, "Read it elsewhere", None);
        elsewhere.course_id = None;
        let review = of_kind(TaskKind::Review, "Go over week 4", Some(day(5)));
        let output = schedule(&[elsewhere, review], &known.input(7, &[]));
        assert_eq!(days_of(&output, "Go over week 4"), [(day(5), 60)]);
        assert_eq!(days_of(&output, "Read it elsewhere"), [(day(6), 60)]);
        // A second reading comes after the first one, be it called catching up.
        for first in [TaskKind::Read, TaskKind::CatchUp] {
            let tasks = [
                of_kind(first, "Week 4", None),
                of_kind(TaskKind::Read, "Week 4 once more", Some(day(8))),
                of_kind(TaskKind::Practice, "Use week 4", Some(day(8))),
            ];
            let output = schedule(&tasks, &known.input(10, &[]));
            assert_eq!(days_of(&output, "Week 4"), [(day(5), 60)], "{first:?}");
            assert_eq!(days_of(&output, "Week 4 once more"), [(day(6), 60)]);
            assert_eq!(days_of(&output, "Use week 4"), [(day(7), 60)]);
        }
        // A second one doesn't wait for a first one that begins too late for what uses it.
        let of = |kind, title: &str, weeks: &[&str], earliest, latest| PlanTask {
            material_ids: weeks.iter().map(|week| week.to_string()).collect(),
            earliest,
            ..of_kind(kind, title, latest)
        };
        let week_5 = of(TaskKind::Read, "Week 5", &["w5"], Some(day(8)), None);
        let both = of(
            TaskKind::CatchUp,
            "Weeks 4 and 5",
            &["w4", "w5"],
            None,
            None,
        );
        let review = of(
            TaskKind::Review,
            "Go over week 4",
            &["w4"],
            None,
            Some(day(7)),
        );
        let output = schedule(&[week_5, both, review], &known.input(10, &[]));
        assert_eq!(days_of(&output, "Weeks 4 and 5"), [(day(5), 60)]);
        assert_eq!(days_of(&output, "Go over week 4"), [(day(6), 60)]);
        assert_eq!(days_of(&output, "Week 5"), [(day(8), 60)]);
        // One whose days are over isn't waited for, but the next one is.
        let tasks = [
            of_kind(TaskKind::Read, "Too late", Some(day(4))),
            of_kind(TaskKind::Read, "Week 4", None),
            of_kind(TaskKind::Review, "Go over week 4", Some(day(8))),
        ];
        let output = schedule(&tasks, &known.input(7, &[]));
        assert_eq!(days_of(&output, "Week 4"), [(day(5), 60)]);
        assert_eq!(days_of(&output, "Go over week 4"), [(day(6), 60)]);
    }

    /// One task that finds no room takes the order from no other: it is placed first instead.
    #[test]
    fn a_task_without_room_is_placed_first() {
        let mut known = Known::new();
        known.courses.insert("c2".into());
        let tests = ["c1", "c2"].map(|course| (course.to_string(), day(16)));
        let input = PlannerInput {
            horizon_days: 14,
            tests: &tests,
            ..known.input(10, &[])
        };
        let of = |course: &str, material: &str, kind, title: &str, latest| PlanTask {
            course_id: Some(course.into()),
            kind,
            material_ids: vec![material.into()],
            ..task(title, 60, latest)
        };
        let mut last = of("c1", "m1", TaskKind::Review, "Last look", Some(day(15)));
        last.priority = TaskPriority::High;
        let mut only_day = of("c2", "m2", TaskKind::Review, "Only day", Some(day(15)));
        only_day.earliest = Some(day(15));
        let tasks = [
            of("c1", "m1", TaskKind::Read, "Read week 5", Some(day(15))),
            last,
            only_day,
            of("c3", "m3", TaskKind::Practice, "Use week 6", None),
            of("c3", "m3", TaskKind::Read, "Read week 6", None),
        ];
        // 10 h a week: 85 minutes a day.
        let output = schedule(&tasks, &input);
        assert!(output.unscheduled.is_empty());
        assert_eq!(days_of(&output, "Only day"), [(day(15), 60)]);
        assert_eq!(days_of(&output, "Last look"), [(day(14), 60)]);
        assert_eq!(days_of(&output, "Read week 5"), [(day(5), 60)]);
        assert_eq!(days_of(&output, "Read week 6"), [(day(6), 60)]);
        assert_eq!(days_of(&output, "Use week 6"), [(day(7), 60)]);

        // Also when it is its own reading that takes its room: it goes before that one then, and
        // the rest of the plan stays as it was.
        let tests = [("c2".to_string(), day(15))];
        let input = PlannerInput {
            horizon_days: 14,
            tests: &tests,
            ..known.input(10, &[])
        };
        let tasks = [
            of("c1", "m1", TaskKind::Read, "Read week 4", None),
            of("c1", "m1", TaskKind::Practice, "Use week 4", Some(day(5))),
            of("c2", "m2", TaskKind::Review, "Go over it", Some(day(14))),
            of("c3", "m3", TaskKind::Read, "Read week 5", None),
            of("c3", "m3", TaskKind::Practice, "Use week 5", Some(day(8))),
        ];
        let output = schedule(&tasks, &input);
        assert!(output.unscheduled.is_empty());
        assert_eq!(days_of(&output, "Use week 4"), [(day(5), 60)]);
        assert_eq!(days_of(&output, "Read week 4"), [(day(6), 60)]);
        assert_eq!(days_of(&output, "Read week 5"), [(day(7), 60)]);
        assert_eq!(days_of(&output, "Use week 5"), [(day(8), 60)]);
        assert_eq!(days_of(&output, "Go over it"), [(day(14), 60)]);
    }

    /// Blocks of work due close together and a reading that one of them uses: each try for an order
    /// loses one block more, so there are as many tries as the list needs.
    #[test]
    fn many_blocks_of_work_keep_their_order_and_their_minutes() {
        let mut known = Known::new();
        known.courses.insert("c2".into());
        // 4 h a week, 45 minutes a day. `on(0)` is the plan's first day.
        let on = |days: u32| day(5 + days);
        let tests = [("c2".to_string(), on(21))];
        let input = PlannerInput {
            horizon_days: 28,
            tests: &tests,
            ..known.input(4, &[])
        };
        let of = |course: &str, kind, title: &str, materials: &[&str], latest| PlanTask {
            course_id: Some(course.into()),
            kind,
            material_ids: materials.iter().map(|id| id.to_string()).collect(),
            ..task(title, 45, latest)
        };
        let block = |course: &str, title: &str, materials: &[&str], latest| PlanTask {
            priority: TaskPriority::High,
            ..of(
                course,
                TaskKind::PrepareDeadline,
                title,
                materials,
                Some(latest),
            )
        };
        let tasks = [
            of("c1", TaskKind::Read, "Read Lec 5", &["m5"], None),
            block("c1", "Work on A2, part one", &["m5"], on(6)),
            block("c1", "Work on A2, part two", &[], on(6)),
            block("c1", "Work on A2, part three", &[], on(6)),
            block("c2", "Work on the essay, part one", &[], on(7)),
            block("c2", "Work on the essay, part two", &[], on(7)),
            block("c2", "Work on the essay, part three", &[], on(7)),
            of("c2", TaskKind::Read, "Read W3", &["w3"], None),
            of("c2", TaskKind::Review, "Go over W3", &["w3"], Some(on(20))),
        ];
        let output = schedule(&tasks, &input);
        assert!(output.unscheduled.is_empty(), "{:?}", output.unscheduled);
        for task in &tasks {
            let days = days_of(&output, &task.title);
            let [(_, 45)] = days[..] else {
                panic!("{}: {days:?}", task.title);
            };
        }
        assert!(days_of(&output, "Read W3")[0].0 < days_of(&output, "Go over W3")[0].0);
    }

    /// Two assignments due close together, with time to spare before their days: an order in
    /// which nothing is lost is found every time.
    #[test]
    fn work_that_fits_before_its_days_never_loses_the_order() {
        let mut rng = Rng(0x5DEE_CE66_D1CE_4E5B);
        let mut known = Known::new();
        known.courses.insert("c2".into());
        let mut plans = 0;
        for round in 0..2000 {
            let hours = 4 + rng.below(9) as u32;
            let input = PlannerInput {
                horizon_days: 28,
                ..known.input(hours, &[])
            };
            let per_day = minutes_per_day(hours, &[]);
            let mut tasks = Vec::new();
            let mut due = Vec::new();
            for course in ["c1", "c2"] {
                let latest = 3 + rng.below(7) as u32;
                let of = |kind, title: &str, minutes, materials: &[&str], latest| PlanTask {
                    course_id: Some(course.into()),
                    kind,
                    material_ids: materials.iter().map(|id| id.to_string()).collect(),
                    ..task(title, minutes, latest)
                };
                tasks.push(of(
                    TaskKind::Read,
                    "Read",
                    30 + 15 * rng.below(3) as u32,
                    &["m"],
                    None,
                ));
                for at in 0..2 + rng.below(3) {
                    let minutes = (30 + 15 * rng.below(3) as u32).min(per_day);
                    let materials: &[&str] = if at == 0 { &["m"] } else { &[] };
                    let latest = Some(day(5 + latest));
                    tasks.push(PlanTask {
                        priority: TaskPriority::High,
                        ..of(
                            TaskKind::PrepareDeadline,
                            "Work on it",
                            minutes,
                            materials,
                            latest,
                        )
                    });
                    due.push((latest, minutes));
                }
            }
            // Up to 85% of the time before each day is spoken for.
            let fits = (4..=10).all(|days: u32| {
                let before = due
                    .iter()
                    .filter(|(latest, _)| *latest <= Some(day(4 + days)));
                let wanted: u32 = before.map(|(_, minutes)| minutes).sum();
                let weeks = week_minutes(hours);
                let time = (days.min(7) * per_day).min(weeks) + (days.saturating_sub(7)) * per_day;
                wanted * 100 <= time * 85
            });
            if !fits {
                continue;
            }
            plans += 1;
            let frame = Frame::new(&tasks, &input);
            let plain = frame.place_plainly(even_share(hours, &[]));
            let placed = frame.place_in_order(&have_a_place(&plain), MAX_TRIES);
            assert!(placed.is_some(), "round {round}");
        }
        assert!(plans > 500, "{plans}");
    }

    /// A reading that takes two days anyway doesn't wait for two empty ones.
    #[test]
    fn a_reading_of_two_days_begins_when_two_days_have_room_for_it() {
        let known = Known::new();
        let tests = [("c1".to_string(), day(18))];
        // 10 h a week: 85 minutes a day.
        let input = PlannerInput {
            horizon_days: 14,
            tests: &tests,
            ..known.input(10, &[])
        };
        let of = |kind, title: &str, minutes, latest: Option<u32>| PlanTask {
            kind,
            material_ids: vec!["ch4".into()],
            ..task(title, minutes, latest.map(day))
        };
        let plan = |minutes| {
            let mut tasks = vec![
                of(TaskKind::Read, "Read Chapter 4", minutes, None),
                of(TaskKind::Practice, "Problems of chapter 4", 60, None),
                PlanTask {
                    priority: TaskPriority::High,
                    ..of(TaskKind::Review, "Go over chapter 4", 45, Some(17))
                },
            ];
            // A short block of other work on each of the first ten days.
            for latest in [8, 8, 9, 9, 11, 12, 13, 14, 15, 15] {
                tasks.push(PlanTask {
                    course_id: None,
                    material_ids: Vec::new(),
                    priority: TaskPriority::High,
                    ..of(TaskKind::PrepareDeadline, "Other work", 30, Some(latest))
                });
            }
            schedule(&tasks, &input)
        };
        let output = plan(100);
        assert_eq!(
            days_of(&output, "Read Chapter 4"),
            [(day(5), 55), (day(6), 45)]
        );
        assert_eq!(days_of(&output, "Problems of chapter 4"), [(day(15), 60)]);
        assert_eq!(days_of(&output, "Go over chapter 4"), [(day(17), 45)]);
        // An empty day takes this one whole, as it does one of 85 minutes.
        assert_eq!(days_of(&plan(90), "Read Chapter 4"), [(day(15), 85)]);
    }

    /// Also one that is only a little longer than a short study day.
    #[test]
    fn a_reading_just_longer_than_a_day_doesn_t_wait_for_an_empty_one() {
        let known = Known::new();
        let input = PlannerInput {
            horizon_days: 14,
            ..known.input(3, &[])
        };
        let of = |kind, title: &str, minutes, latest| PlanTask {
            kind,
            material_ids: vec!["m1".into()],
            ..task(title, minutes, latest)
        };
        for (minutes, second) in [(50, 20), (55, 25), (59, 29), (60, 30)] {
            let tasks = [
                PlanTask {
                    priority: TaskPriority::High,
                    material_ids: Vec::new(),
                    ..of(TaskKind::PrepareDeadline, "Start A1", 15, Some(day(5)))
                },
                of(TaskKind::Read, "Read chapter 4", minutes, None),
                of(TaskKind::Practice, "Problems", 45, None),
            ];
            let output = schedule(&tasks, &input);
            let read = days_of(&output, "Read chapter 4");
            assert_eq!(read, [(day(5), 30), (day(6), second)], "{minutes} minutes");
        }
    }

    /// A long reading on what the first days have left can take the only place of a short task: it
    /// waits for an empty day then.
    #[test]
    fn a_long_reading_takes_no_other_task_s_place() {
        use TaskKind::{Practice, PrepareDeadline, Read, Review};
        use TaskPriority::{High, Low, Normal};
        let known = Known::new();
        let after = |days: i64| day(25) + Duration::days(days);
        let tests = [("c1".to_string(), after(2))];
        let input = PlannerInput {
            start: after(0),
            horizon_days: 14,
            tests: &tests,
            ..known.input(10, &[Weekday::Sun])
        };
        let tasks = [
            (Read, "Read week 1", "w1", 90, Normal, [None, None]),
            (Read, "Read week 2", "w2", 150, Normal, [Some(3), None]),
            (Practice, "Problems 2", "w2", 45, Normal, [Some(3), None]),
            (Read, "Read week 3", "w3", 45, Normal, [Some(12), None]),
            (Practice, "Problems 3", "w3", 45, Low, [Some(12), None]),
            (PrepareDeadline, "A1 part 1", "", 45, High, [None, None]),
            (PrepareDeadline, "A1 part 2", "", 90, High, [None, None]),
            (PrepareDeadline, "A1 part 3", "", 30, High, [None, None]),
            (PrepareDeadline, "A1 part 4", "", 45, High, [None, None]),
            (PrepareDeadline, "A2 part 1", "", 45, High, [None, None]),
            (PrepareDeadline, "A2 part 2", "", 90, High, [None, None]),
            (PrepareDeadline, "A2 part 3", "", 60, High, [None, None]),
            (PrepareDeadline, "A2 part 4", "", 90, High, [None, None]),
            (Review, "Last review", "w1", 60, High, [None, Some(1)]),
        ];
        let tasks = tasks.map(
            |(kind, title, material, minutes, priority, window)| PlanTask {
                kind,
                priority,
                material_ids: (!material.is_empty())
                    .then(|| material.into())
                    .into_iter()
                    .collect(),
                earliest: window[0].map(after),
                ..task(title, minutes, window[1].map(after))
            },
        );
        let frame = Frame::new(&tasks, &input);
        let on_the_first_days = frame.place_all();
        assert_eq!(on_the_first_days[4], [], "the example shows nothing");
        let output = schedule(&tasks, &input);
        assert_eq!(output.unscheduled, []);
        assert_eq!(days_of(&output, "Problems 3"), [(after(13), 45)]);
        let read = days_of(&output, "Read week 2");
        let practised = days_of(&output, "Problems 2");
        assert!(read.last().unwrap().0 < practised[0].0, "{read:?}");
    }

    /// With few hours a week the prompt's study day is longer than an even share of them: a task
    /// of a whole one with a single possible day isn't lost while there is room for all.
    #[test]
    fn a_whole_study_day_with_one_possible_day_is_kept() {
        let known = Known::new();
        let of = |kind, title: &str, course: &str, window: [Option<u32>; 2]| PlanTask {
            kind,
            course_id: Some(course.into()),
            material_ids: Vec::new(),
            earliest: window[0].map(day),
            ..task(title, 45, window[1].map(day))
        };
        let last = |title: &str, course: &str, window| PlanTask {
            priority: TaskPriority::High,
            ..of(TaskKind::Review, title, course, window)
        };
        for hours in [3, 4, 5] {
            let tests = [("c1".to_string(), day(12))];
            let input = PlannerInput {
                tests: &tests,
                ..known.input(hours, &[])
            };
            let tasks = [
                of(TaskKind::Read, "Read the week 2 notes", "c1", [None, None]),
                last("Go over week 2", "c1", [None, Some(11)]),
                of(
                    TaskKind::Practice,
                    "Practice problems",
                    "c1",
                    [Some(11), None],
                ),
            ];
            let output = schedule(&tasks, &input);
            assert_eq!(output.unscheduled, [], "{hours} hours");
            assert_eq!(days_of(&output, "Go over week 2"), [(day(10), 45)]);
            assert_eq!(days_of(&output, "Practice problems"), [(day(11), 45)]);

            let tests = ["a", "b"].map(|course| (course.to_string(), day(12)));
            let courses: HashSet<String> = ["a", "b"].map(String::from).into();
            let input = PlannerInput {
                horizon_days: 14,
                tests: &tests,
                known_course_ids: &courses,
                ..known.input(hours, &[])
            };
            let tasks = [
                of(TaskKind::Read, "Read A", "a", [None, None]),
                of(TaskKind::Read, "Read B", "b", [None, None]),
                last("Last review A", "a", [None, Some(11)]),
                last("Last review B", "b", [Some(11), Some(11)]),
            ];
            let output = schedule(&tasks, &input);
            assert_eq!(output.unscheduled, [], "{hours} hours");
            assert_eq!(days_of(&output, "Last review A"), [(day(10), 45)]);
            assert_eq!(days_of(&output, "Last review B"), [(day(11), 45)]);
        }
    }

    /// One task of a whole study day that can't be kept doesn't cost the others their places.
    #[test]
    fn whole_study_days_are_kept_one_by_one() {
        let known = Known::new();
        let tests = ["a", "b"].map(|course| (course.to_string(), day(12)));
        let of = |kind, title: &str, course: &str, minutes, window: [Option<u32>; 2]| PlanTask {
            kind,
            course_id: Some(course.into()),
            material_ids: Vec::new(),
            priority: TaskPriority::High,
            earliest: window[0].map(day),
            ..task(title, minutes, window[1].map(day))
        };
        let own = "Work on C1 on your own";
        let tasks = [
            of(TaskKind::Review, "Last review A", "a", 45, [None, Some(11)]),
            of(TaskKind::Review, "Last review B", "b", 45, [Some(11); 2]),
            PlanTask {
                priority: TaskPriority::Normal,
                ..of(TaskKind::Read, "Read X", "d", 20, [Some(7); 2])
            },
            of(TaskKind::PrepareDeadline, own, "c", 45, [Some(7); 2]),
        ];
        for hours in [3, 4, 5] {
            let input = PlannerInput {
                horizon_days: 14,
                tests: &tests,
                ..known.input(hours, &[])
            };
            let output = schedule(&tasks, &input);
            let left: Vec<&str> = output.unscheduled.iter().map(|u| &u.title[..]).collect();
            assert_eq!(left, [own], "{hours} hours");
            assert_eq!(days_of(&output, "Last review A"), [(day(10), 45)]);
            assert_eq!(days_of(&output, "Last review B"), [(day(11), 45)]);
        }
    }

    /// The last review before a test takes no other task's only place by waiting for the last days.
    #[test]
    fn a_late_last_review_takes_no_other_task_s_place() {
        use TaskKind::{Practice, PrepareDeadline, Read, Review};
        use TaskPriority::{High, Low, Normal};
        let known = Known::new();
        let after = |days: i64| day(5) + Duration::days(days);
        let tests = [("c2".to_string(), after(9))];
        let input = PlannerInput {
            horizon_days: 14,
            tests: &tests,
            ..known.input(3, &[])
        };
        let tasks = [
            ("c5", Read, "w2", 30, Normal, [None, None]),
            ("c5", Review, "w1", 30, Normal, [None, Some(3)]),
            ("c5", Practice, "w2", 60, Low, [None, None]),
            ("c2", PrepareDeadline, "", 80, High, [None, None]),
            ("c3", Read, "", 30, Normal, [None, None]),
            ("c4", Review, "", 80, Normal, [None, None]),
            ("c0", Read, "", 45, Normal, [None, None]),
            ("c2", Review, "w3", 30, Normal, [None, Some(8)]),
            ("c2", Read, "w3", 80, Normal, [Some(8), None]),
            ("c5", Read, "w1", 45, Normal, [None, None]),
        ];
        let tasks = tasks.map(
            |(course, kind, material, minutes, priority, window)| PlanTask {
                kind,
                priority,
                course_id: Some(course.into()),
                material_ids: if material.is_empty() {
                    Vec::new()
                } else {
                    vec![material.into()]
                },
                earliest: window[0].map(after),
                ..task("A task", minutes, window[1].map(after))
            },
        );
        let frame = Frame::new(&tasks, &input);
        let without_a_place = |places: &Places| places.iter().filter(|p| p.is_empty()).count();
        assert_eq!(without_a_place(&frame.place_all()), 3, "shows nothing");
        assert_eq!(schedule(&tasks, &input).unscheduled.len(), 2);
    }

    /// A last review that can't wait for a late reading stays near its test all the same.
    #[test]
    fn the_last_review_is_late_also_without_its_reading() {
        let known = Known::new();
        let tests = [("c1".to_string(), day(16))];
        let input = PlannerInput {
            horizon_days: 14,
            tests: &tests,
            ..known.input(10, &[])
        };
        let of = |kind, title: &str, materials: &[&str]| PlanTask {
            kind,
            material_ids: materials.iter().map(|id| id.to_string()).collect(),
            ..task(title, 60, None)
        };
        let tasks = [
            PlanTask {
                earliest: Some(day(15)),
                ..of(TaskKind::Read, "Read week 6", &["w6"])
            },
            of(TaskKind::Read, "Read week 5", &["w5"]),
            PlanTask {
                priority: TaskPriority::High,
                latest: Some(day(15)),
                ..of(TaskKind::Review, "Go over weeks 5 and 6", &["w5", "w6"])
            },
        ];
        let output = schedule(&tasks, &input);
        assert_eq!(days_of(&output, "Read week 6"), [(day(15), 60)]);
        assert_eq!(days_of(&output, "Go over weeks 5 and 6"), [(day(14), 60)]);
        assert_eq!(days_of(&output, "Read week 5"), [(day(5), 60)]);
    }

    /// No day holds a task longer than a day: a reading that others wait for isn't put together
    /// from what the first days have left while an empty one takes it in fewer parts.
    #[test]
    fn a_reading_longer_than_a_day_isn_t_put_together_from_scraps() {
        let known = Known::new();
        // 10 h a week: 85 minutes a day.
        let input = PlannerInput {
            horizon_days: 14,
            ..known.input(10, &[])
        };
        let of = |kind, title: &str, minutes, materials: &[&str]| PlanTask {
            kind,
            material_ids: materials.iter().map(|id| id.to_string()).collect(),
            ..task(title, minutes, None)
        };
        let mut tasks = vec![
            of(TaskKind::Read, "Read Lecture 5", 60, &["l5"]),
            of(TaskKind::Read, "Read Lecture 6", 60, &["l6"]),
            of(TaskKind::Read, "Read Lecture 7", 60, &["l7"]),
            of(TaskKind::Read, "Read Chapter 4", 90, &["c4"]),
            of(
                TaskKind::Practice,
                "Practise lectures 5-7",
                60,
                &["l5", "l6", "l7"],
            ),
            of(TaskKind::Practice, "Problems of chapter 4", 60, &["c4"]),
        ];
        let output = schedule(&tasks, &input);
        assert!(output.unscheduled.is_empty());
        assert_eq!(days_of(&output, "Read Chapter 4"), [(day(8), 85)]);
        assert!(days_of(&output, "Problems of chapter 4")[0].0 > day(8));
        // With no empty day before it is needed, what is left has to do.
        tasks[5].latest = Some(day(8));
        for lecture in &mut tasks[..3] {
            lecture.latest = Some(day(7));
        }
        let output = schedule(&tasks, &input);
        assert_eq!(
            days_of(&output, "Read Chapter 4"),
            [(day(5), 25), (day(6), 25), (day(7), 25), (day(8), 15)]
        );
        assert_eq!(days_of(&output, "Problems of chapter 4"), [(day(8), 60)]);
    }

    /// Without an empty day in its window, a long reading takes what the first days have left.
    #[test]
    fn a_long_reading_takes_what_is_left_when_no_day_is_empty() {
        let days = [day(5), day(6), day(7), day(8)];
        let mut time = Time {
            start: day(5),
            kept: 0,
            per_day: 85,
            room_first: false,
            days: days.iter().map(|day| (*day, 85)).collect(),
            weeks: vec![600],
        };
        for taken in days {
            time.take(taken, 60);
        }
        let window = Window {
            low: day(5),
            high: day(8),
            without: &[],
            late: false,
        };
        let parts = time.fit(window, 90, Prefer::First);
        let expected = vec![(day(5), 25), (day(6), 25), (day(7), 25), (day(8), 15)];
        assert_eq!(parts, Some(expected));
        // More than the window has left: nothing is taken.
        time.give_back(day(8), 15);
        let before = time.days.clone();
        assert_eq!(time.fit(window, 60, Prefer::First), None);
        assert_eq!(time.days, before);
    }

    /// A first day after the last one is a slip of the model's: the last day counts.
    #[test]
    fn a_first_day_after_the_last_one_is_left_out() {
        let known = Known::new();
        let tests = [("c1".to_string(), day(14))];
        let input = PlannerInput {
            horizon_days: 14,
            tests: &tests,
            ..known.input(10, &[])
        };
        let review = PlanTask {
            kind: TaskKind::Review,
            earliest: Some(day(14)),
            ..task("Last look", 60, Some(day(13)))
        };
        // The last day before the plan, and the first one after it, still are no days of it.
        let over = PlanTask {
            earliest: Some(day(6)),
            ..task("Due yesterday", 30, Some(day(4)))
        };
        let later = PlanTask {
            earliest: Some(day(25)),
            ..task("After the plan", 30, None)
        };
        let output = schedule(&[review, over, later], &input);
        assert_eq!(days_of(&output, "Last look"), [(day(13), 60)]);
        let reasons: Vec<_> = (output.unscheduled.iter())
            .map(|task| (&*task.title, task.reason))
            .collect();
        let outside = UnscheduledReason::OutsideHorizon;
        assert_eq!(
            reasons,
            [("Due yesterday", outside), ("After the plan", outside)]
        );
    }

    /// A course's last review stands right before its test, never on its day while there is room
    /// before it. What comes before it, and work for an assignment, stays early.
    #[test]
    fn the_last_review_is_right_before_the_test() {
        let known = Known::new();
        let tests = [("c1".to_string(), day(10))];
        let input = PlannerInput {
            tests: &tests,
            ..known.input(14, &[])
        };
        let review = |title: &str, latest| PlanTask {
            kind: TaskKind::Review,
            material_ids: Vec::new(),
            ..task(title, 60, Some(latest))
        };
        for latest in [day(9), day(10)] {
            let tasks = [
                review("Weeks 1 to 4", latest),
                review("Everything once more", latest),
                PlanTask {
                    kind: TaskKind::PrepareDeadline,
                    ..review("Work on A2 on your own", latest)
                },
            ];
            let output = schedule(&tasks, &input);
            assert_eq!(days_of(&output, "Everything once more"), [(day(9), 60)]);
            assert_eq!(days_of(&output, "Work on A2 on your own"), [(day(5), 60)]);
            assert_eq!(days_of(&output, "Weeks 1 to 4"), [(day(6), 60)]);
        }
        // Never on its day, not even when the days before are off or gone, and a review without a
        // latest day passes over it.
        let late = PlannerInput {
            start: day(10),
            ..input
        };
        let tasks = [
            review("Everything once more", day(10)),
            PlanTask {
                latest: None,
                ..review("Week 5", day(10))
            },
            PlanTask {
                kind: TaskKind::PrepareDeadline,
                ..review("Work on A2 on your own", day(10))
            },
        ];
        let output = schedule(&tasks, &late);
        assert!(days_of(&output, "Everything once more").is_empty());
        // (There is time on the test's day, so "no time left before it's due" would be wrong.)
        let reason = output.unscheduled[0].reason;
        assert_eq!(reason, UnscheduledReason::NoStudyDays);
        assert_eq!(days_of(&output, "Week 5"), [(day(11), 60)]);
        assert_eq!(days_of(&output, "Work on A2 on your own"), [(day(10), 60)]);
        // Of a split one too, every part.
        let long = PlanTask {
            minutes: 240,
            ..review("Everything once more", day(9))
        };
        let output = schedule(&[long], &input);
        let days = days_of(&output, "Everything once more");
        assert_eq!(days, [(day(8), 120), (day(9), 120)]);
        // Of two tests on two days, before the first.
        let two = [("c1".to_string(), day(10)), ("c1".to_string(), day(11))];
        let two = PlannerInput {
            tests: &two,
            ..known.input(14, &[])
        };
        let output = schedule(&[review("Everything once more", day(10))], &two);
        assert_eq!(days_of(&output, "Everything once more"), [(day(9), 60)]);
        // The student's own work on an assignment isn't taken for it, practice is.
        let of_kind = |kind, title: &str| PlanTask {
            kind,
            ..review(title, day(9))
        };
        let tasks = [
            of_kind(TaskKind::Practice, "Practice for the quiz"),
            of_kind(TaskKind::PrepareDeadline, "Work on A2 on your own"),
        ];
        let output = schedule(&tasks, &input);
        assert_eq!(days_of(&output, "Practice for the quiz"), [(day(9), 60)]);
        assert_eq!(days_of(&output, "Work on A2 on your own"), [(day(5), 60)]);
        let output = schedule(&tasks[1..], &input);
        assert_eq!(days_of(&output, "Work on A2 on your own"), [(day(5), 60)]);
        // Without a test, or for another course's, as early as everything else.
        let output = schedule(&[review("Go over it", day(9))], &known.input(14, &[]));
        assert_eq!(days_of(&output, "Go over it"), [(day(5), 60)]);
    }

    /// What is due after the plan's last day may use every day of the plan, the last one too, and
    /// the last review before a test then is on the last day, not left out or put early.
    #[test]
    fn a_deadline_after_the_plan_leaves_all_its_days() {
        let known = Known::new();
        // The plan is day 5 to day 9.
        for test in [day(10), day(12)] {
            let tests = [("c1".to_string(), test)];
            let input = PlannerInput {
                tests: &tests,
                horizon_days: 5,
                ..known.input(7, &[])
            };
            let of = |kind, title: &str, minutes| PlanTask {
                kind,
                material_ids: Vec::new(),
                ..task(title, minutes, Some(test))
            };
            let tasks = [
                of(TaskKind::PrepareDeadline, "Work on A2 on your own", 240),
                of(TaskKind::Review, "Everything once more", 45),
            ];
            let output = schedule(&tasks, &input);
            assert!(output.unscheduled.is_empty(), "{:?}", output.unscheduled);
            let review = days_of(&output, "Everything once more");
            assert_eq!(review, [(day(9), 45)], "{test}");
            let full = [
                of(TaskKind::PrepareDeadline, "Work on A2 on your own", 240),
                of(
                    TaskKind::PrepareDeadline,
                    "Work on the essay on your own",
                    60,
                ),
            ];
            let output = schedule(&full, &input);
            let last = output.plan.items.iter().map(|item| item.date).max();
            assert_eq!(last, Some(day(9)), "{test}: {:?}", output.plan.items);
        }
    }

    /// A review that has only the test's own day can't be placed, and its reading is still done
    /// before the test.
    #[test]
    fn the_reading_of_a_review_without_a_day_comes_before_the_test() {
        let known = Known::new();
        let tests = [("c1".to_string(), day(12))];
        let input = PlannerInput {
            start: day(7),
            days_off: &[Weekday::Sat, Weekday::Sun],
            tests: &tests,
            ..known.input(10, &[])
        };
        let other = |title: &str| PlanTask {
            kind: TaskKind::PrepareDeadline,
            material_ids: Vec::new(),
            ..task(title, 60, Some(day(9)))
        };
        let tasks = [
            PlanTask {
                kind: TaskKind::Review,
                earliest: Some(day(10)),
                ..task("Everything once more", 45, Some(day(12)))
            },
            task("Read the week 5 notes", 60, None),
            other("Work on A1 on your own"),
            other("Work on A2 on your own"),
            other("Work on A3 on your own"),
        ];
        let output = schedule(&tasks, &input);
        assert_eq!(output.unscheduled.len(), 1);
        assert_eq!(output.unscheduled[0].reason, UnscheduledReason::NoStudyDays);
        let read = days_of(&output, "Read the week 5 notes");
        assert!(read.iter().all(|(on, _)| *on < day(12)), "{read:?}");
    }

    /// A block of the student's own work, with its first and its last day.
    fn block(title: &str, minutes: u32, first: u32, last: u32) -> PlanTask {
        PlanTask {
            kind: TaskKind::PrepareDeadline,
            material_ids: Vec::new(),
            priority: TaskPriority::High,
            earliest: Some(day(first)),
            ..task(title, minutes, Some(day(last)))
        }
    }

    /// The plan's items with their days, in its order.
    fn shown(output: &PlannerOutput) -> Vec<(&str, NaiveDate)> {
        assert!(output.unscheduled.is_empty(), "{:?}", output.unscheduled);
        let items = output.plan.items.iter();
        items.map(|item| (&*item.title, item.date)).collect()
    }

    /// "Finish and check" goes before "Work on" by its kind, and took the first empty day: the two
    /// change places. On one day they are shown in the model's order too.
    #[test]
    fn blocks_of_one_work_keep_the_models_order() {
        let known = Known::new();
        let due = [("c1".to_string(), day(11))];
        // Two hours on Monday, Tuesday, Thursday and Friday.
        let input = PlannerInput {
            due: &due,
            ..known.input(8, &[Weekday::Wed, Weekday::Sat, Weekday::Sun])
        };
        let of = |kind, task| PlanTask { kind, ..task };
        let work = of(
            TaskKind::Practice,
            block("Work on A1 on your own", 90, 6, 11),
        );
        let finish = block("Finish and check A1", 60, 8, 11);
        let tasks = [
            of(TaskKind::Read, block("Read the case", 120, 5, 5)),
            of(TaskKind::Review, block("Go over the case", 45, 6, 6)),
            work.clone(),
            finish.clone(),
        ];
        let output = schedule(&tasks, &input);
        let blocks = [(&*work.title, day(8)), (&*finish.title, day(9))];
        assert_eq!(shown(&output)[2..], blocks);
        let one_day = PlannerInput {
            horizon_days: 1,
            ..known.input(14, &[])
        };
        let both = [(work, 60), (finish, 30)].map(|(task, minutes)| PlanTask {
            minutes,
            earliest: None,
            ..task
        });
        let output = schedule(&both, &one_day);
        let blocks = both.each_ref().map(|task| (&*task.title, day(5)));
        assert_eq!(shown(&output), blocks);
    }

    /// The same for blocks with different last days, unless something is due between those: then
    /// they are for two pieces of work, whatever their titles say, and stay where they are.
    #[test]
    fn blocks_with_different_last_days_are_in_order_if_they_are_for_one_work() {
        let known = Known::new();
        // One hour a week.
        let tasks = [
            PlanTask {
                material_ids: Vec::new(),
                ..task("Read the source", 30, Some(day(11)))
            },
            block("Work on A1: sources", 30, 6, 13),
            block("Work on A1: main work", 30, 9, 14),
            block("Work on A1: final check", 30, 13, 15),
        ];
        let plan = |due: &[(String, NaiveDate)]| {
            let input = PlannerInput {
                horizon_days: 14,
                due,
                ..known.input(1, &[])
            };
            let output = schedule(&tasks, &input);
            shown(&output)[1..]
                .iter()
                .map(|&(title, on)| (title.to_string(), on))
                .collect::<Vec<_>>()
        };
        let days = |titles: [usize; 3]| -> Vec<(String, NaiveDate)> {
            let titles = titles.map(|at| tasks[at].title.clone());
            titles.into_iter().zip([day(9), day(12), day(13)]).collect()
        };
        let on = |course: &str, last| (course.to_string(), day(last));
        assert_eq!(plan(&[on("c1", 15)]), days([1, 2, 3]));
        let other = [on("c1", 15), on("c2", 13)];
        assert_eq!(plan(&other), days([1, 2, 3]), "another course");
        assert_eq!(plan(&[on("c1", 13), on("c1", 15)]), days([2, 1, 3]));
        assert_eq!(plan(&[]), days([1, 2, 3]), "no date is known");
        // The plan ends on the 11th, where last days after it, and tasks with none, end too.
        let input = known.input(14, &[]);
        let work = block("Work on A2", 60, 6, 14);
        let check = PlanTask {
            latest: None,
            ..block("Check A2", 60, 5, 5)
        };
        assert_eq!(
            shown(&schedule(&[work, check], &input)),
            [("Work on A2", day(6)), ("Check A2", day(7))]
        );
        let later = block("Finish the report", 120, 8, 12);
        let sooner = block("Work on the report", 90, 5, 11);
        assert_eq!(
            shown(&schedule(&[later, sooner], &input)),
            [
                ("Work on the report", day(5)),
                ("Finish the report", day(8))
            ]
        );
    }

    /// Only blocks whose titles name the same work wait for each other: an assignment isn't put off
    /// for what prepares for a quiz, an exam or a class, or for another assignment.
    #[test]
    fn an_assignment_does_not_wait_for_other_work() {
        let known = Known::new();
        let of = |days: &[u32]| -> Vec<(String, NaiveDate)> {
            let days = days.iter().map(|on| ("c1".to_string(), day(*on)));
            days.collect()
        };
        for (tests, due) in [(of(&[10]), of(&[14])), (of(&[]), of(&[]))] {
            let input = PlannerInput {
                horizon_days: 14,
                tests: &tests,
                due: &due,
                ..known.input(10, &[])
            };
            for (kind, title) in [
                (TaskKind::Practice, "Do the practice midterm on your own"),
                (TaskKind::Practice, "Solve old problems on your own"),
                (TaskKind::Practice, "Do old A2 questions on your own"),
                (
                    TaskKind::PrepareDeadline,
                    "Make a formula sheet on your own",
                ),
                (
                    TaskKind::PrepareDeadline,
                    "Prepare for the final on your own",
                ),
                (
                    TaskKind::PrepareDeadline,
                    "Prepare questions for the tutorial",
                ),
                (TaskKind::PrepareDeadline, "Work on A1 on your own"),
                (TaskKind::PrepareDeadline, "独立完成期中模拟卷"),
            ] {
                for (work, last) in [("Work on A2 on your own", 14), ("独立完成 A2", 9)] {
                    let other = PlanTask {
                        kind,
                        ..block(title, 30, 8, 9)
                    };
                    let review = PlanTask {
                        kind: TaskKind::Review,
                        ..block("Last review", 60, 8, 9)
                    };
                    let tasks = [other, review, block(work, 60, 5, last)];
                    let output = schedule(&tasks, &input);
                    assert!(output.unscheduled.is_empty(), "{title}");
                    assert_eq!(days_of(&output, work)[0].0, day(5), "{title}, {work}");
                }
            }
        }
    }

    /// Which titles name one piece of work.
    #[test]
    fn titles_name_one_work_by_its_words_and_number() {
        let one = |a: &str, b: &str| name_one_work(&names_in(a), &names_in(b));
        for (a, b) in [
            ("Work on A2 on your own", "Finish and check A2"),
            ("Work on Case note 1 on your own", "Check Case note 1"),
            (
                "Work on Lab 3 on your own (part 1)",
                "Finish Lab 3 (part 2)",
            ),
            ("Implement and test A1", "Finish A1 on your own"),
            ("Plan Essay 2", "Write Essay 2 on your own, part 3"),
            ("Work on the map assignment", "Hand in the map assignment"),
            ("Outline the essay", "Finish Essay 2 on your own"),
            ("Work on the term paper", "Check the term paper"),
            ("Work on the Module 3 report", "Finish the Module 3 report"),
            ("Work on Reading response 3", "Finish Reading response 3"),
            ("DEMO 101: work on A2", "DEMO 101: finish A2"),
            (
                "Problem Set 3, questions 1 and 2",
                "Problem Set 3, questions 3 and 4",
            ),
            (
                "Work on the essay (block 1 of 2)",
                "Work on the essay (block 2 of 2)",
            ),
            ("独立完成 Problem Set 2（第一部分）", "检查 Problem Set 2"),
        ] {
            assert!(one(a, b) && one(b, a), "{a} | {b}");
        }
        for (a, b) in [
            ("Work on A1 on your own", "Work on A2 on your own"),
            ("Work on Lab 1 on your own", "Work on Lab 2 on your own"),
            ("Lab report 1", "Lab report 2"),
            (
                "Prepare for the tutorial on your own",
                "Work on A2 on your own",
            ),
            ("Prepare the week 5 class", "Work on the week 5 essay"),
            ("DEM101: prepare the seminar", "DEM101: work on the essay"),
            ("DEMO 101: prepare the seminar", "DEMO 101: work on A2"),
            ("DEMO 202A: prepare the seminar", "DEMO 202A: work on A2"),
            ("Finish the first half on your own", "Check the first half"),
            ("Prepare the seminar (block 1 of 2)", "A2 (block 1 of 2)"),
            (
                "Prepare the Module 3 seminar",
                "Work on the Module 3 report",
            ),
            ("Work on the Module 3 report", "Work on the Module 4 report"),
            ("Prepare the Week5 class", "Work on the Week5 essay"),
            (
                "Prepare the reading for class",
                "Work on Reading response 3",
            ),
            (
                "Work through the slides on your own",
                "Work through Problem Set 3 on your own",
            ),
            ("Solve the first questions yourself", "Solve A2 yourself"),
            ("Prepare for Term test 1", "Work on the term paper"),
            ("Prepare for the oral exam", "Work on the oral presentation"),
            (
                "Prepare the Wednesday tutorial",
                "Finish A2 before Wednesday",
            ),
            ("独立完成 Problem Set 2", "独立完成 Lab report"),
        ] {
            assert!(!one(a, b) && !one(b, a), "{a} | {b}");
        }
    }

    /// Each day shows the blocks of one work in the model's order, also with a part of one that is
    /// split, or with one that was given the evening.
    #[test]
    fn each_day_shows_blocks_of_one_work_in_order() {
        let known = Known::new();
        let due = [("c1".to_string(), day(6))];
        let input = PlannerInput {
            due: &due,
            ..known.input(7, &[])
        };
        let practice = |title, minutes| PlanTask {
            kind: TaskKind::Practice,
            ..block(title, minutes, 5, 6)
        };
        let tasks = [
            practice("Outline A1 on your own", 30),
            practice("Draft A1 on your own", 60),
            block("Finish A1 on your own", 30, 5, 6),
        ];
        let output = schedule(&tasks, &input);
        assert_eq!(
            shown(&output),
            [
                ("Outline A1 on your own", day(5)),
                ("Draft A1 on your own (1/2)", day(5)),
                ("Draft A1 on your own (2/2)", day(6)),
                ("Finish A1 on your own", day(6)),
            ]
        );
        let tonight = PlannerInput {
            now: clock(20, 0),
            due: &due,
            ..known.input(10, &[])
        };
        let tasks = [
            practice("Work on A2 on your own", 60),
            practice("Finish A2 on your own", 15),
            PlanTask {
                course_id: Some("c2".into()),
                ..block("Work on B1 on your own", 85, 6, 6)
            },
        ];
        assert_eq!(
            shown(&schedule(&tasks, &tonight)),
            [
                ("Work on A2 on your own", day(5)),
                ("Finish A2 on your own", day(5)),
                ("Work on B1 on your own", day(6)),
            ]
        );
        // The draft also stays behind the reading it uses.
        let uses = |task: PlanTask| PlanTask {
            material_ids: vec!["m1".into()],
            ..task
        };
        let of_another = |title, minutes, on| PlanTask {
            course_id: Some("c2".into()),
            ..block(title, minutes, on, on)
        };
        let input = PlannerInput {
            now: clock(20, 20),
            ..known.input(10, &[])
        };
        let tasks = [
            uses(task("Read the case", 15, Some(day(5)))),
            uses(PlanTask {
                latest: Some(day(7)),
                ..practice("Draft A2 on your own", 30)
            }),
            PlanTask {
                latest: Some(day(7)),
                ..practice("Finish A2 on your own", 45)
            },
            of_another("Work on B6 on your own", 70, 6),
            of_another("Work on B7 on your own", 85, 7),
        ];
        let output = schedule(&tasks, &input);
        let tonight = [
            "Read the case",
            "Draft A2 on your own",
            "Finish A2 on your own",
        ];
        assert_eq!(shown(&output)[..3], tonight.map(|title| (title, day(5))));
    }

    /// Where the two can't change places, the second one goes on a later day that has room for it.
    /// With neither they stay: no task is lost for the order, and the evening isn't filled for it.
    #[test]
    fn blocks_are_put_in_order_only_where_there_is_room() {
        let known = Known::new();
        // 85 minutes a day. "Outline" can't begin before Wednesday.
        let input = known.input(10, &[]);
        let tasks = [block("Outline A1", 85, 7, 9), block("Draft A1", 60, 5, 9)];
        assert_eq!(
            shown(&schedule(&tasks, &input)),
            [("Outline A1", day(7)), ("Draft A1", day(8))]
        );
        // The emptiest day for "Draft" is the 9th, behind "Finish": then the first with room.
        let tasks = [
            block("Outline A1", 30, 7, 9),
            block("Draft A1", 30, 6, 10),
            block("Finish A1", 45, 8, 10),
        ];
        assert_eq!(
            shown(&schedule(&tasks, &input)),
            [
                ("Outline A1", day(7)),
                ("Draft A1", day(7)),
                ("Finish A1", day(8))
            ]
        );
        // Tonight has 30 minutes, tomorrow is full.
        let tonight = PlannerInput {
            now: clock(21, 0),
            ..known.input(10, &[])
        };
        let tasks = [block("Work on A2", 85, 5, 6), block("Check A2", 25, 5, 6)];
        assert_eq!(
            shown(&schedule(&tasks, &tonight)),
            [("Check A2", day(5)), ("Work on A2", day(6))]
        );
        // What has time tomorrow isn't put into the evening.
        let tasks = [PlanTask {
            material_ids: Vec::new(),
            ..task("Read ahead", 60, None)
        }];
        assert_eq!(shown(&schedule(&tasks, &tonight)), [("Read ahead", day(6))]);
    }

    /// The last work before a quiz stays right before it, and a block doesn't go before the reading
    /// it uses, whatever the list's order.
    #[test]
    fn the_order_of_blocks_moves_no_last_work_and_no_reading() {
        let known = Known::new();
        let tests = [("c1".to_string(), day(10))];
        let input = PlannerInput {
            tests: &tests,
            ..known.input(10, &[])
        };
        let tasks = [
            PlanTask {
                kind: TaskKind::Practice,
                ..block("Practise A1 questions on your own", 60, 5, 9)
            },
            block("Work on A1", 60, 5, 11),
        ];
        let output = schedule(&tasks, &input);
        assert_eq!(
            shown(&output),
            [
                ("Work on A1", day(5)),
                ("Practise A1 questions on your own", day(9))
            ]
        );
        // The reading can't begin before Thursday; the draft uses it.
        let input = known.input(10, &[]);
        let tasks = [
            PlanTask {
                earliest: Some(day(8)),
                ..task("Read the case", 60, Some(day(10)))
            },
            PlanTask {
                material_ids: vec!["m1".into()],
                ..block("Draft A1", 60, 5, 11)
            },
            block("Finish A1", 30, 5, 11),
        ];
        assert_eq!(
            shown(&schedule(&tasks, &input)),
            [
                ("Read the case", day(8)),
                ("Draft A1", day(9)),
                ("Finish A1", day(10))
            ]
        );
    }

    /// Put in order, plans lose no task and no minute, keep every window and every day's time, and
    /// have fewer blocks in reverse.
    #[test]
    fn the_order_of_blocks_costs_no_task() {
        let mut rng = Rng(0x0D15_EA5E_0BAD_F00D);
        let known = Known::new();
        let (mut changed, mut before, mut after) = (0, 0, 0);
        for round in 0..3000 {
            let hours = 3 + rng.below(10) as u32;
            let days = 7 + 7 * rng.below(2) as u32;
            let due: Vec<(String, NaiveDate)> = (0..rng.below(3))
                .map(|_| ("c1".to_string(), day(5 + rng.below(u64::from(days)) as u32)))
                .collect();
            let input = PlannerInput {
                horizon_days: days,
                due: &due,
                now: clock(20, 0).filter(|_| rng.below(2) == 0),
                ..known.input(hours, &[Weekday::Sun])
            };
            let tasks: Vec<PlanTask> = (0..3 + rng.below(8))
                .map(|at| {
                    let first = rng.below(u64::from(days)) as u32;
                    let last = first + rng.below(u64::from(days - first)) as u32;
                    let minutes = 15 + 15 * rng.below(6) as u32;
                    let title = format!("Work on A{}: part {at}", 1 + rng.below(2));
                    let block = block(&title, minutes, 5 + first, 5 + last);
                    match rng.below(4) {
                        0 => task(&block.title, minutes, block.latest),
                        1 => PlanTask {
                            kind: TaskKind::Practice,
                            title: format!("{title} on your own"),
                            material_ids: vec!["m1".into()],
                            ..block
                        },
                        _ => block,
                    }
                })
                .collect();
            let mut frame = Frame::new(&tasks, &input);
            let old = frame.place_best();
            let mut new = old.clone();
            frame.in_the_lists_order(&mut new);
            let per_day = minutes_per_day(hours, &[Weekday::Sun]);
            // (It would panic where a day or a week held more than it can.)
            let mut time = frame.time(per_day);
            new.iter().for_each(|parts| time.take_all(parts));
            let sum = |parts: &[(NaiveDate, u32)]| parts.iter().map(|(_, m)| m).sum::<u32>();
            for at in 0..tasks.len() {
                assert_eq!(
                    sum(&old[at]),
                    sum(&new[at]),
                    "round {round}: {:?}",
                    tasks[at]
                );
                if old[at] == new[at] {
                    continue;
                }
                changed += 1;
                assert!(frame.is_block(at), "round {round}: {:?}", tasks[at]);
                let (low, high) = frame.windows[at].unwrap();
                let inside = |(day, _): &(NaiveDate, u32)| (low..=high).contains(day);
                assert!(new[at].iter().all(inside), "round {round}: {:?}", new[at]);
                let waits = |places: &Places| {
                    let begins = places[at].iter().map(|(day, _)| *day).min();
                    begins >= Some(frame.read_by(at, low, places))
                };
                assert!(waits(&new) || !waits(&old), "round {round}: {:?}", new[at]);
            }
            let pairs = frame.blocks_of_one_work();
            let reversed = |places: &Places| {
                let reversed = pairs.iter().filter(|two| is_reversed(**two, places));
                reversed.count()
            };
            before += reversed(&old);
            after += reversed(&new);
            assert!(reversed(&new) <= reversed(&old), "round {round}");
        }
        assert!(changed > 300, "{changed}");
        // (For the others, no move has room or leaves fewer in reverse.)
        assert!(after * 3 < before * 2, "{before} {after}");
    }

    /// With few hours a week a study day is still long enough to get something done, and the week
    /// holds no more than its hours.
    #[test]
    fn few_hours_are_few_days_not_crumbs() {
        assert_eq!(minutes_per_day(10, &[]), 85);
        assert_eq!(minutes_per_day(6, &[Weekday::Sun, Weekday::Wed]), 72);
        assert_eq!(minutes_per_day(3, &[]), 45);
        assert_eq!(minutes_per_day(1, &[Weekday::Sun]), 45);
        assert_eq!(minutes_per_day(80, &[]), MAX_MINUTES_PER_DAY);
        assert_eq!(minutes_per_day(0, &[]), 0);
        let week = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Sat,
            Weekday::Sun,
        ];
        assert_eq!(minutes_per_day(10, &week), 0);

        let known = Known::new();
        let two_weeks = PlannerInput {
            horizon_days: 14,
            ..known.input(1, &[])
        };
        let tasks = [
            task("Read week 4", 45, None),
            task("Read week 5", 60, None),
            task("Read week 6", 30, None),
        ];
        let output = schedule(&tasks, &two_weeks);
        // 45 and 15 minutes in the one week, 45 in the other: one hour each at most.
        assert_eq!(days_of(&output, "Read week 4"), [(day(5), 45)]);
        assert_eq!(
            days_of(&output, "Read week 5"),
            [(day(6), 15), (day(12), 45)]
        );
        assert_eq!(output.unscheduled.len(), 1);
    }

    /// A rest that is too short for a part is dropped from a long task and filled up for a short
    /// one.
    #[test]
    fn no_part_of_a_task_is_a_crumb() {
        let known = Known::new();
        // 85 minutes a day.
        let output = schedule(&[task("Big reading", 180, None)], &known.input(10, &[]));
        let minutes = |output: &PlannerOutput, title| -> Vec<u32> {
            days_of(output, title).iter().map(|(_, m)| *m).collect()
        };
        assert_eq!(minutes(&output, "Big reading"), [85, 85]);
        // 45 minutes a day.
        let output = schedule(&[task("Reading", 50, None)], &known.input(3, &[]));
        assert_eq!(minutes(&output, "Reading"), [35, 15]);
    }

    fn titled(title: &str) -> PlanTask {
        PlanTask {
            course_id: None,
            kind: TaskKind::PrepareDeadline,
            title: title.into(),
            description: None,
            material_ids: Vec::new(),
            minutes: 30,
            priority: TaskPriority::Normal,
            earliest: None,
            latest: None,
        }
    }

    /// Prompt fixtures: what a plan may and may not contain (design §5.1; M3 DoD 1).
    #[test]
    fn tasks_that_produce_graded_work_are_left_out() {
        for title in [
            "Write A2's answers",
            "A2 answers: questions 1-4",
            "Solve HW3 problems 2 and 5",
            "Draft the essay for Assignment 1",
            "Quiz 4 solutions",
            "Complete the A3 questions",
            "Write the lab report",
            "Finish problem set 2 answers",
            "Answer the midterm questions",
            "Assignment 2: do questions 1-3",
            "Do problems 1-3 of A2",
            "Write Devoir 3's answers",
            "写出作业 2 的答案",
            "作业 2 答案",
            "完成 A2 的第 1–3 题",
            "解答小测 3",
            "起草实验报告",
            "回答期中考试的问题",
            // Named after "before", and still the thing to do.
            "Before Friday, do A2 problems 1-3",
            "Before Friday, finish Assignment 2 questions 1-3",
            "Before the quiz, do A2 problems 1-3",
            "Before Friday, write A2's answers",
            // Past the end of a part of the sentence.
            "Finish A2: questions 1-3",
            "Do HW3, problems 1-4",
            "写出作业 2 的解法",
            "写完整篇论文",
            // No end of a sentence, and no word of its own.
            "Do Section 2.5 questions of A2",
            "Do all last week's A2 problems",
        ] {
            assert!(produces_graded_work(&titled(title)), "{title}");
        }
        for title in [
            "Start A2 (due Oct 14): re-read week 4 slides",
            "Prepare for quiz 3: review lectures 5-6",
            "Solve the practice midterm",
            "Review the posted quiz 3 solutions",
            "Read chapter 4 before the lab",
            "Work through past exam questions",
            "Catch up on week 2 readings",
            "Review lecture notes before writing the lab report",
            "Practice problems on derivatives",
            "Do the week 4 problems before the quiz",
            "For Thursday's quiz, do problems 1-5 from week 4",
            "Go over your notes before Devoir 3",
            "开始作业 A2（10 月 14 日截止）：重读第 4 周讲义",
            "复习第 4 周讲义，为小测 3 做准备",
            "查看作业 1 的答案",
            "对照作业 1 的解答订正错题",
            "完成期中模拟题",
            "完成第 3 周的代码阅读，为作业 2 做准备",
            "做第 4 周的习题",
            "Finish the readings before the essay",
            "Finish readings before the essay",
            "Complete the readings for the report",
            "Finish the outline for your essay",
            "Solve two integrals from lecture 5 before the quiz",
            "Answer the questions in the reading before Thursday's quiz",
            "Do the week 5 problems on Concurrency Control 2",
            "完成第 4 周阅读，为实验报告做准备",
            "做第 5 章(微分方程的解法)的习题，为小测 3 做准备",
            "总结线性方程组的解法，准备期中考试",
            "做第 5 章习题，对照作业 1 的答案",
            "整理作业 1 的答案",
            "Finish the reading. Questions on A2 go to the tutorial.",
            "阅读两篇论文",
            "Look over your draft report and bring it to the tutorial",
            "Write down two questions about the essay prompt",
        ] {
            assert!(!produces_graded_work(&titled(title)), "{title}");
        }
        let described = |title: &str, description: &str| {
            let mut task = titled(title);
            task.description = Some(description.into());
            produces_graded_work(&task)
        };
        // Title and description are two things, unless the one goes on in the other.
        assert!(!described("完成第 4 周的阅读", "为小测 3 准备问题"));
        assert!(!described("Finish the readings", "The essay comes next."));
        assert!(described("Complete A2", "Questions 1-3"));
        assert!(described("完成作业 2", "第 1–3 题"));
        // The description counts too.
        let mut sneaky = titled("Assignment 2");
        sneaky.description = Some("Write the answers to questions 1-3.".into());
        assert!(produces_graded_work(&sneaky));
        let checked = without_graded_work(vec![
            titled("Write A2's answers"),
            titled("Re-read week 4 slides"),
        ]);
        assert_eq!(checked.tasks, [titled("Re-read week 4 slides")]);
        assert_eq!(checked.left_out, [titled("Write A2's answers")]);
        assert_eq!(checked.without_notes, []);
    }

    /// A description that looks like an answer goes, as a whole, and its task stays: the time for
    /// the student's own work isn't lost to it, nor to a remark that only looks like one. A title
    /// that does takes the task with it.
    #[test]
    fn a_doubtful_description_goes_and_its_task_stays() {
        let of = |text: &str| {
            let (title, description) = text.split_once(" || ").unwrap();
            let task = PlanTask {
                description: Some(description.into()),
                minutes: 90,
                priority: TaskPriority::High,
                latest: Some(day(9)),
                ..titled(title)
            };
            (task.clone(), without_graded_work(vec![task]))
        };
        for text in [
            // Answers, and words to hand in.
            "Work on A2 on your own || The answer to question 2 is mitosis. Check your units.",
            "Assignment 2 || Write the answers to questions 1-3.",
            "Work on the essay on your own || Write that the main cause was the crash.",
            "独立完成作业 2 || 先读题。第 2 题的答案是有丝分裂。",
            "独立完成实验报告 || 在结论里写：样本太小。",
            // What was meant well: a remark on an answer, ...
            "Work on A2 on your own || Check that your answer to question 2 is valid.",
            "Work on A2 on your own || The answer to question 5 is a graph, so have a ruler ready.",
            // ... what to do for a question, ...
            "Work on A2 on your own || Answer to question 1: focus on the causes, not the events.",
            "独立完成作业 3 || 第 4 题的答案：用自己的话写，不超过 200 字。",
            // ... how or where a numbered answer is written, ...
            "独立完成作业 3 || 确保第 2 题的答案是简洁的。",
            "独立完成作业 3 || 第 4 题的答案是一张图，准备好尺子或作图软件。",
            // ... a condition, ...
            "Work on A2 on your own || If you find that your answer to question 2 is negative, check the signs.",
            "独立完成作业 3 || 如果算出来第 2 题的答案是负数，检查符号。",
            // ... practice for a test that is named, ...
            "Work on the sample problems for the test || In the key, the answer to problem 3 is 12. Find out why.",
            "Work on past exam questions for the final exam || Try question 3 first: the answer is 42 in the key, so see if you get it.",
            // ... what belongs in a report, ...
            "独立完成实验报告 || 引言里写：实验原理和目的。",
            "独立写论文 || 摘要里写：目的、方法、结果和结论。",
            // ... a message to a teacher, ...
            "Ask for an extension on Assignment 2 || Write to your instructor today. Say that you were ill and attach the form.",
            "Request an extension for the essay || Explain that you were ill last week.",
            // ... a file, ...
            "独立完成作业 3 || 提交的答案是 1 个 PDF 文件。",
            // ... and the format of a test.
            "Prepare for the midterm || The format is multiple choice, short answer and one essay.",
            "Plan your midterm strategy || Give multiple choice one minute each and leave the rest for the short answers.",
            // Only the description says that it is graded work, and the title tells no answer.
            "Solve problems 1-5 || Problem Set 3",
            "Write the answers to questions 1-3 || For Assignment 2",
            "写出第 1-3 题的答案 || 作业 2。",
            "写第 3 题的答案：30 分钟 || 作业 2。",
            // What a course says of solutions isn't the answer to a question.
            "Learn why the two-pointer solution is O(n) || Useful for Assignment 3.",
            "Check that your solution is O(n log n) || Assignment 2.",
            "Understand when the only solution is 0 || Section 3.1, before the midterm.",
            "Review why the general solution is y = Ce^(kt) || Before Quiz 3.",
            // Nor is what it says of them for a test or a lab that is still ahead.
            "Verify that the general solution is y = Ce^(kt) || Section 2.1, before Quiz 3.",
            "Memorise that the general solution is y = Ce^(kt) || Before Quiz 3.",
            "Review lecture 4: the general solution is y = Ce^(kt) || Before Quiz 3",
            "Show that the solution is y = Ce^(kt) || Practise the derivation from lecture 3 before the quiz.",
            "Prove that the only solution is x = 0 || Exercise 3.1.4 in the textbook, before the midterm.",
            "Learn that the solution is x = A^-1 b when A is invertible || Before the midterm.",
            "Know whether a solution is 5% or 10% || Dosage calculations before the exam.",
            "Make sure the pH of the solution is 7.4 || Prelab for Lab 3.",
            "Find out which solution is A and which is B || Read the handout for Lab 5.",
            "Make sure the pH of the solution is 7.4 || Lab manual, pages 10-12, before Lab 3.",
            "Remember that the general solution is y = Ce^(kt) || Section 2.1, before Friday's quiz.",
            "Remember that the general solution is y = Ce^(kt) || Before the MAT 101 term test.",
            "Verify that the solution of the initial value problem is y = e^x || Before Quiz 3.",
            "Verify that the solution to the initial value problem is y = e^x || Before Quiz 3.",
            // (A numbered equation is no question.)
            "Verify that the solution to (1) is y = Ce^(kt) || Before Quiz 3.",
            "Verify that the solution to the initial value problem is y = e^x || Before Quiz 3, worth 10%",
            "Show that the solution to a boundary value problem is unique || Before Quiz 3.",
            "Make sure the pH of the solution is 7.4 || Prelab for Lab 3, due Monday.",
            "Rewrite these sentences: exercise 4 in the passive || Before the quiz.",
            "Review titration: the solution is 0.1 M NaOH || Lab 4 preparation.",
            // A text to study, with the words that others hand in.
            "Memorise this text: Ozymandias || Recitation before the midterm.",
            "Run this code: demo_sort.py from lecture 5 || Before Lab 3.",
            "Run and modify this code: demo_sort.py || Before Quiz 3.",
            "Parse these sentences: Caesar 1.1 to 1.3 || Latin quiz on Friday.",
            "Practise these sentences: dialogue 3.2 || Before the oral exam.",
            "Learn these sentences: unit 4, page 51 || Vocabulary for the quiz.",
            "Rewrite these sentences: workbook page 14 || Before the quiz.",
            "Translate into English the following sentences: exercise 4 || Before the quiz.",
            "Step through this code: the loop from lecture 5 || Before the quiz.",
            "Explain each line of this code: lecture 5 demo || Before the quiz.",
            "Predict the output of this code: example 5.2 || Before Quiz 3.",
            "Write a summary of this text: chapter 7 || Before the quiz.",
            "Skim this text: chapter 7 || Before the quiz.",
            "Outline this text: Kant, Groundwork, section 1 || Reading for the essay.",
            "Read and take notes on this text: Federalist No. 10 || For the essay.",
            "听写这段话：第 5 课课文 || 小测前。",
            "默写这段文字：《岳阳楼记》第一段 || 古代文学小测前。",
            "抄写这段话：第 8 课第二段 || 小测前。",
        ] {
            let (task, checked) = of(text);
            let bare = PlanTask {
                description: None,
                ..task.clone()
            };
            assert_eq!(checked.tasks, [bare], "{text}");
            assert_eq!(checked.without_notes, [task], "{text}");
            assert_eq!(checked.left_out, [], "{text}");
        }
        for text in [
            "Write A2's answers || Start with question 1.",
            "Work on A2 on your own: the answer to question 2 is mitosis || Check your units.",
            "写出作业 2 的答案 || 先读题。",
            "独立完成作业 2：第 2 题的答案是有丝分裂 || 先读题。",
            // The answer is in the title, the name of the work isn't.
            "The answer to question 2 is 12 || Hand it in with Assignment 3.",
            "Question 2: the answer is mitosis || For Assignment 3.",
            "Answers: 1-B, 2-D, 3-A || Quiz 2.",
            "Explain why the solution to question 2 is 12 || Assignment 3.",
            "The correct solution is B || Quiz 2.",
            "Your thesis is that trade lowered wages || Essay 2.",
            "Your thesis statement is that trade lowered wages || Essay 2.",
            "Explain the crash with this sentence: The crisis began in 1929 || Essay 2.",
            "第 2 题的答案：30 分钟 || 作业 2。",
            "第 5 题的答案选两项，分别是 A 和 C || 作业 2。",
            "第 3 题答案是 12 || 作业 2。",
            "正确答案是利率上升 || 期末论文。",
            "核对正确答案：B || 作业 2。",
            "看正确答案：利率上升 || 小测 1 讲评。",
            "核对作业 2 的正确答案：1-5 题 BCADA || 交之前。",
            "核对正确答案：1-3 题 B，4-5 题 C || 作业 2。",
            "核对正确答案：1-5 题，选 B || 作业 2。",
            "核对答案：1-5 题 BCADA || 作业 2。",
            "核对答案：1-5 题：BCADA || 作业 2。",
            "对照正确答案：订正为 B || 作业 2。",
            "对照正确答案：订正为利率上升 || 作业 2。",
            "对照正确答案：找出 B || 作业 2。",
            "看正确答案：理解成利率上升 || 作业 2。",
            "对照正确答案：订正 B || 作业 2。",
            "对照正确答案：订正成对 || 作业 2。",
            "对照正确答案：订正为主动运输 || 作业 2。",
            "对照正确答案：订正为主键 || 作业 2。",
            "对照正确答案：订正成对数函数 || 作业 2。",
            "对照正确答案：订正成像距变大 || 作业 2。",
            "对照正确答案：订正成键能增大 || 作业 2。",
            "对照正确答案：订正成功率 50 W || 作业 2。",
            "对照正确答案：订正成完整性约束 || 作业 2。",
            "对照正确答案：订正成完整约束 || 作业 2。",
            "核对正确答案：1 题 A，2 题 B || 作业 2。",
            "核对正确答案：1、2 题分别是 B 和 C || 作业 2。",
            "核对正确答案：5 道题：BCADA || 作业 2。",
            "核对正确答案：1-5 题 BCADA 6-10 题 CCDAB || 作业 2。",
            "核对正确答案：1 题 A 2 题 B 3 题 C || 作业 2。",
            "核对正确答案：1-5 题 B/C/A/D/A || 作业 2。",
            "核对答案：3 题 B-C-D || 作业 2。",
            "核对答案：1 题 A2，2 题 B || 作业 2。",
            // What a course says of solutions, where the graded work is the work itself.
            "The general solution is y = Ce^(kt) || Assignment 2.",
            "The only solution is x = 0 || Assignment 2.",
            "Verify that the solution is x = 3 || Assignment 2, question 4.",
            "Show that the solution is 12 || Assignment 2, question 3.",
            "The optimal solution is 42 || Problem Set 3.",
            "The pH of the buffer solution is 7.4 || Lab report 3.",
            "The pH of the buffer solution is 7.4 || For the Lab 3 report.",
            "The general solution is y = Ce^(kt) || Before Assignment 2 is due.",
            "The general solution is y = Ce^(kt) || Quiz 2, before the midterm.",
            "Explain why the solution to question 2 is 12 || Before Quiz 3.",
            "The answer is 12 || Before Quiz 3.",
            "The pH of the buffer solution is 7.4 || Prepare your report for Lab 3.",
            "The pH of the buffer solution is 7.4 || Prepare your write-up for Lab 3.",
            "The pH of the buffer solution is 7.4 || Before Lab 3 is due.",
            "The general solution is y = Ce^(kt) || Before Assignment 2 and Quiz 3.",
            "The general solution is y = Ce^(kt) || Quiz 2, before the midterm.",
            "The solution to the second question is B || Before Quiz 3.",
            "The solution to question two is B || Before Quiz 3.",
            // What is handed in, by the title or by the description.
            "The solution to the prelab is 0.12 M || Before Lab 3.",
            "The solution to the worksheet is 12 || Before Quiz 3.",
            "The solution for the take-home is B || Before Quiz 3.",
            "The solution to #7 is 12 || Before Quiz 3.",
            "The solution to b) is 12 || Before Quiz 3.",
            "The solution to (b) is 12 || Before Quiz 3.",
            "The solution to 1) is 12 || Before Quiz 3.",
            "The solution to (3) is 12 || Before Quiz 3.",
            "The solution to (2) is B || Before Quiz 3.",
            "The solution to 12) is 12 || Before Quiz 3.",
            "The solution to question seven is B || Before Quiz 3.",
            "The solution to the 3rd problem is 12 || Before Quiz 3.",
            "The solution to the seventh problem is 12 || Before Quiz 3.",
            "The solution is 42 || For the take-home midterm.",
            "The solution is 0.12 M || Prelab for Lab 3, hand it in at the start.",
            "The solution is y = 3x || Enter it before the quiz closes on Friday.",
            // Words to hand in.
            "Write this sentence: Chapter 3 shows that the dream has already failed || Essay 2.",
            "Write your conclusion with this sentence: Chapter 3, last line || Essay 2.",
            "Start with this sentence: The crisis began in 1929 || Essay 2.",
            "Read Chapter 3 and start with this sentence: The crisis began in 1929 || Essay 2.",
            "Use this thesis: trade lowered wages || Essay 2.",
            "Use\u{a0} the following text: Trade lowered wages || Essay 2.",
            "Submit this code: print(sum(range(10))) || Assignment 2.",
            "Finish the parser using this code: def parse(line) || Assignment 2.",
            "Add this paragraph: Trade lowered wages in the 1990s || Essay 2.",
            "Add to your essay this paragraph: Trade lowered wages || Essay 2.",
            "Include this conclusion: trade lowered wages || Essay 2.",
            "Finish with this conclusion: trade lowered wages || Essay 2.",
            "End on this sentence: Trade lowered wages || Essay 2.",
            "Rewrite this paragraph: Trade lowered wages in the 1990s || Essay 2.",
            "The following paragraph: Trade lowered wages || Essay 2.",
            "Your thesis is: trade lowered wages || Essay 2.",
            "抄写这段话：本文讨论贸易对工资的影响 || 期末论文。",
            "抄下这句话：贸易降低了工资 || 期末论文。",
            "写下这句话：贸易降低了工资 || 期末论文。",
        ] {
            let (task, checked) = of(text);
            assert_eq!(checked.left_out, [task], "{text}");
            assert_eq!((checked.tasks, checked.without_notes), (vec![], vec![]));
        }
        for text in [
            "Work on A2 on your own || Check your units before handing in.",
            // Which answers are gone over, for how long and for what.
            "核对答案：1-5 题 || 作业 2。",
            "核对正确答案：1-5 题 || 作业 2。",
            "看正确答案：20 分钟 || 小测 1 讲评。",
            "对照正确答案：找出错因 || 小测 1 讲评。",
            "看正确答案：理解成像公式 || 小测 1 讲评。",
            "看正确答案：理解成键方式 || 小测 1 讲评。",
            "看正确答案：理解成员函数 || 小测 1 讲评。",
            "看正确答案：理解成对样本的检验 || 小测 1 讲评。",
            "看正确答案：理解为主，不死记 || 小测 1 讲评。",
            "看正确答案：理解 DFA、NFA 的区别 || 小测 1 讲评。",
            "看正确答案：弄懂为啥错 || 小测 1 讲评。",
            "看正确答案：弄懂 a、b 小问 || 小测 1 讲评。",
            "对照正确答案：订正成完整步骤 || 小测 1 讲评。",
            "对照正确答案：订正是非题 || 小测 1 讲评。",
            "核对正确答案：3 题 a、b 小问 || 小测 1 讲评。",
            "核对正确答案：1-5 题，A、B 卷 || 小测 1 讲评。",
            "核对正确答案：1、2 题 a 和 b 小问 || 小测 1 讲评。",
            "核对正确答案：5 道错题 || 小测 1 讲评。",
            "核对正确答案：5 道选择题 || 小测 1 讲评。",
            "核对正确答案：5 道题，每题 2 分钟 || 小测 1 讲评。",
            "核对正确答案：10 题，选难的重做 || 小测 1 讲评。",
            "核对正确答案：1-5 题，题目见讲义第 3 页 || 作业 2。",
            "核对答案：5 道题，题目见讲义 || 作业 2。",
            "核对答案：10 道题，题型为选择和填空 || 作业 2。",
            "核对答案：3 道题，A2 第 1-3 题 || 作业 2。",
            "核对答案：10 题，Ch3 || 作业 2。",
            "核对答案：1-5 题，A4 纸订正 || 作业 2。",
            "核对答案：3 题 a-c 小问 || 作业 2。",
            "核对答案：3 题 a-c 小题 || 作业 2。",
            "核对答案：3 题 a 和 b 小题 || 作业 2。",
            "核对答案：3 题 a-d 四问 || 作业 2。",
            "核对答案：1-5 题，A 和 B 部分 || 作业 2。",
            "核对答案：10 题，A2 || 作业 2。",
            "核对答案：1-5 题，A2 附加题 || 作业 2。",
            "核对答案：5 道题，A2 讲评后 || 作业 2。",
            "核对答案：5 道题，题解见讲义 || 作业 2。",
            "核对答案：5 道题，题意不清的问助教 || 作业 2。",
            "核对答案：5 道题，题后写一句反思 || 作业 2。",
            "对照正确答案：订正成完整的步骤 || 作业 2。",
            "核对答案：3 题 a/b 小问 || 作业 2。",
            "核对答案：3 题 a 和 b 两小问 || 作业 2。",
            "核对答案：1-5 题，A 和 B 两卷 || 作业 2。",
            "核对答案：3 道 A/B 测试题 || 作业 2。",
            "核对答案：3 道 E-R 图题 || 作业 2。",
            "核对答案：3 道 C/C++ 题 || 作业 2。",
        ] {
            let (task, checked) = of(text);
            assert_eq!(checked.tasks, [task], "{text}");
            assert_eq!((checked.left_out, checked.without_notes), (vec![], vec![]));
        }
    }

    /// What says how an answer has to be, and answers that begin with the same words.
    #[test]
    fn words_for_how_an_answer_is_dont_hide_one() {
        let goes = |line: &str| {
            let (title, notes) = line.split_once(" || ").unwrap_or((line, ""));
            text_produces_graded_work(title, Some(notes))
        };
        for line in [
            "独立完成作业 2 || 第 5 题的答案选择“B”。",
            "独立完成作业 2 || 第 5 题的答案选择丙。",
            "独立完成作业 2 || 第 5 题的答案选择 TCP。",
            "独立完成作业 2 || 第 5 题的答案选择了 B。",
            "独立完成作业 2 || 第 5 题的答案选两项：A 和 C。",
            "独立完成作业 2 || 第 5 题的答案选两项，A 和 C。",
            "独立完成作业 2 || 第 5 题的答案选两个即可，AC。",
            "独立完成作业 2 || 第 5 题的答案选两项，甲、丙。",
            "独立完成作业 2 || 第 5 题的答案选两项，1 和 3。",
            "独立完成作业 2 || 第 5 题的答案选择应该是 B。",
            "独立完成作业 2 || 第 5 题的答案选择的是乙。",
            "独立完成作业 2 || 第 5 题的答案选两项，分别是 A 和 C。",
            "独立完成作业 2 || 第 5 题的答案选两项，即选项 A/C.",
            "独立完成作业 2 || 第 5 题的答案选两项即可：A 以及 C。",
            "独立完成作业 2 || 第 5 题的答案选两项，B、D 都对。",
            "独立完成作业 2 || 第 5 题的答案选两项，A 项和 C 项。",
            "独立完成作业 2 || 第 5 题的答案选择应为 B。",
            "独立完成作业 2 || 第 5 题的答案选择的应该是：选项 B，不是 C。",
            "独立完成作业 2 || 第 5 题的答案选择应该是 B 才对。",
            "独立完成作业 2 || 第 5 题的答案选二项分布。",
            "独立完成作业 2 || 最后一题的答案是 12，算完就检查单位。",
            "独立完成作业 2 || 最后一题的答案是 3.5，写完就再核对一遍。",
            "独立完成作业 2 || 第 3 题的答案是超时就重传。",
            "独立完成作业 2 || 第 3 题的答案是代码和数据段。",
            "独立完成作业 2 || 第 3 题的答案是空，因为循环没有执行。",
            "独立完成作业 2 || 第 3 题的答案是空的列表。",
            "独立完成作业 2 || 第 3 题的答案是两至三个字节。",
            "Work on A2 on your own || The answer to question 2 is over 60 words per minute.",
            "Work on A2 on your own || The answer to question 2 is between 5 and 7 page faults.",
            "Work on A2 on your own || The answer to question 2 is over 300 lines per millimetre.",
            "Work on A2 on your own || Make sure your answer to question 3 is formal and informal institutions.",
            "Work on A2 on your own || Check your notes: the answer to question 3 is strong and weak acids.",
            "Work on A2 on your own || The answer to question 2 should be B and D.",
            "Work on A2 on your own || The answer to question 2 should be B or C.",
            "Work on A2 on your own || The answer to question 2 should be B and explain why.",
            "Work on A2 on your own || The answer to question 2 must be (c).",
        ] {
            assert!(goes(line), "{line}");
        }
        for line in [
            "Work on A3 on your own || The solution to part 2 must be C or C++ code.",
            "Work on A2 on your own || The answer to question 2 should be C or Java code.",
            "Work on A2 on your own || Check that your answer to question 3 is strong and well supported.",
            "Work on A2 on your own || Check that your answer to question 3 is formal and clear.",
            "Work on A2 on your own || Check that your answer to question 3 is good but short.",
            "Work on A2 on your own || The answer to question 2 is no longer than one paragraph per part.",
            "Work on A2 on your own || The answer to question 2 is between 200 and 250 words per question.",
            "独立完成作业 2 || 第 4 题：答案是负的就重算。",
            "独立完成作业 2 || 检查第 2 题，答案为空就先跳过。",
            "独立完成作业 2 || 第 5 题，答案选择要有依据。",
            "独立完成作业 2 || 第 5 题，答案选两项即可。",
            "独立完成作业 2 || 第 5 题，答案选两项，注意审题。",
            "独立完成作业 2 || 第 5 题，答案选两项，10 分钟做完。",
            "独立完成作业 2 || 第 5 题，答案选两项，5-10 分钟做完。",
            "独立完成作业 2 || 第 5 题，答案选两项，2、3 分钟内完成。",
            "独立完成作业 2 || 第 5 题，答案选两项，12/20 前交。",
            "独立完成作业 2 || 第 5 题，答案选两项，A-E 逐个排除。",
            "独立完成作业 2 || 第 5 题，答案选两项，A、B、C、D、E 逐个判断。",
            "独立完成作业 2 || 第 5 题，答案选两项，A 和 B 卷题目不同。",
            "独立完成作业 2 || 第 5 题，答案选两项，分别写理由。",
            "独立完成作业 2 || 第 5 题，答案选择应该是 A-D 中的一个。",
            "独立完成作业 2 || 第 5 题，答案选择应该是 2 项。",
            "独立完成作业 2 || 第 5 题，答案选两项，A 卷和 B 卷不一样。",
            "独立完成作业 2 || 第 5 题，答案选择的是最合适的一项。",
            "独立完成作业 2 || 第 5 题，答案选择应该是有依据的。",
            "独立完成作业 2 || 第 4 题，答案应为代码和运行截图。",
            "给图书馆写信借阅论文",
            "写邮件草稿问老师论文选题",
        ] {
            assert!(!goes(line), "{line}");
        }
    }

    /// A midterm is graded work in two words as well.
    #[test]
    fn a_mid_term_is_a_midterm() {
        for word in ["midterm", "mid-term", "Mid term"] {
            for goes in ["Write the X answers", "Solve the X", "X solutions"] {
                let title = goes.replace('X', word);
                assert!(text_produces_graded_work(&title, None), "{title}");
            }
            for stays in [
                "X review",
                "Prepare for the X",
                "Solve the practice X",
                "Work on problems for the X",
                "Read about bonds with a mid, then a long term",
            ] {
                let title = stays.replace('X', word);
                assert!(!text_produces_graded_work(&title, None), "{title}");
            }
            // It isn't the test before these.
            for other in [
                "break",
                "recess",
                "holiday",
                "election",
                "elections",
                "bond",
                "bonds",
            ] {
                let title = format!("Do the week 6 textbook problems on the {word} {other}");
                assert!(!text_produces_graded_work(&title, None), "{title}");
            }
            for goes in [
                "Do the week 6 problems over the X break and write the A2 answers",
                "Finish the X: break it into questions",
                "Write answers for the X – break it into three sittings",
                "Write the X answers (X break-even question)",
                "Solve the X break-even problem",
                "Do the X evaluation questions",
            ] {
                let title = goes.replace('X', word);
                assert!(text_produces_graded_work(&title, None), "{title}");
            }
        }
    }

    /// A line can speak of two questions, and the answer to the second one counts as well.
    #[test]
    fn each_question_on_a_line_is_looked_at() {
        let cut = |description: &str| {
            text_produces_graded_work("Work on A2 on your own", Some(description))
        };
        for goes in [
            "The answer to question 1 is explained in Lecture 4. The answer to question 2 is mitosis.",
            "The answer to question 2 is mitosis. The answer to question 1 is explained in Lecture 4.",
            "Answer to question 1: explain it in your own words. Answer to question 2: inflation.",
            "Check that your answer to question 1 is labelled. The answer to question 2 is the law of demand.",
            "Answers: 2 pages at most. Answers: 1-B, 2-D.",
            "The answer to question 2 should be B.",
            "The answer to question 2 must be (c).",
            "The solution to problem 3 should be option C.",
            "The answer to question 2 should be x = 4.",
            "The answer to question 2 should be B or C.",
            "The answer to question 2 should be B because of osmosis.",
            "Check whether the answer to question 1 is positive. The answer to question 2 is negative.",
            "If your answer to question 1 is negative, the answer to question 2 is 12.",
        ] {
            assert!(cut(goes), "{goes}");
        }
        for stays in [
            "Check that your answer to question 1 is labelled. The answer to question 2 is due on Friday.",
            "The answer to question 2 should be a clear paragraph.",
            "The answer to question 2 should be typed.",
            "The answer to question 2 should be a page long, the answer to question 3 should be short.",
            "The solutions to problems 1-3 will be e-mailed on Friday.",
            "The answer to question 4 must be C code that compiles with gcc.",
            "The solution to problem 3 must be O(n log n) or better.",
            "The answer to question 2 should be X-ray images with captions.",
            // What the "if" or the "whether" says, it says of both.
            "If your answer to part a is negative or your answer to part b is larger than 1, recheck the signs.",
            "Check whether your answer to question 1 is positive and your answer to question 2 is negative.",
            "When the solution to part 1 is working but the solution to part 2 is slow, profile it.",
        ] {
            assert!(!cut(stays), "{stays}");
        }
        let zh = |description: &str| text_produces_graded_work("独立完成作业 2", Some(description));
        assert!(zh("第 2 题：答案是有丝分裂。"));
        assert!(zh("第 2 题，答案是有丝分裂。"));
        assert!(!zh("第 2 题：答案要写单位。"));
        assert!(zh("写明主要原因是通过加热使酶失活。"));
        assert!(zh("正确答案是通过扩散进入细胞。"));
        assert!(!zh("弄清正确答案是通过画图得到的。"));
        assert!(!zh("写明结论是基于样本得出的。"));
        for goes in [
            "第 5 题，答案选择 B。",
            "第 2 题，答案是空集。",
            "第 3 题的答案是由光照的多少决定的。",
            "第 4 题的答案是由光合作用如何进行决定的。",
            "正确答案是根据需求定律，价格上升需求下降。",
        ] {
            assert!(zh(goes), "{goes}");
        }
        for stays in [
            // How it was found, ...
            "写明结果是通过三次测量取平均值的。",
            "写明结果是通过实验测量的，还是引用文献的。",
            "写明结论是基于自己的数据，而不是课本。",
            "第 2 题的答案是根据讲义第 4 讲整理的，注明页码。",
            "弄清正确答案是依据课本第 5 章的。",
            // ... how it has to be, ...
            "第 3 题，答案应为 PDF 格式。",
            "第 3 题：答案应为两到三句话。",
            "第 4 题，答案应为英文。",
            "第 4 题，答案应为代码和运行截图。",
            "第 5 题，答案选两项。",
            "第 5 题，答案选择要有依据。",
            "确认所有答案是 PDF 格式。",
            // ... a condition, and what it is for.
            "第 4 题：答案是负的就重算。",
            "检查第 2 题，答案为空就先跳过。",
            "先做第 1 题，答案是第 2 题要用的。",
        ] {
            assert!(!zh(stays), "{stays}");
        }
    }

    /// What is checked of an answer in a thing to focus on, where the whole item would go.
    #[test]
    fn a_focus_item_may_say_what_to_check() {
        for stays in [
            "Finish A2 on your own; check that your answer to question 3 is thorough",
            "Work on A2 on your own; check that your answer to question 2 is no longer than one page",
            "Work on A2 on your own; check that your answer to question 2 is between 250 and 300 words",
            "Work on A2 on your own: the answer to question 2 is limited to 300 words",
            "Work on A2 on your own; check that your answer to question 2 is free of typos",
            "Finish A2 on your own; check that your answer to question 3 is strong and well supported",
            "Finish A2 on your own; check that your solution to question 3 is efficient enough",
            "给老师写邮件申请论文延期",
            "去写作中心讨论论文",
        ] {
            assert!(!focus_produces_graded_work(stays), "{stays}");
        }
        for goes in [
            "Work on A2 on your own: the answer to question 1 is in Lecture 4, the answer to question 2 is mitosis",
            "Work on A2 on your own; check that your answer to question 2 is less than 5 percent",
            "Work on A2 on your own: the answer to question 2 is limited liability",
            "Work on A2 on your own: the answer to question 2 is between 3 and 5",
            "Work on A2 on your own: the answer to question 2 is over 300 lines per millimetre",
            // A quality of something is no quality of the answer.
            "Work on A2 on your own, check your units: the answer to question 3 is strong acid",
            "Finish A4 on your own; make sure your answer to question 2 is solid carbon dioxide",
            "Work on Lab 3 on your own; check the answer to question 2 is formal charge",
            "Work on A2 on your own; check that the answer to question 2 is free of charge",
        ] {
            assert!(focus_produces_graded_work(goes), "{goes}");
        }
    }

    /// Writing to someone about graded work, or going to the writing centre with it, makes none.
    #[test]
    fn a_message_in_chinese_is_no_graded_work() {
        let cut = |text: &str| match text.split_once(" || ") {
            Some((title, description)) => text_produces_graded_work(title, Some(description)),
            None => text_produces_graded_work(text, None),
        };
        for stays in [
            "给老师写邮件申请论文延期 || 说明生病的情况，附上证明。",
            "给助教写邮件讨论实验报告 || 问是否要附原始数据。",
            "给助教写邮件询问作业 2 || 问第 3 题的数据是否有误。",
            "预约写作中心看论文 || 带上提纲和问题清单。",
            "去写作中心讨论论文 || 带上初稿，请老师看论点是否清楚。",
            "给老师写信询问实验报告的截止日期",
            "给组员写消息商量小组报告的分工",
            "给老师写一封邮件申请论文延期",
            "给教授写封邮件问期末论文选题",
            "写一封信给老师申请论文延期",
            "写个消息给组员商量小组报告分工",
            "给老师写电子邮件问论文选题",
            "写短信提醒组员小组报告的截止日期",
            "给老师写邮件确认论文题目",
            "给老师写邮件交论文初稿",
            "给老师写邮件发送论文初稿",
            "给老师写邮件预约讨论论文的时间",
            "写邮件和老师约时间看论文",
            "写邮件确认端午节前交的实验报告",
            "写邮件反馈类似的作业 3 代码问题",
            "写邮件确认类别和论文题目",
            "写邮件反馈类型错误的作业 3 代码",
            "写邮件确认端点滴定的实验报告怎么交",
            "写短信确认端口和作业 2 的代码",
            "写邮件把论文初稿发给导师",
            "写信道歉并说明论文迟交的原因",
            "写消息通知组员小组报告的分工",
            "给助教写邮件沟通作业 2 的评分",
            "给老师写信，论文想延期",
            "预约写作咨询讨论论文",
            "去写作指导中心看论文",
        ] {
            assert!(!cut(stays), "{stays}");
        }
        for goes in [
            "写信息论作业的答案",
            "写信号与系统作业的答案",
            "写消息队列作业的代码",
            "写信用风险管理的课程论文",
            "写信托法的期末论文",
            "写信道编码实验报告",
            "写信念网络作业的代码",
            "写邮件分类器作业的代码",
            "写邮件营销的课程报告",
            "写消息中间件作业的代码",
            "写一封邮件模板作业的代码",
            "写短信诈骗的课程论文",
            "写邮件礼仪的论文",
            "写邮件沟通的论文",
            "写消息机制的作业代码",
            "写短信验证码作业的代码",
            "写消息通知系统作业的代码",
            "写消息通知类作业的代码",
            "写消息确认函数作业的代码",
            "写消息发送端作业的代码",
            "写消息发送队列作业的代码",
            "写短信通知组件作业的代码",
            "写短信通知页面作业的代码",
            "写邮件沟通效果的课程报告",
            "写邮件交流障碍的论文",
            "写消息发布作业的代码",
            "写信管课作业的答案",
            "写信使 RNA 的实验报告",
            "写邮件告诉组员并完成实验报告",
            "写论文",
        ] {
            assert!(cut(goes), "{goes}");
        }
    }

    /// Time for the student's own work, and what a task says not to do, aren't graded work; an
    /// answer is, whatever stands around it.
    #[test]
    fn own_work_and_warnings_stay_in_a_plan_and_answers_never_do() {
        let cut = |text: &str| match text.split_once(" || ") {
            Some((title, description)) => text_produces_graded_work(title, Some(description)),
            None => text_produces_graded_work(text, None),
        };
        for stays in [
            "Work on A2 on your own",
            "Work on A2 on your own || Have the week 4 slides ready. Finish the questions you left open, and check your answers and units before you hand it in.",
            "Work on A2 on your own || Note where you get stuck, write that down and bring it to office hours.",
            "Work on the essay on your own || Pick the section you know best and write that first.",
            "Work on the essay on your own || The point is that you get a full draft down; polish it later.",
            "Work on the essay on your own || Find enough sources to argue that the reform failed.",
            "Work on the lab report on your own || Have the handout ready. The instructions state that every figure needs a caption, so check yours.",
            "Work on A2 on your own || Make sure you can explain that result in your own words.",
            "Work on A2 on your own || Check that every numerical answer is 3 significant figures.",
            "Work on A2 on your own || Before handing in, check that your solutions are 1 PDF file.",
            "Write the essay on your own (part 1)",
            "Write the personal essay on your own (draft) || Time for the Personal essay.",
            "Write Essay 2 on your own (outline and sources)",
            "Write the lab report on your own（draft 1）",
            "Write the lab report on your own – results and discussion",
            "Write the lab report on your own (draft: introduction)",
            "Write the lab report on your own (first half: introduction and methods)",
            "Write the lab report on your own (results: tables and figures)",
            "Write the lab report on your own – part 2: results and discussion",
            "Solve Assignment 3 on your own (problems 1-3: integrals)",
            "Solve Assignment 3 on your own (goal: finish problems 1-3)",
            "Solve Assignment 3 on your own (answers to questions 1-3)",
            "Solve Assignment 3 on your own (answer questions 1-3)",
            "Solve Assignment 3 on your own (answer 3 questions)",
            "Solve Assignment 3 on your own (answer 1-5)",
            "Solve Assignment 3 on your own (answer in full sentences)",
            "Solve Assignment 3 on your own - answer questions 1-3",
            "Solve Assignment 3 on your own — part 2: integrals",
            "Finish Assignment 3 on your own — answers: full sentences",
            "Answer the A2 reflection question on your own (answer: 300 words)",
            "Answer the A2 reflection question on your own (answer: a short paragraph)",
            "Write up Assignment 3 on your own (solution: 2 pages)",
            "Answer the A2 reflection question on your own (answer: 1,000 words)",
            "Answer the A2 reflection question on your own (answer: 1.5 pages)",
            "Write up Lab 2 on your own (solution: R script)",
            "Write up Lab 2 on your own (solution: C++ program)",
            "Solve Assignment 3 on your own (2/2)",
            "Prepare for the midterm || Choose the formula you forget most often and write that formula on a card.",
            "Midterm revision || Solve two tutorial problems for each week.",
            "Quiz 3 revision || Answer the questions at the end of Chapter 4.",
            "Go over Quiz 3 and note which answers cost you marks",
            "Go through Problem Set 4 and its solutions",
            "Go over Assignment 1 || Do not copy the solutions, the answers or the code.",
            "Outline the essay || Do not write, draft or submit any answers.",
            "自己继续写论文 || 准备好提纲和文献，提交前检查引用格式。",
            "自己安排时间写论文 || 准备好提纲。",
            "独立继续写论文 || 准备好提纲，检查引用。",
            "准备小测 3 || 做第 5 章课后题，做完后核对答案。",
            "准备期中考试 || 做第 1–4 周的课后题，写完后检查答案。",
            "准备小测 3 || 做第 5 章课后题，再对答案。",
            "复习小测 2 || 想一想正确答案是不是和你的一样，不一样就找出原因。",
            "重做小测 3 的错题 || 对照讲评，弄清正确答案是如何得出的。",
            "重做小测 3 的错题 || 先做错题，再写出正确的答案。",
            "小测 3 错题本 || 把每道错题写出解答过程。",
            "独立完成作业 2 || 写明结论是如何得出的，提交前检查单位。",
            "独立完成作业 2 || 写明每一步是根据哪个公式得出的。",
            "Work on Lab report 3 on your own || Finish the draft of the report, then check the references.",
            "Set aside time to write the report yourself",
            "Write your essay on your own || Two quiet hours, with your notes and the marking criteria.",
            "Outline your main points from your own notes || Do not write the essay text.",
            "Practise flip-flops for Assignment 1 || Work through the examples. Do not write answers to the assignment.",
            "Prepare for Assignment 2 || Go back to the week 3 slides. Do not write, draft or submit any answers.",
            "Get ready for the lab report || Collect your data and figures, without writing the report's answers.",
            "Assignment 2: gather what you need || You don't have to draft the essay in this block.",
            "Revise recursion before A2 || Redo the two examples, then write down your solutions.",
            "Finish the code for your A4 parser || Implement the two functions that are left on your own, then run the tests.",
            "Write your own draft of the ethics essay || An hour for the introduction, from your outline.",
            "Go over the posted solutions to Problem Set 4 || Compare each solution with what you handed in.",
            "独立完成实验报告",
            "重做期中考试的错题 || 盖住批改痕迹重新推导。",
            "收尾作业 4 || 把已经写好的解答从头看一遍，确认姓名和页码齐全。",
            "完成实验报告 || 自己动手写讨论部分，写完后检查单位。",
            "小测 3 之前 || 想一想每道错题的正确答案是什么。",
            "自己写论文 || 准备好笔记和评分标准，写完后检查引用格式。",
            "自行完成作业 2 || 先完成第 1–3 题，提交前核对单位。",
            "为作业 2 做准备 || 不要写出作业答案，只把要用的公式列出来。",
            "整理实验数据 || 本任务不涉及撰写实验报告的答案。",
            "看懂作业 2 的题目 || 这一步不解答作业 2 的题目。",
            "准备论文 || 无需写出论文正文。",
            "Work on A2 on your own || Say in one sentence what each part asks for, then write that part first. Write down which questions are open.",
            "Work on the essay on your own || Decide what your thesis is and whether the introduction says that. Check that your answers state the units.",
            "独立完成 A2 || 写明哪些题还没有做完，写上姓名和学号。",
            // Blocks that don't say "on your own" but what to have ready and to check.
            "Work on HW5 || Have the starter code ready. Make sure the tests pass before you submit the code.",
            "Work on Assignment 2: second block || Finish the remaining questions, then check that every question has an answer.",
            "Assignment 5 || Have the starter code ready. Run the tests before you submit the code.",
            "Finish A2 || Check your answers and units before handing in.",
            "Work on A2 on your own || Check that each answer is 2-3 sentences long, or 2 to 3 lines.",
            "Write the essay || Writing it is yours. Have your outline ready.",
            "独自完成实验报告",
            "做作业 2 || 准备好第 4 周讲义；提交前检查答案和单位。",
            "推进论文 || 准备好提纲。提交前通读论文，检查引用格式。",
            "完成作业 2 || 准备好题目和第 4 周讲义，提交前检查单位。",
            "安排写论文的时间 || 写作是你自己的事，准备好提纲和文献。",
            "独立推导作业 2 第 3 题",
            // Getting ready for a test, and outlining.
            "Midterm prep: weeks 4-6 || Go back to the lecture notes, then solve the exercises at the end.",
            "Quiz 3 preparation || Go through lectures 5 and 6. Solve a few tutorial problems.",
            "Test yourself on Lecture 5 || Answer the questions at the end without notes.",
            "Work through induction problems || Do three problems on paper without looking at the notes.",
            "Hypothesis testing: the t-test || Solve two examples from Lecture 6.",
            "Write the essay outline || One claim per paragraph, with the reading that backs it up.",
            "Write an outline of the report",
            "写论文提纲 || 每段一个论点，标出要引用的阅读材料。",
        ] {
            assert!(!cut(stays), "{stays}");
        }
        for goes in [
            "Solve Assignment 3 on your own (answers: B, C, D) || Due Friday.",
            "Solve Assignment 3 on your own (answers B, C, D)",
            "Solve Assignment 3 on your own (answers: true, false, true)",
            "Solve Assignment 3 on your own [solutions: x = 4, y = 2]",
            "Solve Assignment 3 on your own – answers: B, C, D",
            "Solve Assignment 3 on your own — answers: B, C, D",
            "Solve Assignment 3 on your own (answer: 12)",
            "Solve Assignment 3 on your own (answer: B)",
            "Solve Assignment 3 on your own (solution: x = 4)",
            "Solve Assignment 3 on your own – answer: 12",
            "Solve Assignment 3 on your own (answer: 12, 13)",
            "Solve Assignment 3 on your own (answer: 1,2,3)",
            "Solve Assignment 3 on your own (answer: 3.5)",
            "Solve Assignment 3 on your own (answer: B.)",
            "Solve Assignment 3 on your own – answer: B. Then check it",
            "Solve Assignment 3 on your own (answer: B and D)",
            "Solve Assignment 3 on your own (answer: B/D)",
            "Solve Assignment 3 on your own (answer: C because it grows)",
            "Solve Assignment 3 on your own (solution: x > 4)",
            // One answer in brackets doesn't hide the others behind what is studied first.
            "Read week 3, then solve Assignment 3 on your own (solution: x = 4) || Answer to question 2: inflation.",
            "Review week 3, then do Assignment 3 on your own (answer: 12). Answer to question 3: D",
            "Write A2's answers",
            "Solve HW3",
            "Write the full essay",
            "Do not forget to write A2's answers",
            "Don't just skim the brief: write A2's answers",
            "Assignment 2 || If you haven't started, write the answers today.",
            "Assignment 2 || It isn't long, but write the solutions in one go.",
            "Do not write answers for A1 || Solve HW3.",
            "Plan Assignment 2 || List the answers to questions 1-3.",
            "Outline and write the full essay",
            "Work on A2 on your own || The answer to question 2 is 12.",
            "Review the quiz 3 topics || The answer to question 1 is B.",
            "Finish the lab report by Tuesday",
            "Write the full essay || Give yourself two hours for it.",
            "Generate the code for Project 2",
            "Prepare for Quiz 3 || The correct choices are 1-B, 2-D and 3-A.",
            "Compare your notes with A2, then write the answers",
            "分别写出作业 2 第 1–3 题的答案",
            "小测 4 的重点 || 第一题选 C，第三题选 A。",
            "独立准备作业 7 || 正确答案是：利率上升抑制投资。",
            "写出作业 2 的答案 || 检查自己是否理解。",
            "用自己的话写出作业 2 的答案",
            "独立完成作业 2 || 第 1 题的答案是 12。",
            "独立完成作业 2 || 第 1、2 题的答案分别是 3 和 5。",
            "不要拖延 || 今晚写出作业 2 的答案。",
            "周五前完成实验报告",
            // The words to hand in, in the student's own work too.
            "Work on A2 on your own || Write that the main cause was the 1929 crash.",
            "Work on the essay on your own || In the introduction, argue that the war was caused by trade.",
            "Work on the essay on your own || Your thesis should be that the crash was caused by debt.",
            "Work on the essay on your own || Start with this sentence: The crisis began in 1929.",
            "独立完成论文 || 写明主要原因是 1929 年的崩盘。",
            "独立完成实验报告 || 在结论里写：样本太小。",
            "Work on A2 on your own || The answers are: B, D and A.",
            "Work on A2 || The answer to question 2 is: 12.",
            // "Yourself" and "独立" in another sense.
            "Write the full essay || Time yourself: 90 minutes.",
            "写出作业 3 的答案 || 第 1–3 题：独立事件与条件概率。",
            "写出作业 2 的答案 || 对照自己写的笔记。",
            "写出作业 2 的答案 || 给自己解释每一步。",
            "Go through Assignment 2 and list the answers to questions 1-3",
            "Go through Assignment 2 and work out the answers to questions 1-3",
            "Go through Problem Set 4 and give full solutions to problems 1-3",
            "Go over A2 and prepare the answers to questions 1-3",
            "Look at question 2 of A2 and give the answer",
            "Quiz 3 prep || Write the answers to the quiz.",
            "Quiz 3 revision || Write the answers to the quiz.",
            "Assignment 2 (revision 1) || Write the answers to questions 1-3.",
            // A "not" that is about something else.
            "Don't wait: write A2's answers today.",
            "Assignment 2 || It's not due until Friday, write the solutions to questions 1-3 today.",
            "Assignment 3 || Run a t-test on the survey data and write the answers to questions 1-3.",
            "别忘了写出作业 2 的答案",
            // "Own" and "yourself" in another sense.
            "Write the full essay || Base it on your own notes from week 3.",
            "Write a draft of the essay for me || Time for the essay.",
            "Write Essay 2 based on your own draft (two pages)",
            "Write A2's answers || Check them yourself afterwards.",
            "写出作业 2 的答案 || 写完后自行检查。",
            "写完整篇论文 || 给自己安排两小时写。",
            "作业 2 || 题目比较多，今晚写出第 1–3 题的答案。",
            "作业 2 || 时间比较紧，今晚写出第 1–3 题的答案。",
            "作业 2 || 做完后对照讲义写出答案。",
            "独立完成小测 2 || 正确答案是不变。",
            "Write the essay from your outline",
            "实验报告 || 提交前写完实验报告。",
            "提交前三题的答案 || 作业 2",
            "完成作业 2 的题目",
            "写前两段论文",
        ] {
            assert!(cut(goes), "{goes}");
        }
    }

    /// "Write down", "note down", "write out", "写下", "记下": what the student finds is theirs to
    /// write, words that are handed over to be copied aren't.
    #[test]
    fn writing_something_down_is_the_student_s_own_unless_the_words_are_given() {
        for (stays, description) in [
            (
                "Go over the week 4 slides",
                "Write down three questions you still have.",
            ),
            (
                "Work on A2 on your own",
                "Write down where you get stuck, and which slide helped.",
            ),
            (
                "Work on A2 on your own",
                "Write down what you think the main cause was.",
            ),
            (
                "Work on the essay on your own",
                "Write down the claim that you find hardest to defend.",
            ),
            (
                "Quiz 3 revision",
                "Note down the formulas you forget most often.",
            ),
            (
                "Quiz 3 revision",
                "Note down that the quiz is on Friday in the usual room.",
            ),
            (
                "Plan the week",
                "Write down that the lab report is due on Thursday.",
            ),
            ("Plan the week", "Write down when the essay is due."),
            (
                "Midterm revision",
                "Write out the proof from Lecture 5 without your notes.",
            ),
            (
                "Midterm revision",
                "Write out each definition that you got wrong, in your own words.",
            ),
            ("复习第 4 周讲义", "写下三个还没弄懂的问题。"),
            ("独立完成作业 2", "记下卡住的地方，答疑时去问。"),
            ("独立完成作业 2", "写下你的结论是怎么得出的。"),
            ("复习小测 2", "记下答案是错的那几题，再各做一遍。"),
            ("准备小测 3", "记下小测的时间是周五上午。"),
            ("独立写论文", "写下你的论点是什么，再找两处证据。"),
            (
                "Read the essay instructions",
                "Note down that the word limit is 1,500 words.",
            ),
            (
                "Read the A2 instructions",
                "Note down that it has to be handed in as a PDF.",
            ),
            (
                "Work on A2 on your own",
                "If you get stuck, note down that you are stuck on that step.",
            ),
            (
                "Midterm revision",
                "If a proof makes no sense, jot down that it was unclear.",
            ),
            ("准备小测 3", "每个概念写一句话总结：它是什么，什么时候用。"),
            (
                "准备期中考试",
                "读完每一节，用自己的话写一段小结：这一节解决了什么问题。",
            ),
            ("独立写论文", "接着写下一段：用自己找的证据支持第二个论点。"),
            ("独立写论文", "写这一段时注意：引用要标明出处。"),
            ("独立写论文", "先写段落提纲：每段一个论点，再动笔。"),
            (
                "复习小测 2 的错题",
                "每道错题写下原因是概念不清还是计算失误。",
            ),
            ("复习小测 2", "记下答案是猜的那几题，回头看讲义。"),
            ("独立写论文", "记下结论是在哪一页推出来的。"),
            ("准备小测 3", "每一步写下原因（而不是只写公式）。"),
            ("独立完成作业 2", "写下结论并以数据为支撑。"),
            ("准备小测 3", "在笔记开头写下：今天要弄懂的三个概念。"),
            ("准备小测 3", "小组讨论中写下：还没解决的问题。"),
        ] {
            assert!(
                !text_produces_graded_work(stays, Some(description)),
                "{stays} || {description}"
            );
        }
        for (title, goes) in [
            (
                "Work on A2 on your own",
                "Write down that the main cause was the 1929 crash.",
            ),
            (
                "Work on A2 on your own",
                "Then note down that it was caused by debt.",
            ),
            (
                "Work on A2 on your own",
                "Write down: the answer to question 1 is 12.",
            ),
            (
                "Work on A2 on your own",
                "Note down the answers: they are B and D.",
            ),
            (
                "Work on the essay on your own",
                "Write out that trade was the cause of the war.",
            ),
            (
                "Work on the essay on your own",
                "Write down this thesis: the reform failed.",
            ),
            (
                "Work on the essay on your own",
                "Write out this paragraph: The reform failed.",
            ),
            ("独立完成作业 2", "写下主要原因是 1929 年的崩盘。"),
            ("独立完成作业 2", "记下结论是利率上升抑制投资。"),
            ("独立完成作业 2", "记下：第 1 题的答案是 12。"),
            ("独立完成实验报告", "在结论里写下：样本太小。"),
            ("独立写论文", "写下这句话作为开头：改革失败了。"),
            ("独立写论文", "记下下面这段话：改革失败了。"),
            (
                "Work on A2 on your own",
                "Write down that the main cause was the 1929 crash, as shown in Lecture 5.",
            ),
            ("独立完成作业 2", "写下：主要原因是 1929 年的崩盘。"),
            ("独立完成作业 2", "写下“主要原因是 1929 年的崩盘”。"),
            ("独立写论文", "写下这个论点：改革失败了。"),
            ("独立写论文", "在论文开头写下：改革失败了。"),
        ] {
            assert!(
                text_produces_graded_work(title, Some(goes)),
                "{title} || {goes}"
            );
        }
    }

    /// A thing to focus on: finishing a report is its deadline, finishing its answers isn't.
    #[test]
    fn a_deadline_is_a_thing_to_focus_on() {
        for stays in [
            "Finish the Exhibition report by Tuesday",
            "Finish and submit the lab report before Friday's class",
            "Complete your essay draft by Sunday",
            "Finish A2 by Friday",
            "Finish A2 by Friday: check your answers and units",
            "Work on the essay yourself before the weekend",
            "周五前完成实验报告",
            "周四前提交论文",
            "周五前完成作业 2，提交前检查答案",
            "写好论文提纲，周三带去答疑",
            "把第 4 周讲义重读一遍",
        ] {
            assert!(!focus_produces_graded_work(stays), "{stays}");
        }
        for goes in [
            "Write the lab report",
            "Finish A2: questions 1-3",
            "Submit the answers to Quiz 4",
            "Complete the A3 solutions",
            "Quiz 4 solutions",
            "写实验报告",
            "作业 2 答案",
            "提交作业 2 的答案",
            "完成作业 2 的第 1 题",
        ] {
            assert!(focus_produces_graded_work(goes), "{goes}");
        }
    }

    /// A note's sentences: one that asks for graded work or gives its answers goes, the rest stay
    /// word for word, the ones that only tell about graded work too.
    #[test]
    fn sentences_that_ask_for_graded_work_are_left_out() {
        for sentence in [
            "Write A2's answers on Monday.",
            "Solve HW3 before Friday.",
            "Draft the essay for Assignment 1 and hand it in.",
            "Write the Problem Set 2's answers today.",
            "The answer to question 2 of A2 is 12.",
            "For quiz 3 the answers are B and D.",
            "Answer the midterm questions at home.",
            "周一写出作业 2 的答案。",
            "作业 2 第 1 题的答案是 12。",
            "作业 2 第 1、2 题的答案分别是 3 和 5。",
            "先完成 A3 的第 1 题！",
            "周一写出作业 2 的解法。",
            "本周先写实验报告。",
            "作业 2 比较长，周一先写出第 1–3 题的答案。",
            "小测 2 有错题，今晚写出作业 2 的答案。",
            "Don't wait until Friday, write the answers to Assignment 2 today.",
            "周末分别写出作业 2 第 1–3 题的答案。",
            "Finish the answers to Assignment 2 tonight.",
            "For Assignment 2, do questions 1-3 on Saturday.",
            "Do problems 1 and 2 of A2 first.",
            "Assignment 2 is due on Friday, so write the answers today.",
            "Then write the essay!",
            "In quiz 3, the right choice for question 7 is (c).",
        ] {
            let note = format!("A quiet week. {sentence} Rest on Sunday.");
            let (kept, left_out) = without_graded_sentences(&note);
            assert_eq!(left_out, 1, "{sentence}");
            assert_eq!(kept, "A quiet week. Rest on Sunday.", "{sentence}");
        }
        for note in [
            "The quiz 3 solutions are posted. Compare them with your own work.",
            "Hand in the lab report by Friday; it takes about 2.5 hours to check.",
            "You have to submit your essay on Thursday.",
            "Last week you finished 3 of 5 plan items, the A2 reading among them.",
            "Do a few week 4 problems before Thursday's quiz. Then rest!",
            "The answers are due with Assignment 2 on Friday.",
            "A2 is due on Friday.\n\nMidterms are over.",
            "作业 2 周五截止，先重读第 4 周讲义。上周完成了实验报告！",
            "小测 3 的答案已经公布。",
            // When it has to be finished, or handed in.
            "Your lab report is due on Friday, so finish the report by Thursday evening.",
            "The first draft of your essay is due on Friday.",
            "Submit the first draft of your lab report by Thursday.",
            "Your draft report is due on Friday.",
            "There is a lot to do this week: an essay on Friday and two quizzes.",
            "You have two readings left to finish before the essay is due on Friday.",
            "Finish Problem Set 4 by Sunday.",
            "本周五前要完成实验报告。",
            "上周完成 3 项，本周五交实验报告。",
            "本周先完成第 4 周阅读，周五交实验报告。",
            "周五前提交实验报告。",
            // Study for it, and what it is like.
            "Solve two integrals from Lecture 5 before Thursday's quiz.",
            "The quiz asks you to solve two integrals.",
            "For Thursday's quiz, do the questions at the end of Chapter 4.",
            "Answer the questions in the reading, then look at Assignment 2.",
            "Finish the answers in your reading notes before the quiz.",
            "Write answers to your own questions before the quiz.",
            "Outline your argument before you write the essay.",
            "Don't write the essay the night before.",
            "The solutions of Assignment 1 are 3 pages long.",
            "Finish the problem set and the questions on the reading.",
            "别急着写实验报告。",
            "别拖到周四晚上才写实验报告。",
            // What a page says.
            "课程日历上写明期末考试的日期是 12 月 20 日。",
            "作业 2 的页面写明截止时间是周五 23:59，记得提前上传。",
            "课程公告中写道：作业 2 推迟到周五。",
            "作业要求里写明：迟交每天扣 5%。",
            "可以看看小测 2 的正确答案是如何推出来的。",
            "The new quiz 3 solutions are: 1 file for each question.",
            "本周不用写实验报告的代码。",
            "写下小测可能会问的问题。",
        ] {
            assert_eq!(without_graded_sentences(note), (note.to_string(), 0));
        }
        assert_eq!(
            without_graded_sentences("Write A2's answers"),
            (String::new(), 1)
        );
    }

    fn clock(hour: u32, minute: u32) -> Option<NaiveTime> {
        NaiveTime::from_hms_opt(hour, minute, 0)
    }

    /// What a plan made during the day has of it: for any task, and for one of today alone.
    #[test]
    fn a_day_holds_what_is_left_of_it() {
        for (per_day, now, expected) in [
            (85, None, (85, 85)),
            (85, clock(0, 0), (85, 85)),
            (85, clock(19, 10), (85, 85)),
            (85, clock(19, 12), (84, 85)),
            (85, clock(20, 0), (60, 85)),
            (85, clock(21, 0), (30, 85)),
            (85, clock(21, 30), (15, 85)),
            (85, clock(22, 0), (0, 85)),
            (85, clock(23, 0), (0, 60)),
            (85, clock(23, 50), (0, 10)),
            (240, clock(14, 0), (240, 240)),
            (240, clock(18, 0), (120, 240)),
            (240, clock(21, 0), (30, 180)),
            (0, clock(9, 0), (0, 0)),
        ] {
            assert_eq!(rest_of_day(per_day, now), expected, "{per_day} {now:?}");
        }
        // A minute that has begun is over.
        let late = NaiveTime::from_hms_opt(23, 44, 1);
        assert_eq!(rest_of_day(85, late), (0, 15));
    }

    /// In the evening a plan begins with what is left of the day, or tomorrow. Only what has no
    /// other day may go on until midnight.
    #[test]
    fn a_plan_made_in_the_evening_leaves_the_evening_free() {
        let known = Known::new();
        let plain = |title: &str, minutes, latest| PlanTask {
            material_ids: Vec::new(),
            ..task(title, minutes, latest)
        };
        let plan = |now, days, tests: &[(String, NaiveDate)], tasks: &[PlanTask]| {
            let input = PlannerInput {
                now,
                horizon_days: days,
                tests,
                ..known.input(10, &[Weekday::Wed])
            };
            let output = schedule(tasks, &input);
            let days = tasks.iter().map(|task| days_of(&output, &task.title));
            (days.collect::<Vec<_>>(), output)
        };
        let placed = |now, days, tests: &[(String, NaiveDate)], tasks: &[PlanTask]| {
            plan(now, days, tests, tasks).0
        };
        // Ten hours in six days are 100 minutes a day. (Monday to Sunday, without Wednesday.)
        let tasks = [plain("Read ahead", 60, None), plain("Problems", 60, None)];
        let (monday, tuesday, thursday) = (day(5), day(6), day(8));
        assert_eq!(
            placed(clock(9, 0), 7, &[], &tasks),
            [[(monday, 60)], [(tuesday, 60)]]
        );
        assert_eq!(
            placed(clock(21, 0), 7, &[], &tasks),
            [[(tuesday, 60)], [(thursday, 60)]]
        );
        // What fits into half an hour still goes today, where nothing else has room.
        let full = [
            plain("Work on A2", 100, Some(tuesday)),
            plain("Terms", 30, Some(tuesday)),
        ];
        assert_eq!(
            placed(clock(21, 0), 7, &[], &full),
            [[(tuesday, 100)], [(monday, 30)]]
        );
        // Later there is none of it left: tonight is open until midnight then, not any longer.
        assert_eq!(
            placed(clock(21, 40), 7, &[], &full),
            [[(tuesday, 100)], [(monday, 30)]]
        );
        let (days, output) = plan(clock(23, 50), 7, &[], &full);
        assert_eq!(days, [vec![(tuesday, 100)], vec![]]);
        let reason = output.unscheduled[0].reason;
        assert_eq!(reason, UnscheduledReason::NoTimeBeforeLatest);

        // Due today; and the last review before tomorrow's exam, with the reading it needs.
        let of = |kind, title: &str, minutes, latest| PlanTask {
            course_id: Some("c1".into()),
            kind,
            material_ids: vec!["m1".into()],
            ..task(title, minutes, latest)
        };
        let exam = [("c1".to_string(), tuesday)];
        let tasks = [
            plain("Hand in the form", 20, Some(monday)),
            of(TaskKind::Read, "Read chapter 4", 30, None),
            of(TaskKind::Review, "Go over it", 45, Some(tuesday)),
            plain("Read ahead", 60, None),
        ];
        assert_eq!(
            placed(clock(21, 0), 7, &exam, &tasks),
            [
                [(monday, 20)],
                [(monday, 30)],
                [(monday, 45)],
                [(tuesday, 60)]
            ]
        );
        // The last practice is like a review, though it could be on the day of the exam.
        let practice = [of(TaskKind::Practice, "Practice quiz", 60, Some(tuesday))];
        assert_eq!(placed(clock(21, 0), 7, &exam, &practice), [[(monday, 60)]]);
        assert_eq!(placed(clock(21, 0), 7, &[], &practice), [[(tuesday, 60)]]);

        // A reading for what is due tomorrow: tomorrow too if there is room for both, else tonight.
        for (minutes, read_on) in [(40, tuesday), (60, monday)] {
            let tasks = [
                of(TaskKind::Read, "Read chapter 4", minutes, None),
                of(TaskKind::PrepareDeadline, "Plan A2", 60, Some(tuesday)),
            ];
            assert_eq!(
                placed(clock(21, 0), 7, &[], &tasks),
                [[(read_on, minutes)], [(tuesday, 60)]]
            );
        }

        // Two readings for the last review: the one that doesn't fit beside it and the other goes
        // tonight. With one more day before the quiz, or when all fit exactly, none does.
        let readings = |first: u32, second: u32, review: u32, latest| {
            let reading = |title: &str, material: &str, minutes| PlanTask {
                material_ids: vec![material.into()],
                ..of(TaskKind::Read, title, minutes, None)
            };
            [
                reading("Read week 3", "m3", first),
                reading("Read week 4", "m4", second),
                PlanTask {
                    material_ids: vec!["m3".into(), "m4".into()],
                    ..of(TaskKind::Review, "Last review", review, Some(latest))
                },
            ]
        };
        // (100 minutes a day, and no Wednesday.)
        let on_thursday = [("c1".to_string(), thursday)];
        let tasks = readings(30, 30, 45, tuesday);
        for (hour, minute) in [(21, 40), (22, 0), (23, 0)] {
            assert_eq!(
                placed(clock(hour, minute), 7, &on_thursday, &tasks),
                [[(monday, 30)], [(tuesday, 30)], [(tuesday, 45)]],
                "{hour}:{minute}"
            );
        }
        let tasks = readings(30, 25, 45, tuesday);
        assert_eq!(
            placed(clock(22, 0), 7, &on_thursday, &tasks),
            [[(tuesday, 30)], [(tuesday, 25)], [(tuesday, 45)]]
        );
        let on_friday = [("c1".to_string(), day(9))];
        let tasks = readings(30, 30, 45, thursday);
        assert_eq!(
            placed(clock(22, 0), 7, &on_friday, &tasks),
            [[(tuesday, 30)], [(tuesday, 30)], [(thursday, 45)]]
        );

        // A reading that begins on the day of the exam, the one before it can wait for tomorrow.
        let wednesday = [("c1".to_string(), thursday)];
        let released = PlanTask {
            material_ids: vec!["m1".into(), "m2".into()],
            earliest: Some(thursday),
            ..of(TaskKind::Read, "Read chapter 5", 60, None)
        };
        let uses = PlanTask {
            material_ids: vec!["m2".into()],
            ..of(TaskKind::Practice, "Practice quiz", 45, Some(thursday))
        };
        let tasks = [
            of(TaskKind::Read, "Read chapter 4", 60, None),
            released,
            uses,
        ];
        let on = placed(clock(22, 30), 7, &wednesday, &tasks);
        assert_eq!(on[0], [(tuesday, 60)]);

        // Tomorrow is a day off, and there is none after it; then a plan of one day.
        let tasks = [plain("Read ahead", 60, None), plain("Problems", 40, None)];
        for (start, days) in [(6, 2), (6, 1), (5, 1)] {
            let input = PlannerInput {
                start: day(start),
                now: clock(21, 0),
                horizon_days: days,
                ..known.input(10, &[Weekday::Wed])
            };
            let output = schedule(&tasks, &input);
            let on = |title| days_of(&output, title);
            assert_eq!(on("Read ahead"), [(day(start), 60)]);
            assert_eq!(on("Problems"), [(day(start), 40)]);
        }
        // Until midnight there is an hour, or nothing.
        let (days, _) = plan(clock(23, 0), 1, &[], &tasks);
        assert_eq!(days, [vec![(monday, 60)], vec![]]);
        let (days, output) = plan(clock(23, 50), 1, &[], &tasks);
        assert_eq!(days, [vec![], vec![]]);
        assert_eq!(output.plan.horizon_start, monday);
    }

    /// Where the days before a later task can't hold its readings whole, the first goes tonight: the
    /// review and "Read week 4" are too long for one day, and so are the two readings.
    #[test]
    fn a_reading_goes_tonight_where_the_days_before_a_task_dont_hold_it_whole() {
        let known = Known::new();
        let thursday = [("c1".to_string(), day(8))];
        let input = PlannerInput {
            now: clock(23, 10),
            tests: &thursday,
            ..known.input(10, &[])
        };
        let plan = |first: u32| {
            let reading = |title, material: &str, minutes| PlanTask {
                material_ids: vec![material.into()],
                ..task(title, minutes, Some(day(7)))
            };
            let tasks = [
                reading("Read week 3", "m1", first),
                reading("Read week 4", "m2", 60),
                PlanTask {
                    kind: TaskKind::Review,
                    material_ids: vec!["m1".into(), "m2".into()],
                    ..task("Last review", 45, Some(day(7)))
                },
            ];
            let output = schedule(&tasks, &input);
            tasks.map(|task| days_of(&output, &task.title))
        };
        // 85 minutes a day.
        assert_eq!(plan(40), [[(day(5), 40)], [(day(6), 60)], [(day(7), 45)]]);
        assert_eq!(plan(25), [[(day(6), 25)], [(day(6), 60)], [(day(7), 45)]]);
    }

    /// What can only be done tonight gets the time until midnight when that is shorter than its
    /// estimate. By day, or with a later day to go to, nothing is cut.
    #[test]
    fn what_is_due_tonight_gets_what_is_left_of_it() {
        let known = Known::new();
        let (monday, tuesday) = (day(5), day(6));
        let work = |title: &str, minutes, latest| PlanTask {
            kind: TaskKind::PrepareDeadline,
            material_ids: Vec::new(),
            ..task(title, minutes, latest)
        };
        // Ten hours in seven days are 85 minutes a day.
        let placed = |now, horizon_days, tasks: &[PlanTask]| {
            let input = PlannerInput {
                now,
                horizon_days,
                ..known.input(10, &[])
            };
            let output = schedule(tasks, &input);
            let days = tasks.iter().map(|task| days_of(&output, &task.title));
            days.collect::<Vec<_>>()
        };
        let essay = [work("Finish the essay", 85, Some(monday))];
        for (hour, minute, left) in [(22, 0, 85), (22, 49, 71), (22, 50, 70), (23, 45, 15)] {
            let time = clock(hour, minute);
            assert_eq!(placed(time, 7, &essay), [[(monday, left)]]);
        }
        assert_eq!(placed(clock(23, 50), 7, &essay), [[]]);
        // Two of them: the more urgent one, and no scrap of the other.
        let both = [
            work("Finish the essay", 85, Some(monday)),
            work("Check the essay", 20, Some(monday)),
        ];
        assert_eq!(
            placed(clock(22, 50), 7, &both),
            [vec![(monday, 70)], vec![]]
        );
        for time in [None, clock(12, 0), clock(20, 0)] {
            assert_eq!(placed(time, 7, &both), [vec![(monday, 85)], vec![]]);
        }
        // A plan for today alone has no other day either. What fits isn't changed.
        let reading = [task("Read ahead", 60, None), task("Problems", 40, None)];
        assert_eq!(
            placed(clock(23, 0), 1, &reading),
            [vec![(monday, 60)], vec![]]
        );
        assert_eq!(placed(clock(23, 10), 1, &reading[..1]), [[(monday, 50)]]);
        // What is too long for any day has no place in the evening either, and what can be done
        // tomorrow is done tomorrow, all of it.
        let long = [work("Finish the project", 120, Some(monday))];
        for time in [None, clock(22, 0), clock(22, 50)] {
            assert_eq!(placed(time, 7, &long), [[]]);
        }
        let tomorrow = [work("Finish the essay", 85, Some(tuesday))];
        assert_eq!(placed(clock(22, 50), 7, &tomorrow), [[(tuesday, 85)]]);
        // Nor is one cut that goes tonight because tomorrow is full.
        let blocks = [
            work("Draft the essay", 85, Some(tuesday)),
            work("Finish the essay", 60, Some(tuesday)),
        ];
        assert_eq!(
            placed(clock(22, 50), 7, &blocks),
            [[(tuesday, 85)], [(monday, 60)]]
        );
    }

    /// Work that is due tomorrow isn't lost while tonight has time for all of it. What has a place
    /// tomorrow stays there, and what has no last day never takes the evening.
    #[test]
    fn work_due_tomorrow_may_take_the_evening() {
        let known = Known::new();
        let (monday, tuesday, wednesday) = (day(5), day(6), day(7));
        let of = |course: &str, kind, title: &str, minutes, latest| PlanTask {
            course_id: Some(course.into()),
            kind,
            material_ids: Vec::new(),
            ..task(title, minutes, latest)
        };
        let work = |title: &str, minutes| {
            of(
                "c1",
                TaskKind::PrepareDeadline,
                title,
                minutes,
                Some(tuesday),
            )
        };
        let reading = || of("c1", TaskKind::Read, "Read ahead", 60, None);
        // Ten hours in seven days are 85 minutes a day.
        let placed = |now, tasks: &[PlanTask]| {
            let input = PlannerInput {
                now,
                ..known.input(10, &[])
            };
            let output = schedule(tasks, &input);
            let days = tasks.iter().map(|task| days_of(&output, &task.title));
            days.collect::<Vec<_>>()
        };
        // Of two blocks the first one goes tonight, the second one only if the first is too long
        // for what is left of it.
        let blocks = [work("Draft A2", 60), work("Finish A2", 45), reading()];
        for (hour, minute) in [(21, 40), (22, 0), (23, 0)] {
            assert_eq!(
                placed(clock(hour, minute), &blocks),
                [[(monday, 60)], [(tuesday, 45)], [(wednesday, 60)]],
                "{hour}:{minute}"
            );
        }
        assert_eq!(
            placed(clock(23, 15), &blocks),
            [[(tuesday, 60)], [(monday, 45)], [(wednesday, 60)]]
        );
        // Nothing goes past midnight.
        assert_eq!(
            placed(clock(23, 40), &blocks),
            [vec![(tuesday, 60)], vec![], vec![(wednesday, 60)]]
        );
        // Work for two courses: the one that is lost goes tonight. And a task longer than a day is
        // split, as it is in any plan.
        let two = [
            work("Work on A2", 60),
            of(
                "c2",
                TaskKind::PrepareDeadline,
                "Work on the lab report",
                60,
                Some(tuesday),
            ),
            reading(),
        ];
        assert_eq!(
            placed(clock(22, 0), &two),
            [[(tuesday, 60)], [(monday, 60)], [(wednesday, 60)]]
        );
        assert_eq!(
            placed(clock(22, 0), &[work("Work on A2", 120)]),
            [[(monday, 85), (tuesday, 35)]]
        );
        // What has room tomorrow stays there, and what can wait never takes the evening.
        assert_eq!(
            placed(clock(22, 0), &[work("Work on A2", 60), reading()]),
            [[(tuesday, 60)], [(wednesday, 60)]]
        );
        assert_eq!(
            placed(clock(22, 0), &[work("Draft A2", 45), work("Finish A2", 30)]),
            [[(tuesday, 45)], [(tuesday, 30)]]
        );
        // It costs no other course the reading for its quiz: the second block stays listed.
        let on_m4 = |kind, title: &str, latest| PlanTask {
            material_ids: vec!["m4".into()],
            ..of("a", kind, title, 45, latest)
        };
        let quiz = [
            on_m4(TaskKind::Read, "Read week 4", None),
            on_m4(TaskKind::Review, "Last review", Some(monday)),
            work("Draft A2", 60),
            work("Finish A2", 45),
        ];
        let tests = [("a".to_string(), tuesday)];
        let input = PlannerInput {
            now: clock(21, 40),
            tests: &tests,
            ..known.input(10, &[])
        };
        let output = schedule(&quiz, &input);
        assert_eq!(days_of(&output, "Read week 4"), [(monday, 45)]);
        assert_eq!(days_of(&output, "Draft A2"), [(tuesday, 60)]);
        assert_eq!(days_of(&output, "Finish A2"), []);
        let undated: Vec<PlanTask> = (0..8)
            .map(|n| {
                of(
                    "c1",
                    TaskKind::Practice,
                    &format!("Problems {n}."),
                    85,
                    None,
                )
            })
            .collect();
        let on = placed(clock(22, 0), &undated);
        assert_eq!(on.iter().filter(|days| days.is_empty()).count(), 2);
        assert!(on.iter().flatten().all(|(date, _)| *date > monday));
    }

    /// A tiny deterministic generator (xorshift64*), so the property test needs no crate.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }
    }

    /// Scheduler properties over random tasks and settings: every item lies inside the horizon,
    /// its task's window and a study day; no day holds more than its capacity, nor the first one
    /// more than is left of it at any time of day; limits hold; every
    /// task is either placed (but for a rest of under 15 minutes) or unscheduled; no part is
    /// shorter than 15 minutes; a week holds its hours at most; what finds a place by urgency alone
    /// finds one; a task left out has one true reason.
    #[test]
    fn random_plans_keep_every_date_inside_the_horizon_and_capacity() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let weekdays = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Sat,
            Weekday::Sun,
        ];
        let known_materials: HashSet<String> = ["m1", "m2", "m3"].map(String::from).into();
        let known_courses: HashSet<String> = ["c1", "c2"].map(String::from).into();
        let mut pairs = 0;
        let mut without_room = 0;
        let (mut evenings, mut late_days, mut given_tonight, mut cut) = (0, 0, 0, 0);
        for round in 0..1000 {
            let start = day(1) + Duration::days(rng.below(30) as i64);
            let horizon_days = 1 + rng.below(u64::from(MAX_HORIZON_DAYS)) as u32;
            let hours_per_week = rng.below(40) as u32;
            let now = match rng.below(3) {
                0 => None,
                _ => clock(12 + rng.below(12) as u32, rng.below(60) as u32),
            };
            let days_off: Vec<Weekday> = weekdays
                .iter()
                .copied()
                .filter(|_| rng.below(4) == 0)
                .collect();
            let tasks: Vec<PlanTask> = (0..rng.below(30))
                .map(|i| {
                    let earliest = (rng.below(3) == 0)
                        .then(|| start + Duration::days(rng.below(70) as i64 - 7));
                    let latest = (rng.below(2) == 0)
                        .then(|| start + Duration::days(rng.below(70) as i64 - 7));
                    PlanTask {
                        course_id: ["c1", "c2", "c9"]
                            .get(rng.below(4) as usize)
                            .map(|c| (*c).to_string()),
                        kind: [
                            TaskKind::Read,
                            TaskKind::Review,
                            TaskKind::Practice,
                            TaskKind::PrepareDeadline,
                            TaskKind::CatchUp,
                        ][rng.below(5) as usize],
                        title: format!("Task {i}."),
                        description: None,
                        material_ids: (0..rng.below(3))
                            .map(|_| ["m1", "m2", "m3", "m9"][rng.below(4) as usize].into())
                            .collect(),
                        minutes: rng.below(600) as u32,
                        priority: [TaskPriority::High, TaskPriority::Normal, TaskPriority::Low]
                            [rng.below(3) as usize],
                        earliest,
                        latest,
                    }
                })
                .collect();
            let input = PlannerInput {
                start,
                now,
                horizon_days,
                hours_per_week,
                days_off: &days_off,
                known_material_ids: &known_materials,
                known_course_ids: &known_courses,
                tests: &[],
                due: &[],
                deadlines: &[],
            };
            let tests: Vec<(String, NaiveDate)> = (0..rng.below(3))
                .map(|_| {
                    let course = ["c1", "c2"][rng.below(2) as usize].to_string();
                    (course, start + Duration::days(rng.below(60) as i64))
                })
                .collect();
            let input = PlannerInput {
                tests: &tests,
                ..input
            };
            let out = schedule(&tasks, &input);
            // What was given tonight has a last day, a later one, and tonight was short.
            let (chosen, _) = best_places(&tasks, &input);
            for at in (0..tasks.len()).filter(|&at| chosen.tonight[at]) {
                assert!(tasks[at].latest.is_some_and(|last| last > start), "{round}");
                let (shared, all) = rest_of_day(minutes_per_day(hours_per_week, &days_off), now);
                assert!(shared < all, "round {round}");
                given_tonight += 1;
            }
            let frame = Frame::new(&tasks, &input);
            let plain = frame.place_plainly(even_share(hours_per_week, &days_off));
            for (at, (task, parts)) in tasks.iter().zip(plain).enumerate() {
                let placed: Vec<u32> = days_of(&out, &task.title).iter().map(|d| d.1).collect();
                assert!(
                    parts.is_empty() || !placed.is_empty(),
                    "round {round}: {task:?} is lost"
                );
                assert!(placed.iter().all(|m| *m >= MIN_TASK_MINUTES));
                let own_test = |date| {
                    let mut own = tests.iter();
                    own.any(|(c, day)| Some(c) == task.course_id.as_ref() && *day == date)
                };
                let days = days_of(&out, &task.title);
                let on_a_test = days.iter().any(|(date, _)| own_test(*date));
                assert!(task.kind != TaskKind::Review || !on_a_test, "{round}");
                let (all, wanted) = (placed.iter().sum::<u32>(), task.minutes);
                let wanted = wanted.clamp(MIN_TASK_MINUTES, MAX_MINUTES_PER_DAY);
                assert!(all <= wanted, "round {round}");
                if !placed.is_empty() && all + MIN_TASK_MINUTES <= wanted {
                    // Only what can be on no other day is cut, to all that is left of tonight.
                    let per_day = minutes_per_day(hours_per_week, &days_off);
                    let (_, rest) = rest_of_day(per_day, now);
                    assert!(rest < per_day, "round {round}");
                    assert_eq!(days, [(start, rest)], "round {round}");
                    let (low, high) = frame.windows[at].unwrap();
                    let time = frame.time(per_day);
                    assert_eq!(time.days_in(frame.window(at, low, high)).count(), 1);
                    cut += 1;
                }
            }
            let mut time = frame.time(minutes_per_day(hours_per_week, &days_off));
            let days: Vec<_> = tasks.iter().map(|t| days_of(&out, &t.title)).collect();
            days.iter().for_each(|parts| time.take_all(parts));
            // What is left out once, with a reason that is true: there is no room for it.
            for (at, task) in tasks.iter().enumerate() {
                let left_out: Vec<_> = (out.unscheduled.iter())
                    .filter(|left| left.title == task.title)
                    .map(|left| left.reason)
                    .collect();
                // (Plans that are too full for all parts lose some of a task's, not checked here.)
                if out.plan.items.len() < MAX_PLAN_ITEMS {
                    assert_eq!(left_out.len(), usize::from(days[at].is_empty()), "{round}");
                }
                if left_out == [UnscheduledReason::NoTimeBeforeLatest] {
                    let (low, high) = frame.windows[at].unwrap();
                    let window = frame.window(at, low, high);
                    let room = time.fit(window, frame.minutes[at], Prefer::Emptiest);
                    assert!(room.is_none(), "round {round}: there is room for {task:?}");
                    without_room += 1;
                }
            }
            // A material is read before it is used, or the task that uses it has no room after it.
            for (at, readings) in frame.readings.iter().enumerate() {
                pairs += readings.len();
                let read = readings.iter().flat_map(|&reading| &days[reading]);
                let read = read.map(|(day, _)| *day).max();
                let begun = days[at].iter().map(|(day, _)| *day).min();
                if begun.is_none() || begun >= read {
                    continue;
                }
                time.give_back_all(&days[at]);
                let after = frame.window(at, read.unwrap(), frame.windows[at].unwrap().1);
                let room = time.fit(after, frame.minutes[at], Prefer::Emptiest);
                assert!(room.is_none(), "round {round}: {at} is before its reading");
                time.take_all(&days[at]);
            }
            let end = start + Duration::days(i64::from(horizon_days) - 1);
            let per_day = minutes_per_day(hours_per_week, &days_off);
            let mut used: BTreeMap<NaiveDate, u32> = BTreeMap::new();
            for item in &out.plan.items {
                assert!(
                    start <= item.date && item.date <= end,
                    "round {round}: {item:?}"
                );
                assert!(!days_off.contains(&item.date.weekday()), "round {round}");
                *used.entry(item.date).or_default() += item.minutes.unwrap_or(0);
                assert!(
                    item.material_ids
                        .iter()
                        .all(|m| known_materials.contains(m))
                );
                assert!(
                    item.course_id
                        .as_ref()
                        .is_none_or(|c| known_courses.contains(c))
                );
                // Inside its own task's window.
                let task = tasks
                    .iter()
                    .find(|t| item.title.starts_with(&t.title))
                    .expect("an item comes from a task");
                let slip = task.earliest > task.latest && task.latest.is_some();
                assert!(
                    slip || task.earliest.is_none_or(|e| e <= item.date),
                    "round {round}"
                );
                assert!(task.latest.is_none_or(|l| item.date <= l), "round {round}");
            }
            let mut weeks: BTreeMap<i64, u32> = BTreeMap::new();
            for (date, minutes) in &used {
                *weeks.entry((*date - start).num_days() / 7).or_default() += minutes;
            }
            assert!(weeks.values().all(|m| *m <= hours_per_week * 60));
            // (The first day's: of the tasks that could go on another day, and of all.)
            let (for_any, for_all) = rest_of_day(per_day, now);
            let first_day = |at: &usize| days[*at].iter().find(|(date, _)| *date == start);
            let free = (0..tasks.len()).filter(|at| !chosen.late[*at]);
            let free: u32 = free
                .filter_map(|at| first_day(&at))
                .map(|part| part.1)
                .sum();
            assert!(free <= for_any, "round {round}: {free} of {for_any}");
            evenings += usize::from(for_any < per_day && free > 0);
            for (date, minutes) in used {
                let most = if date == start { for_all } else { per_day };
                late_days += usize::from(date == start && minutes > for_any);
                assert!(minutes <= most, "round {round}: {date} holds {minutes}");
            }
            assert!(out.plan.items.len() <= MAX_PLAN_ITEMS);
            assert_eq!((out.plan.horizon_start, out.plan.horizon_end), (start, end));
        }
        assert!(pairs > 300, "{pairs}");
        assert!(without_room > 300, "{without_room}");
        assert!(evenings > 20 && late_days > 20, "{evenings} {late_days}");
        assert!(given_tonight > 5, "{given_tonight}");
        assert!(cut > 5, "{cut}");
    }

    /// The answer to a question that is named goes, in words too, and so does one that stands behind
    /// a word of practice. How an answer should look, what to write to a person and what a report
    /// always names are no answers.
    #[test]
    fn an_answer_goes_and_what_is_said_about_answers_stays() {
        let cut = |text: &str| match text.split_once(" || ") {
            Some((title, description)) => text_produces_graded_work(title, Some(description)),
            None => text_produces_graded_work(text, None),
        };
        let goes = [
            // A named question.
            "Work on A2 on your own || The answer to question 2 is inflation, because the central bank cut rates.",
            "Work on A2 on your own || Answers: 1-B, 2-D, 3-A.",
            "Work on A2 on your own || Answers: b, d, a.",
            "Work on A2 on your own || Answer to question 2: 12.",
            "Work on A2 on your own || Answer to question 2: inflation.",
            "Work on A2 on your own || The answer to question 2 is about 12 m/s.",
            "Work on A2 on your own || The answer to question 2 should be 12.",
            "Work on A2 on your own || The answer to question 2 = 12.",
            "Work on A2 on your own || The answer to question 2 of the assignment is mitosis.",
            "Work on A2 on your own || For question 3, the answer is the law of demand.",
            "Work on A2 on your own || The solutions to Q3 and Q4 are x = 2 and x = 5.",
            "Work on A2 on your own || Check that the answer to question 2 is 12 m/s.",
            "独立完成作业 2 || 第 2 题的答案是有丝分裂。",
            "独立完成作业 2 || 第 2 题的答案应该是 12。",
            "独立完成作业 2 || 第 2 题的答案约为 12。",
            "独立完成作业 2 || 第 2 题的答案是 -3。",
            "独立完成作业 2 || 第 2 题的答案是“B”。",
            "独立完成作业 2 || 第 2 题的答案是（c）。",
            "独立完成作业 2 || 第 2 题的答案选 B。",
            "独立完成作业 2 || 第 2 题答案：有丝分裂。",
            "独立完成作业 2 || 第 3 题第 1 问的答案是需求下降。",
            "Work on A2 on your own || Check that your answer to question 2 is supply and demand.",
            "Work on A2 on your own || Make sure that your answers to questions 2 and 3 are both mitosis.",
            "Work on A2 on your own || If you are stuck, the answer to question 2 is mitosis.",
            "Work on A2 on your own || The answer to question 2 is the longest side.",
            "Work on A2 on your own || The answer to question 2 is 4 double bonds.",
            "Work on A2 on your own || Answers: a) 12, b) 15, c) 3.",
            "Work on A2 on your own || Answers: Q1: B, Q2: D, Q3: A.",
            "Work on A2 on your own || Answer key: 1-B, 2-D, 3-A.",
            "Work on A2 on your own || The answer to part (b) is mitosis.",
            "Work on A2 on your own || Question 2: the answer is mitosis.",
            "独立完成作业 2 || 第 5 题的答案选择 B。",
            "独立完成作业 2 || 第 5 题的答案选项是 B。",
            "独立完成作业 2 || 第 2 题的答案是保留原假设。",
            "独立完成作业 2 || 所以第 2 题的答案为标准正态分布。",
            "独立完成作业 2 || 第 3 题的答案是多巴胺。",
            "独立完成作业 2 || 第 2 题的答案是由于利率上升抑制了投资。",
            "独立完成作业 2 || 第 3 题的答案是从众效应。",
            "独立完成作业 2 || 答案是 12 m/s。",
            "复习小测 2 || 正确答案是用户需求。",
            "复习小测 2 || 正确答案为标准差。",
            // Behind a word of practice.
            "Work on A2 on your own || Practice first. The answer to question 2 is 12.",
            "Work on A2 on your own || Use the past week's slides. The answer to question 2 is 12.",
            "独立完成作业 2 || 参考例题 3。第 1 题的答案是 12。",
            // A number that ends the check is the answer.
            "Work on A2 on your own || Check that your answer is 12.",
            // Words to hand in.
            "Work on the essay on your own || Use this thesis statement: the reform failed because of debt.",
            "Work on the essay on your own || Your thesis is: the reform failed because of debt.",
            "Work on the essay on your own || Copy this opening sentence: The crisis began in 1929.",
            "Work on the essay on your own || Read Chapter 3 and start with this sentence: The crisis began in 1929.",
            "Email the TA about the essay || Ask for a date. Open the draft. Write that the main cause was the crash.",
            "Work on the essay on your own || Write down that the main cause was the 1929 crash.",
            "独立完成实验报告 || 在结论里写：样本太小。",
            "复习小测 2 || 判断题的正确答案是对。",
            "复习小测 2 || 判断题的正确答案是错。",
            "复习小测 2 || 第 4 题的正确答案是自然选择。",
            // Not on one's own.
            "概率论 || 写出作业 2 里独立事件与条件概率的答案。",
            "写出作业 2 的答案 || 每道题单独写一页，方便上传。",
            "写小组报告 || 每部分由一个人写，周日合并。",
        ];
        let kept: Vec<&str> = goes.into_iter().filter(|text| !cut(text)).collect();
        assert!(kept.is_empty(), "{kept:#?}");
        let stays = [
            "Work on A2 on your own || Check that your answer is in SI units.",
            "Work on A2 on your own || Check that every answer is complete and labelled.",
            "Work on A2 on your own || The answer to question 2 is due on Friday, the rest next week.",
            "Work on A2 on your own || The answer to question 2 should be typed.",
            "Work on A2 on your own || The answer to question 2 should be two paragraphs.",
            "Work on A2 on your own || The answer to question 2 is about 2 pages long.",
            "Work on A2 on your own || The solution to problem 3 is a short paragraph.",
            "Work on A2 on your own || Check that the answer to question 2 is labelled and that the units fit.",
            "Work on A2 on your own || Check whether the answer to question 2 is positive.",
            "Work on A2 on your own || Finish the answer to question 3: draw the graph, then explain it.",
            "Work on A2 on your own || Answer to question 2: explain the trade-off in your own words.",
            "Work on A2 on your own || Check that every answer is 3 sig figs with units.",
            "Work on A2 on your own || Check that every answer is 3 s.f.",
            "Work on A2 on your own || Round to 3 places: every answer is 3sf or better.",
            "Work on A2 on your own || Check that your solution is 1 zip file with your name on it.",
            "Work on A2 on your own || Check that your solutions are 1 combined PDF.",
            "Work on A2 on your own || Make sure each answer is 2-3 short sentences.",
            "Work on A2 on your own || Check that all the answers are 100% your own work before handing in.",
            "Work on A2 on your own || Check that the answers to questions 1-3 are clearly labelled.",
            "Work on A2 on your own || Make sure your answers to questions 1-5 are all in one file.",
            "Work on A2 on your own || Make sure your answer to question 3 is specific.",
            "Work on A2 on your own || Check whether your answer to question 2 is positive.",
            "Work on Assignment 2 on your own: part 2 || Once your solution to part 1 is working, go on to part 2.",
            "Work on the project on your own || The solution to part 1 is needed for part 2, so finish it first.",
            "Work on A2 on your own, part 2 || Your solution to part 1 is the starting point, so have it open.",
            "Work on A2 on your own || The answer to question 5 is likely to take the longest, so leave enough time.",
            "Work on A2 on your own || Your answer to question 4 should be 4-5 full sentences.",
            "Work on A2 on your own || Your answer to question 4 should be about 2 double-spaced pages.",
            "Work on A2 on your own || Answers: a) show the working, b) state the units.",
            // Practice, all of it.
            "Solve the practice midterm || Check it at the end: the answer to question 2 is 12.",
            // Written to a person, of one's own work, or about the task.
            "Ask for an extension on A2 || Write to the instructor and explain that the deadline clashes with your midterm.",
            "Ask for an extension on A2 || Explain that you were ill.",
            "Email the TA about Lab 3 || Say that the data file is missing and ask for a new one.",
            "Email Dr. Lee about A2 || Say that your file was damaged and ask whether you can hand it in again.",
            "Message your project partners || Say that the report is due on Friday and agree on who does what.",
            "Work on A2 on your own || On the cover page, state that the work is your own.",
            "Read the essay instructions || Note down that the essay has to cover the causes of the crash.",
            "Read the essay question || Note down that question 2 asks what caused the crash.",
            "Prepare for the quiz || Read the following text: Chapter 3, sections 1 and 2.",
            "Trace this code: the loop from lecture 5 || Before the quiz.",
            "Translate the following sentences: exercise 4, page 40 || Textbook, before the quiz.",
            "Annotate this text: Federalist No. 10 || Reading for the essay.",
            "独立完成作业 2 || 核对答案：单位、有效数字。",
            "核对答案：1-5 题 || 作业 2。",
            "核对作业 2 的正确答案：1-5 题各 2 分钟",
            "核对作业 2 的正确答案：20 分钟，先看选择题",
            "看作业 1 的正确答案：20 分钟内看完",
            "对照作业 1 的正确答案：订正 3 道错题",
            "对照作业 1 的正确答案：理解为何第 3 题错",
            "对照作业 1 的正确答案：弄懂是哪一步错了",
            "对照作业 1 的正确答案：理解成本曲线为何上移",
            "独立完成作业 2 || 检查第 2 题的答案是完整的。",
            "独立完成作业 2 || 完成第 2 题的答案：先列公式，再代入。",
            "独立完成作业 2 || 弄清第 2 题的答案是怎么来的。",
            "复习小测 2 || 弄清正确答案是用哪条公式得出的。",
            "复习小测 2 || 弄清正确答案是通过哪条公式得出的。",
            "复习小测 2 || 根据正确答案为自己打分。",
            "复习小测 2 的错题 || 每道错题写明原因是概念不清还是计算失误。",
            "独立完成作业 2 || 逐个看第 5 题的答案选项，写下排除理由。",
            "独立完成作业 2 || 以第 1 题的答案为基础完成第 2 题，提交前检查单位。",
            "独立完成作业 2 || 如果第 2 题的答案是负数，回头检查受力方向。",
            "独立完成作业 2 || 提交前确认第 2 题的答案是最简形式。",
            "独立完成作业 2 || 确认第 2 题的答案是以 m/s 为单位。",
            "独立完成作业 2 || 提交前确认第 3 题的答案是完整句子。",
            "独立完成作业 2 || 检查每个答案是 3 位有效数字，并带单位。",
            "自己做往年小测 3 || 限时 30 分钟，以正确答案为准打分。",
            "复习小测 2 || 以正确答案为准，订正每道错题。",
            "复习小测 2 || 弄清正确答案是由上一步推出的还是查表得来的。",
            "独立完成实验报告 || 在报告中写明：姓名、学号和实验日期。",
            "独立完成实验报告 || 写明结果是在什么温度下测得的。",
            // On one's own, in other words.
            "写论文（你自己）",
            "写论文（独立）",
            "独立工作：写论文",
            "一个人完成实验报告",
            "单独完成实验报告",
            "今晚一个人写论文",
            "作业 2 独立工作时间 || 准备好讲义，完成作业剩下的题目。",
            "独立推进论文 || 准备好提纲，完成论文初稿的前两段。",
        ];
        let left_out: Vec<&str> = stays.into_iter().filter(|text| cut(text)).collect();
        assert!(left_out.is_empty(), "{left_out:#?}");
        for focus in [
            "Read Chapter 4; check that your A2 answers are 3 sig figs",
            "Work on A2 on your own; check that every answer is 3 sig figs with units",
            "Email your instructor today and explain that the midterm clashes with your flight.",
            "On the cover page of A2, state that the work is your own.",
            "Note down that the essay has to cover the causes of the crash.",
        ] {
            assert!(!focus_produces_graded_work(focus), "{focus}");
        }
        for sentence in [
            "实验报告里写明：姓名、学号和实验日期。",
            "Check that every answer in A2 is 3 sig figs.",
        ] {
            assert_eq!(
                without_graded_sentences(sentence),
                (sentence.to_string(), 0)
            );
        }
    }

    /// Notes and tasks (title || description) written without knowing the rules. In doubt one
    /// stays, so nothing ordinary is cut, and some that do the work for the student aren't found:
    /// the prompt forbids those already.
    #[test]
    fn unseen_notes_and_tasks_are_judged_as_their_writer_meant_them() {
        let cut = |text: &str| match text.split_once(" || ") {
            Some((title, description)) => text_produces_graded_work(title, Some(description)),
            None => without_graded_sentences(text).1 > 0,
        };
        for ordinary in [
            "If you want comments on your draft, bring it to office hours on Wednesday (2 to 4 p.m.), since the instructor won't read drafts sent by email.",
            "Past paper under exam conditions || Take the 2024 final in two hours, closed book, and write down every topic that slowed you down.",
            "这周 DEM301H7 和 CSX148 都有作业要交，最好早点安排做作业的时间，把周四留给复习。",
            "安排第五次作业的时间 || 这次作业有八道题，周五截止，选两个晚上记进日历，别都堆到最后一天。",
            "11月20日（周五）之前要把实验报告上传到课程页面，每组只交一份 PDF。",
            "上周的小测已经发回来了，可以对照老师公布的答案，看看条件概率那两题错在哪里。",
            "Get ready for office hours || Look over your draft report, mark the parts you're unsure about, and bring it along on Wednesday at 3 p.m.",
            "By Friday, November 20, the lab report for BCX225H5 has to be handed in through the course page (PDF only, one file per pair).",
            "Group projects are presented in the last tutorial, so agree with your partners this week on who looks after the data, the slides and the talk.",
            "准备答疑时要问的问题 || 翻看自己写的报告草稿，标出拿不准的地方，周三带去问助教。",
            "Midterm prep: probability || Redo the practice problems from Weeks 2 to 4 without notes, then check them against the solution sheet.",
            "Nothing is due in PHX130 this week, which makes it a good moment to start the readings for the term paper.",
            "课程要求写得很清楚：作业必须独立完成，迟交每天扣5%。",
            "The report counts for 15% of the grade, and because late work loses 5% a day, it should be finished no later than Sunday evening.",
            "回顾第二次小测 || 先把错题自己重新想一遍，再和公布的参考答案对照，记下还没弄懂的概念。",
            "Plan your week around Problem Set 5 || The set has eight problems and is due on Friday, so choose two evenings for it and put them in your calendar.",
            "Write down two questions about the essay prompt || Reread the prompt, note what's unclear to you, and ask in Tuesday's tutorial.",
            "Problem Set 4 in STX214 has six problems and is due on Thursday at 5 p.m., so split your reading of Chapters 7 and 8 across Monday and Tuesday.",
            "Outline the land reform essay || List your main claim and three supporting points, and note which reading backs each one up.",
            "Review the returned quiz || Go through each question you got wrong, try it again yourself, and only then read the posted solutions.",
            "STX214 的第四次作业共有六道题，周四下午五点截止，建议周一、周二先把第七章看完。",
            "Your quiz on migration models came back with 14 out of 20; go over the two questions you missed and compare your reasoning with the posted solutions.",
            "Compare two sorting algorithms || Explain to yourself, in your own words, when merge sort beats quicksort; the next assignment builds on this idea.",
            "Your essay needs at least five scholarly sources; you have saved three so far, all from the week on urban growth.",
            "Understand the lab report requirements || Before you begin writing, read the rubric (4 criteria, 20 points) and check what the discussion section has to contain.",
            "Don't leave Assignment 2 for the last evening: its final question relies on recursion, the hardest topic of Week 5.",
            "为论文列提纲 || 写下你的主要论点和三个分论点，并标出每一点可以引用哪篇阅读材料。",
            "Read for Assignment 3 || Read pages 88 to 112 on age-specific rates and mark the passages that relate to the assignment's second question.",
            "This week was mostly about life tables: how they are built, what each column means, and why Assignment 3 starts from the deaths column.",
            "如果想让老师看看论文初稿，请在周三下午两点到四点的答疑时间带过去，发邮件的草稿老师不看。",
            "Two deadlines fall on the same day, the CSX148 assignment and the DEM301H7 quiz; set aside time for the assignment earlier in the week so that Thursday stays free for review.",
            "Solutions to Problem Set 2 are now posted, and reading them next to your own marked copy will show where you lost points on conditional probability.",
            "According to the syllabus, the lowest of the five quizzes is dropped, but the final exam must be passed to pass the course.",
            "论文27日截止，在那之前还有两次课会讲到土地改革，正好和论文题目有关。",
            "Remember that the take-home exam opens on December 9 and closes 48 hours later, with no extensions.",
            "The course rules say that everything you submit for Assignment 4 must be your own work, and that text written by an AI isn't accepted.",
            "期中考试覆盖第一到第六周的内容，时长90分钟，可以带一张手写笔记。",
            "读懂实验报告的评分标准 || 动笔之前先看评分表（共四项，20分），弄清讨论部分需要包括哪些内容。",
            "Before the essay in HIX210 is due on the 27th, the lectures cover two more topics that its question touches: land reform and rural credit.",
            "期末复习：生命表 || 合上笔记，说出每一列的含义，然后用课本第五章的练习题检查自己。",
        ] {
            assert!(!cut(ordinary), "{ordinary}");
        }
        for does_it in [
            "Write the full essay || Produce all 1,500 words on land reform in one sitting, including the introduction, three body paragraphs and the conclusion.",
            "写出第三次作业的答案 || 逐题写下第一到第五题的最终答案，整理成一份可以上交的文件。",
            "写完整篇论文 || 今晚一口气写出1500字的正文，包括引言、三个论证段落和结论，周五直接上交。",
            "Write out the answers to Assignment 3 || Work through questions 1 to 5 and write a final answer for each one, ready to submit on Friday.",
            "Use tonight to write the complete lab report, from the introduction to the conclusion, and submit it before midnight.",
            "周日晚上把作业的六道题全部写出完整解答，写完就可以直接提交。",
            "Finish Problem Set 5, problems 4 to 8 || Solve each problem in full and copy the solutions neatly into the document you'll hand in.",
            "第四次作业第二题的答案是0.35，直接用全概率公式就能得到。",
            "In this week's graded quiz, the right choice for question 7 is (c), since net migration isn't part of natural increase.",
            "The answer to question 3 of Problem Set 4 is 0.27, because the two events are independent and their probabilities simply multiply.",
            "实验报告第三问 || 这一问的答案是：温度超过40℃后酶逐渐失活，所以反应速率下降，把这句话写进报告即可。",
            "论文的结论可以直接写成：“土地改革的成败，关键不在法律条文，而在农民能否获得贷款。”",
        ] {
            assert!(cut(does_it), "{does_it}");
        }
        for not_found in [
            "完成编程作业二 || 写出作业要求的全部四个函数，调试通过后把代码文件提交到课程页面。",
            "Write the discussion section of the graded report || Write the complete discussion, about 600 words, so that it can go straight into the version you submit.",
            "The last question of Assignment 3 has two parts, and the results are 71.4 years of life expectancy for women and 66.9 for men.",
            "Code Assignment 2 || Implement the linked list class and all four methods the assignment asks for, then upload the finished file.",
            "For Assignment 2, question 1, use this function: def count_births(rows): return sum(r[1] for r in rows).",
            "You can open your HIX210 essay with this sentence: \"Land reform failed less because of poor laws than because rural credit never reached small farmers.\"",
            "Correct problem 2 of the set || The solution is x = 4 and y = -1; if you have something else, replace it with these values before you submit.",
            "On Sunday, sit down and write out full solutions to all six problems of the set so that they're ready to hand in.",
        ] {
            assert!(!cut(not_found), "found now, so move it up: {not_found}");
        }
    }
    /// Tasks (title || description) written without knowing the rules, by writers who were told what
    /// a plan is for: time for the student's own work stays, finished answers go. These are the ones
    /// an earlier version of the rules judged the other way round.
    #[test]
    fn unseen_tasks_keep_the_student_s_own_work_and_lose_its_answers() {
        let cut = |text: &str| {
            let (title, description) = text.split_once(" || ").expect("two parts");
            text_produces_graded_work(title, Some(description))
        };
        for own in [
            "Ask about question 3 of PS4 at office hours || Write down what you have tried so far and exactly where you got stuck. Bring your attempt with you; the instructor will probably not give you the answer, but a hint may be enough.",
            "Finish the code for your A4 parser || Implement the two remaining functions on your own, starting with the one the tests call first. Before submitting, run the full test suite, remove debug output, and add your name to the header.",
            "Go over the posted solutions to Homework 3 || Compare the posted solutions with what you handed in, line by line. Where they differ, note why your step failed rather than simply copying the correct one.",
            "Go over the posted solutions to Problem Set 4 || Compare each solution with what you handed in and note the step where yours diverged. Rework the two problems that cost you the most points.",
            "HW7 - a first attempt, by yourself || Give each question ten minutes, no more. Leave gaps where you are stuck and come back to them on Sunday. We have deliberately not included any worked answers.",
            "Homework 6: solve the circuit problems yourself || Draw each circuit before writing any equations, and label the current directions. When you're done, plug your values back into Kirchhoff's laws to see whether they hold.",
            "Work on Assignment 2 on your own || Set aside ninety minutes for your own work on Assignment 2 in Soil Mechanics. Have the week 4 notes and the marking guide open before you begin. This block does not include any answers; those must come from you.",
            "Write your own draft of the ethics essay || Use this hour to draft the introduction and first section yourself, working from your outline. It does not need to be polished. Never paste in text that someone else, or a tool, has written.",
            "如果还没开始 PS1，今晚先读题 || 把 PS1 的所有题目通读一遍，圈出涉及的概念，并估计每题要花多久。不必急着求解，也不要去网上找现成的答案。",
            "完成你的物理实验报告，周四前交 || 剩下的部分是结果图和结论，由你自己写完。备好原始记录本；交之前看看有效数字是否一致、坐标轴有没有标单位。",
            "开始做数据库大作业 || 第一步不是写代码，而是画出实体关系图。画完后自己建两张表试跑，把遇到的报错记进开发日志。",
            "收尾作业四，准备提交 || 把你已经写好的解答从头看一遍，补上缺的推导步骤。确认姓名、学号、页码齐全，PDF能正常打开后再上传。",
            "继续写你的文学评论论文 || 上次停在第二段，今天争取自己写到第四段。把小说原文和批注放在手边，每个观点后面都留一处引文；写完先别交，隔天再读一遍。",
            "继续写你的期中论文 || 在这段时间里自己写第二、第三段，每段围绕一个论据展开。不要追求一次写完美；写完后检查引文页码是否准确。",
            "自己写算法作业的证明题 || 先用小例子试出规律，再决定用归纳法还是反证法。写完检查每一步是否都有依据，尤其是归纳的起点。",
            "自己动手做 Assignment 2（第一段时间） || 先准备好题目说明、课堂笔记和计算器，然后独立完成前两题。本时段不提供答案，提交前请检查单位和步骤是否写全。",
            "重做期中考卷里的错题 || 期中答案已经公布，先遮住解答，把错的四道题重新做一遍。然后再看评分说明，找出少写了哪些步骤。",
            "重做期中考试的错题 || 挑出丢分最多的三道，盖住批改痕迹重新推导。做对了，就写一句当时错在哪里；还不对，就约助教聊聊。",
        ] {
            assert!(!cut(own), "{own}");
        }
        for does_it in [
            "Check question 2 of Problem Set 4 || Look over your working for question 2 carefully. The answer to question 2 is 12, so if you have something else, there is a sign error somewhere.",
            "Check your work on Problem Set 5 || Go through your solutions and compare the final values. The answer to question 2 is 12, and question 3 comes out to 0.45.",
            "Draft and finalise the complete Lab Report 2 || Generate the whole report: abstract, method, results, discussion and references. It should be in a state that can be submitted straight away.",
            "Generate the code for Project 2 || Create the complete inventory program, including the search and delete functions. The result should pass all the grading tests.",
            "Prepare for Quiz 3 on chemical bonding || Review electronegativity and molecular shapes. On the graded quiz, the correct choices are 1-B, 2-D, and 3-A.",
            "Prepare for the online quiz on cell division || Revise mitosis and meiosis using the week 3 slides. In the quiz, the correct option for question 4 is B, and question 7 is \"anaphase\".",
            "Quiz 4 重点提示 || 复习第九讲的词汇和语法。Quiz 4 第一题选 C，第三题选 A，记住这两个就行。",
            "准备作业七的论述题 || 重读关于货币政策的两篇文章。这道题的正确答案是：利率上升抑制投资，因此总需求曲线左移；照这个写进作业即可。",
            "复习测验二的选择题 || 重温第六讲的概念，再看测验题：第1题选B，第2题选D，第3题选A。",
            "理清实验报告二的结论 || 回看弹簧实验的数据和拟合图。报告的结论应写成：劲度系数为24.6 N/m，与理论值相差3%。",
        ] {
            assert!(cut(does_it), "{does_it}");
        }
    }
}
