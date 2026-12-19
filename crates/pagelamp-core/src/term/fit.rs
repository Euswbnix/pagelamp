//! Week 1 from the professor's week-numbered materials (docs/design/v0.3-course-calendar.md
//! §6.5): how "the notes the professor publishes" enter without a model.
//!
//! 1. Observations: materials with a `week_hint` published on or before today, and modules
//!    with a `week_hint` unlocked on or before today.
//! 2. The posting day is the course-local date; a post on Friday from 18:00, on Saturday or on
//!    Sunday counts for the next Monday (a Sunday-evening post is next week's material).
//! 3. Bulk days are dropped: a day with more than `MAX_WEEKS_PER_DAY` distinct weeks.
//! 4. One observation per day: that day's largest week ("posted up to week N by this day").
//! 5. One observation per week: a week's observations are split into clusters by gaps of more
//!    than `CLUSTER_GAP_DAYS`, and the earliest observation of the latest cluster is kept, so
//!    a late solutions file or an edited handout doesn't move the week, while a January
//!    renumbering (a new cluster) does.
//! 6. Each kept observation proposes `monday_of(day) − 7 × (week − 1)` as week 1's Monday.
//! 7. Only the latest `FIT_WEEKS` observations count; the result is their median. Candidates
//!    more than `MAX_SPREAD_DAYS` from it, or outside the outer frame, are dropped.
//! 8. Confidence: 3 weeks with a median absolute deviation ≤ 7 days → Medium; 2 weeks, or a
//!    deviation ≤ 14 days → Low; otherwise no fit.
//!
//! Known bias: a professor who posts next week's slides early makes the fit a week early.
//!
//! Breaks aren't known here. Where the fit is compared with a term that has some,
//! `week_one_in_term` counts the weeks the way that term does.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Timelike, Weekday};
use regex::Regex;

use super::phase::{materials_week_on, teaching_week_on, unnumbered_break};
use super::resolve::MAX_YEAR_TERM_DAYS;
use super::{DateSpan, TermResolution};
use crate::dates::{Tz, add_days, course_datetime, days_between, monday_of, week_one_monday};
use crate::model::{Confidence, Material, Module};
use crate::timeline::{normalize_name, parse_week_hint};

/// More distinct weeks than this on one posting day means a bulk upload.
pub(crate) const MAX_WEEKS_PER_DAY: usize = 4;
/// A week's observations further apart than this start a new cluster.
const CLUSTER_GAP_DAYS: i64 = 56;
/// How many of the latest weeks the fit uses.
const FIT_WEEKS: usize = 3;
/// Candidates further than this from the median are dropped.
const MAX_SPREAD_DAYS: i64 = 10;
/// From 18:00 on a Friday a post counts for the next Monday.
const FRIDAY_EVENING_HOUR: u32 = 18;

/// "Posted up to week `week` by `day`": one per posting day, after dropping bulk days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Observation {
    pub day: NaiveDate,
    pub week: u32,
    /// How many days before `day`, a Monday, it was posted: on the Friday evening or weekend (0:
    /// on the day itself).
    pub early: i64,
}

/// The fitted week 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fit {
    pub monday: NaiveDate,
    /// How many weeks' candidates agree (2 or 3).
    pub weeks: usize,
    pub confidence: Confidence,
}

/// Steps 1–4: one observation per posting day, bulk days dropped, sorted by day.
pub(crate) fn observations(
    modules: &[Module],
    materials: &[Material],
    tz: Option<Tz>,
    today: NaiveDate,
) -> Vec<Observation> {
    let dated = materials
        .iter()
        .filter_map(|m| Some((m.published_at?, m.week_hint?)))
        .chain(
            modules
                .iter()
                .filter_map(|m| Some((m.unlock_at?, m.week_hint?))),
        );
    let mut by_day: BTreeMap<NaiveDate, BTreeMap<u32, i64>> = BTreeMap::new();
    for (instant, week) in dated {
        let local = course_datetime(instant, tz);
        if local.date() > today {
            continue;
        }
        let day = posting_day(local);
        let early = days_between(local.date(), day);
        let weeks = by_day.entry(day).or_default();
        let latest = weeks.entry(week).or_insert(early);
        *latest = early.min(*latest);
    }
    by_day
        .into_iter()
        .filter(|(_, weeks)| weeks.len() <= MAX_WEEKS_PER_DAY)
        .filter_map(|(day, weeks)| {
            let (week, early) = weeks.last_key_value()?;
            Some(Observation {
                day,
                week: *week,
                early: *early,
            })
        })
        .collect()
}

/// Step 2: Friday evening and the weekend count for the next Monday. (Also the day a module
/// unlock counts for when another course of the session borrows its week 1: one rule.)
pub(crate) fn posting_day(local: chrono::NaiveDateTime) -> NaiveDate {
    let date = local.date();
    match date.weekday() {
        Weekday::Fri if local.hour() >= FRIDAY_EVENING_HOUR => add_days(date, 3),
        Weekday::Sat => add_days(date, 2),
        Weekday::Sun => add_days(date, 1),
        _ => date,
    }
}

/// Steps 5–8. `frame` bounds plausible week-1 Mondays (the outer frame, or today ± 240 days).
pub(crate) fn fit(observations: &[Observation], frame: DateSpan) -> Option<Fit> {
    let kept = one_per_week(observations);
    // Latest weeks first.
    let mut latest: Vec<(NaiveDate, NaiveDate)> =
        kept.iter().map(|o| (o.day, implied_week_one(*o))).collect();
    latest.sort_by_key(|(day, _)| std::cmp::Reverse(*day));
    latest.truncate(FIT_WEEKS);
    let first = median(&latest)?;
    let close: Vec<(NaiveDate, NaiveDate)> = latest
        .into_iter()
        .filter(|(_, monday)| days_between(first, *monday).abs() <= MAX_SPREAD_DAYS)
        .filter(|(_, monday)| frame.contains(*monday))
        .collect();
    let monday = median(&close)?;
    let mut deviations: Vec<i64> = close
        .iter()
        .map(|(_, m)| days_between(monday, *m).abs())
        .collect();
    deviations.sort_unstable();
    let deviation = deviations[deviations.len() / 2];
    let confidence = match close.len() {
        n if n >= FIT_WEEKS && deviation <= 7 => Confidence::Medium,
        n if n >= 2 && (n == 2 || deviation <= 14) => Confidence::Low,
        _ => return None,
    };
    Some(Fit {
        monday,
        weeks: close.len(),
        confidence,
    })
}

/// Week 1 by the fit, to compare it with the one of `term`; `fitted` is the plain fit's Monday.
/// `None` when the materials say nothing about the term's week 1.
///
/// `fit` takes every calendar week for a teaching week. Once a break that isn't numbered has
/// passed, it puts week 1 that much later, though the term's dates are right. So before it counts
/// as disagreeing, each posting day moves back by the breaks before it; days outside the term's
/// teaching weeks are left out.
///
/// Only the posts that say something about week 1 count then: not those of a full-year course's
/// second half (its numbers may go on, start a week behind or at 1 again), and not those from
/// `open_from` on (`follow_numbering`). `certain`: week 1 is the school's own, so a post of a
/// Thursday or Friday that names the next week is next week's material, not a week 1 a week
/// earlier.
pub(crate) fn week_one_in_term(
    fitted: NaiveDate,
    observations: &[Observation],
    term: &TermResolution,
    open_from: Option<NaiveDate>,
    certain: bool,
) -> Option<NaiveDate> {
    let Some(week_one) = term.week_one_monday else {
        return Some(fitted);
    };
    if days_between(week_one, fitted).abs() < 7 {
        return Some(fitted);
    }
    let second_half = term
        .teaching
        .get(1)
        .map(|segment| week_one_monday(segment.first_class));
    let until = match (second_half, open_from) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let counts = |o: &&Observation| until.is_none_or(|until| o.day < until);
    let counted: Vec<Observation> = observations
        .iter()
        .filter(counts)
        .filter_map(|o| {
            let mut week = teaching_week_on(term, o.day)?;
            let late_in_the_week = matches!(o.day.weekday(), Weekday::Thu | Weekday::Fri);
            if certain && late_in_the_week && o.week == week + 1 {
                week = o.week;
            }
            let monday = add_days(week_one, 7 * (i64::from(week) - 1));
            Some(Observation {
                day: add_days(o.day, -days_between(monday, monday_of(o.day))),
                ..*o
            })
        })
        .collect();
    let frame = DateSpan {
        start: add_days(week_one, -MAX_YEAR_TERM_DAYS),
        end: add_days(week_one, MAX_YEAR_TERM_DAYS),
    };
    match fit(&counted, frame) {
        Some(fit) => Some(fit.monday),
        None if observations.iter().all(|o| counts(&o)) => Some(fitted),
        None => None,
    }
}

/// A week some material or module names, the day it was posted (`None`: it has no date) and the
/// day that counts for (`posting_day`). Bulk uploads count here: they don't tell the week, but
/// that the week exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub date: Option<NaiveDate>,
    pub day: Option<NaiveDate>,
    pub week: u32,
}

/// "Week 8: Reading Week" names a week without classes.
static NO_CLASSES: LazyLock<Regex> = LazyLock::new(|| {
    // ("Reading Week 3" is the reading of week 3, "Reading Week 26-30 October" the break.)
    Regex::new(
        r"(?ix)
        (?-u:\b)(reading|study)\s+week(?-u:\b)\s*
          ( $ | [^\s\d] | \d{4}
          | \d{1,2}(st|nd|rd|th)?(\s*([-–—]|to)\s*\d{1,2}(st|nd|rd|th)?)?\s*
            (of\s+)?(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)
          | (1[4-9]|2\d|3[01])\s*([-–—]|to)\s*\d{1,2}(?-u:\b)
          | \d{1,2}/(1[3-9]|2\d|3[01])(?-u:\b) | (1[3-9]|2\d|3[01])/\d{1,2}(?-u:\b) )
        | (?-u:\b)(reading|study|fall|winter|spring|mid-?term)\s+break(?-u:\b)
        | (?-u:\b)no\s+(class|lecture)
        | 阅读周 | 閱讀週 | 停课 | 停課 | 放假",
    )
    .expect("valid regex")
});

/// Every week a material posted by `today`, or a module (locked ones too), names as a week with
/// classes. The module or folder of a file says whether its week has classes, unless the file's
/// own name is another week's.
pub(crate) fn named_weeks(
    modules: &[Module],
    materials: &[Material],
    tz: Option<Tz>,
    today: NaiveDate,
) -> Vec<Named> {
    let module_names: HashMap<&str, &str> = modules
        .iter()
        .map(|m| (m.id.as_str(), m.name.as_str()))
        .collect();
    let no_classes = |name: &str| NO_CLASSES.is_match(&normalize_name(name));
    let without_classes = |m: &Material| {
        if no_classes(&m.title) {
            return true;
        }
        // The nearest folder that names a week (a folder source), else the module.
        let folder = m.local_path.as_deref().and_then(|path| {
            let folders = path.rsplit(['/', '\\']).skip(1);
            folders.into_iter().find(|f| parse_week_hint(f).is_some())
        });
        let module = || {
            let id = m.module_id.as_deref()?;
            module_names.get(id).copied()
        };
        let own = parse_week_hint(&m.title);
        folder
            .or_else(module)
            .filter(|name| own.is_none() || own == parse_week_hint(name))
            .is_some_and(no_classes)
    };
    let materials = materials
        .iter()
        .filter(|m| m.week_hint.is_some() && !without_classes(m))
        .filter(|m| {
            m.published_at
                .is_none_or(|at| course_datetime(at, tz).date() <= today)
        })
        .map(|m| (m.week_hint, m.published_at));
    let modules = modules
        .iter()
        .filter(|m| !no_classes(&m.name))
        .map(|m| (m.week_hint, m.unlock_at));
    materials
        .chain(modules)
        .filter_map(|(week, at)| {
            let local = at.map(|at| course_datetime(at, tz));
            Some(Named {
                date: local.map(|local| local.date()),
                day: local.map(posting_day),
                week: week?,
            })
        })
        .collect()
}

/// What the professor's own numbers changed in a term's count (`follow_numbering`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Numbering {
    /// A break got a number of its own.
    pub break_numbered: bool,
    /// The second half starts at this number, and not with the one after the first half's last.
    pub second_half_from: Option<u32>,
    /// The course's own start lies later in the term, and the professor's numbers give its first
    /// week this one, not 1 (`follow_from_own_start`).
    pub first_week: Option<u32>,
    /// That week has the term's number, but the posts since then name the week before: posted a
    /// week late, or numbered one behind. (So no line says that the materials call it that.)
    pub one_behind: bool,
    /// After the latest break, or in the second half, the materials don't settle the count: too
    /// few agree with it, or some agree on another one. The week shown is never High.
    pub open: bool,
    /// From this day on the posts say how the professor numbers, not when week 1 was.
    pub open_from: Option<NaiveDate>,
}

/// The weeks from a place where the professor may number differently than the term counts (after
/// an unnumbered break, the start of the second half) to the next such place.
#[derive(Clone, Debug, Default)]
struct Stretch {
    from: NaiveDate,
    /// The second half of a full-year course starts here.
    second_half: bool,
    /// The unnumbered breaks right before it, by their index, and the Mondays of their weeks.
    breaks: Vec<usize>,
    break_weeks: Vec<NaiveDate>,
    /// The number `term` gives its first week.
    number: i64,
}

/// The second half of a full-year course.
#[derive(Clone, Copy, Debug)]
struct SecondHalf {
    monday: NaiveDate,
    /// What is posted from this day on is for it. (The two weeks after the first half's last
    /// class still bring the first half's last slides.)
    posts_from: NaiveDate,
    /// The number `term` gives its first week: the first half's go on.
    count: i64,
}

impl SecondHalf {
    fn of(term: &TermResolution) -> Option<SecondHalf> {
        let [first, half, ..] = &term.teaching[..] else {
            return None;
        };
        let monday = week_one_monday(half.first_class);
        Some(SecondHalf {
            monday,
            posts_from: first
                .last_class
                .map_or(monday, |last| add_days(last, FALL_SLIDES_DAYS + 1))
                .min(monday),
            count: i64::from(half.first_week_number),
        })
    }
}

/// How long after the first half's last class its slides may still come.
const FALL_SLIDES_DAYS: i64 = 14;
/// A post this many weeks ahead of the count is a preview ("Week 12 presentations: sign up"),
/// and says nothing about where the course is.
const PREVIEW_WEEKS: i64 = 3;
/// Posts that agree with the count before it is sure, and with a count they themselves moved.
const AGREEING: usize = 2;
const AGREEING_MOVED: usize = 3;

/// The posts from `from` to `until` that name a week no earlier one had reached (`reached`, kept
/// up to date), each with its offset: the week it names, minus the week the term counts for its
/// day. Solutions, corrected handouts and files uploaded again name an older week. Previews are
/// left out, `shift` being the professor's numbers minus the count.
fn new_weeks(
    counted: &[(Observation, i64)],
    from: NaiveDate,
    until: Option<NaiveDate>,
    shift: i64,
    reached: &mut Option<u32>,
) -> Vec<(Observation, i64)> {
    let mut posts = Vec::new();
    for (o, week) in counted {
        let offset = i64::from(o.week) - week;
        if o.day < from
            || until.is_some_and(|until| o.day >= until)
            || offset - shift > PREVIEW_WEEKS
            || reached.is_some_and(|reached| o.week <= reached)
        {
            continue;
        }
        *reached = Some(o.week);
        posts.push((*o, offset));
    }
    posts
}

fn offsets_of(posts: &[(Observation, i64)]) -> Vec<i64> {
    posts.iter().map(|(_, offset)| *offset).collect()
}

/// The days of the week of the posts that stand `at` weeks from the count, from Monday (0) on, the
/// weekend before as -1 and -2. (One that came late, for the week before, doesn't make Monday one
/// of their days.)
fn weekdays_of(posts: &[(Observation, i64)], at: i64) -> Vec<i64> {
    let there = posts.iter().filter(|(_, offset)| *offset == at);
    there
        .map(|(o, _)| i64::from(o.day.weekday().num_days_from_monday()) - o.early)
        .collect()
}

/// Whether the posts come later in the week than those `before` (slides of Wednesday that now come
/// on a Thursday may be next week's), or earlier (on a Monday: last week's): every one of them, or
/// on the whole two days or more.
fn days_changed(before: &[i64], after: &[i64]) -> Ordering {
    let sorted = |days: &[i64]| {
        let mut days = days.to_vec();
        days.sort_unstable();
        Some((*days.first()?, *days.get(days.len() / 2)?, *days.last()?))
    };
    let (Some(before), Some(after)) = (sorted(before), sorted(after)) else {
        return Ordering::Equal;
    };
    if after.0 > before.2 || after.1 - before.1 >= 2 {
        Ordering::Greater
    } else if after.2 < before.0 || before.1 - after.1 >= 2 {
        Ordering::Less
    } else {
        Ordering::Equal
    }
}

/// How many posts stand `at` weeks from the count.
fn fitting(offsets: &[i64], at: i64) -> usize {
    offsets.iter().filter(|offset| **offset == at).count()
}

/// Whether the posts settle the count `at` weeks from the term's: enough agree with it, twice as
/// many as on any other one, and the latest two aren't both elsewhere.
fn settled(offsets: &[i64], at: i64, needed: usize) -> bool {
    let agreeing = fitting(offsets, at);
    let others = offsets
        .iter()
        .filter(|offset| **offset != at)
        .map(|offset| fitting(offsets, *offset))
        .max()
        .unwrap_or(0);
    let left = offsets.len() >= 2 && offsets.iter().rev().take(2).all(|offset| *offset != at);
    agreeing >= needed && agreeing >= 2 * others && !left
}

/// Count the weeks of `term` the way the professor does (design §6.7 rule 4). That the school's
/// breaks have no number, and that the second half goes on after the first, is only our guess:
///
/// - After a break: two posts that agree it counted give it its number, unless some material
///   names that number ("Week 8" slides say the reading week wasn't week 8; not those posted in
///   the break for the break's own week).
/// - In the second half the numbers go on from our count, go on from the professor's last one,
///   or start at 1 (`second_half_start`).
/// - How the posts stood to the count before ("a week early") is no difference. Where that isn't
///   known, or they now come on other days of the week, they may just as well be a week early or
///   late: the week is never High then, unless a material of the week in between says which.
/// - Two posts that agree with the count make it sure; three, where they moved it. Until then,
///   where the posts disagree or can be read two ways, and where the materials name no weeks,
///   the week is never High.
///
/// A course whose own dates start later than the term: `follow_from_own_start`.
pub(crate) fn follow_numbering(
    term: &mut TermResolution,
    observations: &[Observation],
    named: &[Named],
    today: NaiveDate,
) -> Numbering {
    let half = SecondHalf::of(term);
    // As the term counts before anything moves.
    let counted: Vec<(Observation, i64)> = observations
        .iter()
        .filter_map(|o| Some((*o, i64::from(teaching_week_on(term, o.day)?))))
        .collect();
    let stretches = stretches(term, today);
    let mut result = Numbering::default();
    // The professor's numbers minus our count: where the posts are now, and what of it the
    // second half's first number takes.
    let mut moved = 0;
    let mut half_moved = 0;
    let mut first_half_moved = 0;
    let mut in_second_half = false;
    let mut start_doubtful = false;
    // The first half's own numbers after its break aren't sure.
    let mut break_doubtful = false;
    // How the posts usually stand to the professor's own numbers (1: a week early).
    let mut habit: Option<i64> = None;
    // The days of the week the last ones came on.
    let mut days: Vec<i64> = Vec::new();
    let mut reached: Option<u32> = None;
    let mut earlier_posts = 0;
    for (index, stretch) in stretches.iter().enumerate() {
        let until = stretches.get(index + 1).map(|next| next.from);
        let (posts, at, needed);
        let mut doubtful;
        if let Some(half) = half.as_ref().filter(|_| stretch.second_half) {
            in_second_half = true;
            let start =
                second_half_start(half, term, until, &counted, named, moved, (habit, &days));
            moved = start.first - half.count;
            half_moved = moved;
            reached = start.reached;
            at = moved + start.usually;
            // The count as it was expected takes two posts; one they chose, three.
            needed = if start.expected {
                AGREEING
            } else {
                AGREEING_MOVED
            };
            // (A count that goes on from the first half's is as sure as that one.)
            doubtful = start.doubtful || break_doubtful && start.first != 1;
            posts = start.posts;
        } else {
            posts = new_weeks(&counted, stretch.from, until, moved, &mut reached);
            let offsets = offsets_of(&posts);
            if stretch.breaks.is_empty() {
                habit = usual(&offsets);
                days = habit.map_or_else(Vec::new, |habit| weekdays_of(&posts, habit));
                earlier_posts += offsets.len();
                continue;
            }
            let usually = habit.unwrap_or(0);
            let changed = |at: i64| days_changed(&days, &weekdays_of(&posts, at));
            // The number the break would take, as the professor counts.
            let number = stretch.number + moved;
            let weeks = i64::try_from(stretch.break_weeks.len()).unwrap_or_default();
            // A "Week 8" file of the break itself says that the break is week 8, where the posts
            // come in the week they name.
            let of_the_break = |n: &Named| {
                let place = n
                    .day
                    .map(monday_of)
                    .and_then(|monday| stretch.break_weeks.iter().position(|week| *week == monday));
                habit.is_some_and(|usually| {
                    place.is_some_and(|place| {
                        i64::from(n.week) - number - i64::try_from(place).unwrap_or_default()
                            == usually
                    })
                })
            };
            let names = |of_the_break_too: bool| {
                named.iter().any(|n| {
                    (number..number + weeks).contains(&i64::from(n.week))
                        && in_half(half.as_ref(), n, in_second_half)
                        && (of_the_break_too || !of_the_break(n))
                })
            };
            let exists = names(false);
            let (plain, with_break) = (usually + moved, usually + moved + weeks);
            let (agree, differ) = (fitting(&offsets, with_break), fitting(&offsets, plain));
            // (On a tie the first two posts after the break decide: later ones may come late.)
            let first_two =
                offsets.len() >= 2 && offsets[..2].iter().all(|offset| *offset == with_break);
            if !exists && agree >= AGREEING && (agree > differ || agree == differ && first_two) {
                for index in &stretch.breaks {
                    term.breaks[*index].numbered = true;
                }
                result.break_numbered = true;
                moved += weeks;
                if !in_second_half {
                    half_moved += weeks;
                    first_half_moved += weeks;
                }
                needed = AGREEING_MOVED;
                doubtful =
                    names(true) || habit.is_none() || changed(with_break) == Ordering::Greater;
            } else {
                needed = AGREEING;
                // Posts that used to come a week early fit here too when they come on time and
                // the break had a number; and so do posts that now come a week late.
                let other = usually > 0 || habit.is_none() || changed(plain) == Ordering::Less;
                doubtful = other && !exists;
            }
            at = usually + moved;
        }
        let offsets = offsets_of(&posts);
        let settled = settled(&offsets, at, needed);
        // How the posts stand before the next break. Where they left the count, the professor
        // counts another way, or they now come a week early or late all the time.
        let left = !settled && offsets.iter().any(|offset| *offset != at);
        let stand = if fitting(&offsets, at) >= AGREEING {
            Some(at)
        } else {
            usual(&offsets)
        };
        if let Some(stand) = stand {
            habit = Some(stand - moved);
            days = weekdays_of(&posts, stand);
        }
        doubtful |= left;
        if !in_second_half {
            break_doubtful = doubtful;
        } else if stretch.second_half {
            start_doubtful = doubtful;
        }
        // (A second half that may have started at another number stays unsure after its break.)
        result.open = doubtful || start_doubtful || !settled;
        if !settled && earlier_posts > 0 {
            result.open_from = result.open_from.or(Some(stretch.from));
        }
        earlier_posts += offsets.len();
    }
    if let Some(half) = half
        && half_moved != 0
        && let Ok(number) = u32::try_from(half.count + half_moved)
        && number >= 1
    {
        term.teaching[1].first_week_number = number;
    }
    if let Some(half) = half
        && in_second_half
        && half_moved != first_half_moved
    {
        result.second_half_from = u32::try_from(half.count + half_moved).ok();
    }
    result
}

/// Whether a name belongs to the second half of a full-year course, or to its first (an undated
/// one counts there); any name, where the course has no halves.
fn in_half(half: Option<&SecondHalf>, named: &Named, second_half: bool) -> bool {
    match (half, named.day) {
        (None, _) => true,
        (Some(half), Some(day)) => (day >= half.posts_from) == second_half,
        (Some(_), None) => !second_half,
    }
}

/// How the professor numbers the second half (`second_half_start`).
struct HalfStart {
    /// The number of its first week.
    first: i64,
    /// How the posts stand to the professor's numbers there.
    usually: i64,
    /// `first` is what the term counted on.
    expected: bool,
    /// The posts fit another start as well.
    doubtful: bool,
    /// The posts, each with its offset from the term's count.
    posts: Vec<(Observation, i64)>,
    reached: Option<u32>,
}

/// The number the second half starts at. The first post that goes on from our count decides, or
/// from the professor's own last number (two posts, where that is more than a week from our
/// count: a single one may be a fall file uploaded again), or that starts at 1 again; any other
/// start takes two posts that agree.
///
/// The posts are read as they stood before (`before`: how, and on which days of the week), or on
/// time. The professor's own next number counts only if some January material names it: without
/// one, posts a week late look the same. The week stays unsure where another start fits the posts
/// as well, each a week early or late.
fn second_half_start(
    half: &SecondHalf,
    term: &TermResolution,
    until: Option<NaiveDate>,
    counted: &[(Observation, i64)],
    named: &[Named],
    moved: i64,
    (habit, days): (Option<i64>, &[i64]),
) -> HalfStart {
    let goes_on = half.count + moved;
    let last_class = term.teaching[0].last_class;
    // (A file for a week the first half didn't have, posted after its last class, is the second
    // half's first. An undated one says nothing here.)
    let names = |week: i64, second_half: bool| {
        named.iter().any(|n| {
            i64::from(n.week) == week
                && n.day.is_some_and(|day| {
                    let ahead = week >= goes_on && last_class.is_some_and(|last| day > last);
                    (day >= half.posts_from || ahead) == second_half
                })
        })
    };
    // The professor's own next number: after the last one posted in the first half.
    let fall = half.posts_from;
    let (last_posted, late_slides) = {
        let mut reached = None;
        new_weeks(counted, NaiveDate::MIN, Some(half.monday), 0, &mut reached);
        // (With the slides of its last week that came right after the last class: in the same
        // week they are surely the first half's.)
        let late = named
            .iter()
            .filter_map(|n| Some((n.week, n.day?, n.date?)))
            .filter(|(week, day, _)| {
                i64::from(*week) < goes_on
                    && *day < fall
                    && last_class.is_some_and(|last| *day > last)
            })
            .map(|(week, _, date)| (week, std::cmp::Reverse(date)))
            .max()
            .filter(|(week, _)| reached.is_some_and(|reached| *week > reached));
        let later = late.is_some_and(|(_, std::cmp::Reverse(date))| {
            last_class.is_some_and(|last| monday_of(date) > monday_of(last))
        });
        (late.map(|(week, _)| week).or(reached), later)
    };
    let own = last_posted
        .or_else(|| {
            named
                .iter()
                .filter(|n| n.day.is_some_and(|day| day < fall))
                .map(|n| n.week)
                .filter(|week| i64::from(*week) < goes_on)
                .max()
        })
        .map(|last| i64::from(last) + 1);
    let steady = habit.unwrap_or(0);

    // The numbers go on: posts for weeks the first half hadn't reached.
    let mut reached = own.and_then(|own| u32::try_from(own - 1).ok());
    let posts = new_weeks(
        counted,
        half.monday,
        until,
        goes_on - half.count,
        &mut reached,
    );
    let offsets = offsets_of(&posts);
    let at = |(first, usually): (i64, i64)| first - half.count + usually;
    let mut readings = vec![(goes_on, steady), (goes_on, 0)];
    readings.extend(
        own.filter(|own| names(*own, true))
            .into_iter()
            .flat_map(|own| [(own, steady), (own, 0)])
            .filter(|reading| {
                (reading.0 - goes_on).abs() <= 1 || fitting(&offsets, at(*reading)) >= AGREEING
            }),
    );
    // (The earlier one where as many posts fit.)
    let mut best = readings[0];
    for reading in &readings {
        if fitting(&offsets, at(*reading)) > fitting(&offsets, at(best)) {
            best = *reading;
        }
    }
    // Where its own next number fits the same posts, the professor goes on from there.
    let twins = readings
        .iter()
        .copied()
        .filter(|reading| reading.0 != best.0 && at(*reading) == at(best))
        .filter(|_| fitting(&offsets, at(best)) > 0);
    // (Slides posted after the first half's last week may be the second half's first.)
    let mut doubtful = twins.clone().next().is_some() || late_slides;
    best = twins.min().map_or(best, |twin| twin.min(best));
    // Any other start two posts agree on, unless it is one of those off by a post a week early
    // or late: near 1, or next to the number it would go on with, where that week's own material
    // says so.
    if let Some(offset) = usual(&offsets)
        && fitting(&offsets, offset) > fitting(&offsets, at(best))
    {
        let first = offset - steady + half.count;
        let had_before = own.is_some_and(|own| first <= own);
        let a_week_late = first == goes_on - 1 && !names(first, true);
        let a_week_early = first == goes_on + 1 && names(goes_on, true);
        if first > 2 && !a_week_late && !a_week_early {
            best = (first, steady);
            doubtful = had_before || first == goes_on + 1;
        }
    }
    let going_on = fitting(&offsets, at(best));

    // They start at 1 again: more posts count from there (a week early or late is near enough).
    // One alone may be a fall file uploaded again in January: then the fall has lost it.
    let mut reached_again = None;
    let again = new_weeks(
        counted,
        half.monday,
        until,
        1 - half.count,
        &mut reached_again,
    );
    let from_one: Vec<u32> = again
        .iter()
        .filter(|(_, offset)| (offset - steady - (1 - half.count)).abs() <= 1)
        .map(|(post, _)| post.week)
        .collect();
    let alone = || own.is_none() || names(1, true) && names(i64::from(from_one[0]), false);
    if from_one.len() > going_on && (from_one.len() >= AGREEING || alone()) {
        let offsets = offsets_of(&again);
        let usually = if fitting(&offsets, at((1, 0))) > fitting(&offsets, at((1, steady))) {
            0
        } else {
            steady
        };
        return HalfStart {
            first: 1,
            usually,
            expected: goes_on == 1,
            doubtful: false,
            posts: again,
            reached: reached_again,
        };
    }
    let (first, usually) = if going_on == 0 {
        (goes_on, steady)
    } else {
        best
    };
    // Posts that stand another way than in the first half fit another start just as well, in the
    // old way. So does a start one lower, each post a week early: when January has material for
    // the week before, and, unless the first half had that week, when there is no telling how the
    // posts stood or they now come later in the week.
    let maybe_early =
        habit.is_none() || days_changed(days, &weekdays_of(&posts, at(best))) == Ordering::Greater;
    if usually != steady || names(first - 1, true) || own != Some(first) && maybe_early {
        doubtful = true;
    }
    HalfStart {
        first,
        usually,
        expected: first == goes_on,
        doubtful,
        posts,
        reached,
    }
}

/// How posts stand to a term's count.
fn offsets_to(term: &TermResolution, posts: &[Observation]) -> Vec<i64> {
    posts
        .iter()
        .filter_map(|o| Some(i64::from(o.week) - i64::from(teaching_week_on(term, o.day)?)))
        .collect()
}

/// How well a term's count explains posts: how many stand alike to it, on time or a week early or
/// late, and which of these it is.
fn explained(term: &TermResolution, posts: &[Observation]) -> (usize, i64) {
    let offsets = offsets_to(term, posts);
    [0, 1, -1]
        .into_iter()
        .map(|at| (fitting(&offsets, at), at))
        .max_by_key(|(fit, at)| (*fit, -at.abs()))
        .unwrap_or_default()
}

/// The numbering of a course whose own dates start later in the school's term (a section that
/// starts late, a student who joined late). `term` counts from that start, `whole` from the
/// term's. The professor's numbers may be the course's own, or those of the whole term (from
/// "Week 3" on; in January from 14 on, or the third week of a second half that started at 1):
/// the count that explains more of the posts since that start wins, the own one on a tie.
pub(crate) fn follow_from_own_start(
    term: &mut TermResolution,
    mut whole: TermResolution,
    observations: &[Observation],
    named: &[Named],
    today: NaiveDate,
) -> Numbering {
    let from = week_one_monday(term.teaching[0].first_class);
    let half = SecondHalf::of(&whole).filter(|half| from >= half.monday);
    let in_second_half = half.is_some();
    let named_since: Vec<Named> = named
        .iter()
        .copied()
        // (In a second half an undated one is the first's.)
        .filter(|n| n.day.map_or(!in_second_half, |day| day >= from))
        .collect();
    let by_term = follow_numbering(&mut whole, observations, named, today);
    // (The posts from before that start have no week in `term`.)
    let mut result = follow_numbering(term, observations, &named_since, today);
    let Some(number) = teaching_week_on(&whole, from) else {
        return result;
    };
    // The posts that name a week no earlier one had reached (as in `new_weeks`; previews stay,
    // as posts that fit neither count), before the own start and since.
    let (mut before, mut posts) = (Vec::new(), Vec::new());
    let mut reached: Option<u32> = None;
    let mut second_half = false;
    for o in observations {
        // (A file of the fall's that is uploaded again in the winter break hides none of
        // January's.)
        if !second_half && half.is_some_and(|half| o.day >= half.monday) {
            (second_half, reached) = (true, None);
        }
        if reached.is_some_and(|reached| o.week <= reached) {
            continue;
        }
        let count = materials_week_on(&whole, o.day).unwrap_or(1);
        if i64::from(o.week) - i64::from(count) <= PREVIEW_WEEKS {
            reached = Some(o.week);
        }
        if o.day < from {
            before.push(*o);
        } else {
            posts.push(*o);
        }
    }
    let (own_fit, own_off) = explained(term, &posts);
    let (term_fit, term_off) = explained(&whole, &posts);
    if number == 1 || term_fit <= own_fit {
        // Never High where the term's count explains the posts as well (closer to them, as it did
        // before the own start, or with posts on weekends, which may be for the week before or
        // the next); where only materials from before that start name weeks;
        // where neither count explains them; and in a second half until two posts agree.
        let either = term_fit > 0
            && term_fit == own_fit
            && (term_off.abs() <= own_off.abs()
                || usual(&offsets_to(&whole, &before)) == Some(term_off)
                || posts.iter().filter(|o| o.early > 0).count() * 2 > posts.len());
        let first_class = term.teaching[0].first_class;
        let named_before = |n: &Named| n.date.is_some_and(|date| date < first_class);
        let not_yet = posts.is_empty() && named.iter().any(named_before);
        result.open |= number != 1 && (either || not_yet)
            || own_fit == 0 && !posts.is_empty()
            || in_second_half && own_fit < AGREEING;
        return result;
    }
    for segment in &mut term.teaching {
        if let Some(number) = teaching_week_on(&whole, week_one_monday(segment.first_class)) {
            segment.first_week_number = number;
        }
    }
    for found in &mut term.breaks {
        found.numbered = whole
            .breaks
            .iter()
            .any(|b| b.span == found.span && b.numbered);
    }
    // Week 1 was before the course's own dates.
    term.week_one_monday = None;
    let one_behind = term_off < 0;
    Numbering {
        break_numbered: term.breaks.iter().any(|b| b.numbered),
        second_half_from: by_term.second_half_from.filter(|_| term.teaching.len() > 1),
        first_week: Some(number),
        one_behind,
        open: by_term.open || term_fit < AGREEING_MOVED || one_behind,
        open_from: by_term.open_from,
    }
}

/// The stretches of `term` up to `today`.
fn stretches(term: &TermResolution, today: NaiveDate) -> Vec<Stretch> {
    let mut stretches: Vec<Stretch> = Vec::new();
    for (index, segment) in term.teaching.iter().enumerate() {
        let last = segment.last_class.map_or(today, |last| last.min(today));
        let mut next = Some(Stretch {
            second_half: index > 0,
            ..Stretch::default()
        });
        let mut monday = week_one_monday(segment.first_class);
        while monday <= last {
            match unnumbered_break(term, monday) {
                Some(found) => {
                    let next = next.get_or_insert_with(Stretch::default);
                    next.break_weeks.push(monday);
                    if !next.breaks.contains(&found) {
                        next.breaks.push(found);
                    }
                }
                None => {
                    if let Some(next) = next.take() {
                        stretches.push(Stretch {
                            from: monday,
                            number: teaching_week_on(term, monday).map_or(0, i64::from),
                            ..next
                        });
                    }
                }
            }
            monday = add_days(monday, 7);
        }
    }
    stretches
}

/// How the posts usually stand to the count: the most frequent offset, at least two posts (the
/// smaller one when two are as frequent).
fn usual(offsets: &[i64]) -> Option<i64> {
    offsets
        .iter()
        .copied()
        .filter(|offset| fitting(offsets, *offset) >= 2)
        .max_by_key(|offset| (fitting(offsets, *offset), std::cmp::Reverse(offset.abs())))
}

/// The latest day the first material of a new week was posted on after the last class of `term`,
/// when there were at least two such weeks, and the latest is later than the last one `term`
/// counts (the last weeks' slides may just come late): the course seems to run longer than these
/// dates say. New is a week later than every one named before (in this half of a full-year
/// course: January may count from 1 again), or than the last one counted where none was.
pub(crate) fn numbered_after(
    named: &[Named],
    term: &TermResolution,
    today: NaiveDate,
) -> Option<NaiveDate> {
    let last = term.teaching.last()?.last_class?;
    let half = SecondHalf::of(term);
    let dated = || {
        named
            .iter()
            .filter_map(|n| Some((n.date?, n.week)))
            .filter(|(date, _)| *date <= today && half.is_none_or(|half| *date >= half.posts_from))
    };
    let counted = materials_week_on(term, last);
    let before = dated()
        .filter(|(date, _)| *date <= last)
        .map(|(_, week)| week)
        .max()
        .or(counted)?;
    let mut new: BTreeMap<u32, NaiveDate> = BTreeMap::new();
    for (date, week) in dated().filter(|(date, week)| *date > last && *week > before) {
        new.entry(week)
            .and_modify(|first| *first = date.min(*first))
            .or_insert(date);
    }
    let beyond = new.keys().next_back().copied() > counted;
    new.values()
        .max()
        .copied()
        .filter(|_| new.len() >= 2 && beyond)
}

/// Step 5: per week, the earliest observation of its latest cluster.
fn one_per_week(observations: &[Observation]) -> Vec<Observation> {
    let mut by_week: BTreeMap<u32, Vec<NaiveDate>> = BTreeMap::new();
    for o in observations {
        by_week.entry(o.week).or_default().push(o.day);
    }
    by_week
        .into_iter()
        .filter_map(|(week, mut days)| {
            days.sort_unstable();
            // Start of the latest cluster: after the last gap longer than CLUSTER_GAP_DAYS.
            let start = days
                .windows(2)
                .rposition(|pair| days_between(pair[0], pair[1]) > CLUSTER_GAP_DAYS)
                .map_or(0, |i| i + 1);
            Some(Observation {
                day: *days.get(start)?,
                week,
                early: 0,
            })
        })
        .collect()
}

/// Step 6.
fn implied_week_one(o: Observation) -> NaiveDate {
    add_days(monday_of(o.day), -7 * (i64::from(o.week) - 1))
}

/// The median candidate; with an even count, the one proposed by the more recent observation.
/// `(observation day, candidate)` pairs.
fn median(candidates: &[(NaiveDate, NaiveDate)]) -> Option<NaiveDate> {
    let mut sorted = candidates.to_vec();
    sorted.sort_by_key(|(day, monday)| (*monday, *day));
    let n = sorted.len();
    match n {
        0 => None,
        n if n % 2 == 1 => Some(sorted[n / 2].1),
        n => {
            let (a, b) = (sorted[n / 2 - 1], sorted[n / 2]);
            Some(if a.0 > b.0 { a.1 } else { b.1 })
        }
    }
}

/// How far the professor's materials have got: the highest week among the observations of
/// the 28 days up to the latest one (so a January renumbering is followed).
pub(crate) fn notes_week(observations: &[Observation]) -> Option<u32> {
    let latest = observations.iter().map(|o| o.day).max()?;
    observations
        .iter()
        .filter(|o| days_between(o.day, latest) <= 28)
        .map(|o| o.week)
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Timestamp;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn at(text: &str) -> Timestamp {
        chrono::DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    fn obs(day: NaiveDate, week: u32) -> Observation {
        Observation {
            day,
            week,
            early: 0,
        }
    }

    /// Every post on later (or earlier) days than before, or on the whole two days or more.
    #[test]
    fn posts_move_to_other_days_of_the_week() {
        let cases: [(&[i64], &[i64], Ordering); 9] = [
            (&[2, 2, 3], &[4, 4], Ordering::Greater),
            (&[2, 2, 3], &[3, 4, 4], Ordering::Greater),
            (&[2, 2, 3], &[3, 3, 4], Ordering::Equal),
            (&[2, 2, 2], &[3, 3], Ordering::Greater),
            (&[3, 4, 4], &[2, 2], Ordering::Less),
            (&[3, 4, 4], &[2, 2, 3], Ordering::Less),
            (&[3, 3, 3], &[2, 2], Ordering::Less),
            (&[0, 0, 1], &[-2, -2, 0], Ordering::Less),
            (&[2, 2], &[], Ordering::Equal),
        ];
        for (before, after, expected) in cases {
            let changed = days_changed(before, after);
            assert_eq!(changed, expected, "{before:?} then {after:?}");
        }
    }

    /// Only the posts that stand as usual count, the weekend before as days before Monday.
    #[test]
    fn the_days_of_the_week_are_those_of_the_usual_posts() {
        let saturday = Observation {
            early: 2,
            ..obs(date(2026, 9, 14), 2)
        };
        let posts = [
            (obs(date(2026, 9, 9), 1), 0),
            (saturday, 0),
            (obs(date(2026, 9, 25), 2), -1),
        ];
        assert_eq!(weekdays_of(&posts, 0), [2, -2]);
        assert_eq!(weekdays_of(&posts, -1), [4]);
    }

    fn wide_frame() -> DateSpan {
        DateSpan {
            start: date(2026, 1, 1),
            end: date(2027, 12, 31),
        }
    }

    #[test]
    fn weekend_and_friday_evening_posts_count_for_next_monday() {
        let local =
            |text: &str| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        assert_eq!(posting_day(local("2026-09-18 17:59")), date(2026, 9, 18));
        assert_eq!(posting_day(local("2026-09-18 18:00")), date(2026, 9, 21));
        assert_eq!(posting_day(local("2026-09-19 09:00")), date(2026, 9, 21));
        assert_eq!(posting_day(local("2026-09-20 21:00")), date(2026, 9, 21));
        assert_eq!(posting_day(local("2026-09-21 08:00")), date(2026, 9, 21));
        // The shifted day uses the course's time zone.
        let toronto = crate::dates::time_zone("America/Toronto");
        // Friday 21:00 in Toronto (Saturday 01:00 UTC): next Monday either way.
        assert_eq!(
            posting_day(course_datetime(at("2026-09-19T01:00:00Z"), toronto)),
            date(2026, 9, 21)
        );
        // Friday 16:00 in Toronto is 20:00 UTC: only the course time zone keeps it Friday.
        assert_eq!(
            posting_day(course_datetime(at("2026-09-18T20:00:00Z"), toronto)),
            date(2026, 9, 18)
        );
        assert_eq!(
            posting_day(course_datetime(at("2026-09-18T20:00:00Z"), None)),
            date(2026, 9, 21)
        );
    }

    #[test]
    fn three_weekly_posts_fit_week_one() {
        let observations = [
            obs(date(2026, 9, 8), 1),
            obs(date(2026, 9, 15), 2),
            obs(date(2026, 9, 22), 3),
        ];
        let fit = fit(&observations, wide_frame()).unwrap();
        assert_eq!(fit.monday, date(2026, 9, 7));
        assert_eq!((fit.weeks, fit.confidence), (3, Confidence::Medium));
    }

    #[test]
    fn two_weeks_give_low_and_one_gives_nothing() {
        let two = [obs(date(2026, 9, 15), 2), obs(date(2026, 9, 22), 3)];
        let fit = fit(&two, wide_frame()).unwrap();
        assert_eq!(
            (fit.monday, fit.confidence),
            (date(2026, 9, 7), Confidence::Low)
        );
        assert_eq!(super::fit(&two[..1], wide_frame()), None);
    }

    #[test]
    fn late_copies_keep_the_earliest_observation() {
        // The week 3 handout fixed in week 6 is a new observation of week 3; the earliest of
        // week 3's cluster still counts.
        let observations = [
            obs(date(2026, 9, 8), 1),
            obs(date(2026, 9, 22), 3),
            obs(date(2026, 9, 29), 4),
            obs(date(2026, 10, 6), 5),
            obs(date(2026, 10, 13), 3),
        ];
        let fit = fit(&observations, wide_frame()).unwrap();
        assert_eq!(fit.monday, date(2026, 9, 7));
        assert_eq!(fit.confidence, Confidence::Medium);
    }

    #[test]
    fn a_drifted_date_is_an_outlier() {
        // Week 2's only material is a page whose updated_at moved to week 5 (Wednesday 10-07):
        // it proposes 09-28, three weeks off the others, and is dropped.
        let observations = [
            obs(date(2026, 9, 8), 1),
            obs(date(2026, 9, 22), 3),
            obs(date(2026, 9, 29), 4),
            obs(date(2026, 10, 6), 5),
            obs(date(2026, 10, 7), 2),
        ];
        let fit = fit(&observations, wide_frame()).unwrap();
        assert_eq!(fit.monday, date(2026, 9, 7));
        assert_eq!(fit.weeks, 2);
    }

    #[test]
    fn renumbering_after_a_long_gap_starts_a_new_cluster() {
        // A Y course: weeks 1-3 in September, renumbered 1-3 from January 11.
        let observations = [
            obs(date(2026, 9, 8), 1),
            obs(date(2026, 9, 15), 2),
            obs(date(2026, 9, 22), 3),
            obs(date(2027, 1, 12), 1),
            obs(date(2027, 1, 19), 2),
            obs(date(2027, 1, 26), 3),
        ];
        let fit = fit(&observations, wide_frame()).unwrap();
        assert_eq!(fit.monday, date(2027, 1, 11));
        assert_eq!(notes_week(&observations), Some(3));
    }

    #[test]
    fn candidates_outside_the_frame_are_dropped() {
        let observations = [
            obs(date(2026, 9, 8), 1),
            obs(date(2026, 9, 15), 2),
            obs(date(2026, 9, 22), 3),
        ];
        let frame = DateSpan {
            start: date(2026, 9, 14),
            end: date(2026, 12, 31),
        };
        assert_eq!(fit(&observations, frame), None);
    }

    #[test]
    fn bulk_days_are_dropped_and_each_day_keeps_its_largest_week() {
        use crate::model::{MaterialKind, TextStatus};
        let material = |id: &str, week: u32, when: &str| Material {
            id: id.into(),
            course_id: "c".into(),
            module_id: None,
            kind: MaterialKind::File,
            title: format!("Week {week}"),
            url: None,
            local_path: None,
            mime: None,
            published_at: Some(at(when)),
            week_hint: Some(week),
            content_hash: None,
            text_status: TextStatus::Pending,
            text_error: None,
            text_error_kind: None,
            text_error_fingerprint: None,
            download_blocked: None,
            updated_at: at(when),
        };
        let mut materials: Vec<Material> = (1..=12)
            .map(|w| material(&format!("bulk{w}"), w, "2026-09-02T12:00:00Z"))
            .collect();
        materials.push(material("a", 1, "2026-09-08T12:00:00Z"));
        materials.push(material("b", 2, "2026-09-15T12:00:00Z"));
        materials.push(material("c", 1, "2026-09-15T13:00:00Z"));
        materials.push(material("future", 9, "2026-10-30T12:00:00Z"));
        let observations = observations(&[], &materials, None, date(2026, 9, 28));
        assert_eq!(
            observations,
            [obs(date(2026, 9, 8), 1), obs(date(2026, 9, 15), 2)]
        );
    }
}
