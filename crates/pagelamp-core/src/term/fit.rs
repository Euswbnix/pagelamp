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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Timelike, Weekday};
use regex::Regex;

use super::phase::{teaching_week_on, unnumbered_break};
use super::resolve::MAX_YEAR_TERM_DAYS;
use super::{DateSpan, TermResolution};
use crate::dates::{Tz, add_days, course_datetime, days_between, monday_of, week_one_monday};
use crate::model::{Confidence, Material, Module};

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
    let mut by_day: BTreeMap<NaiveDate, BTreeSet<u32>> = BTreeMap::new();
    for (instant, week) in dated {
        let local = course_datetime(instant, tz);
        if local.date() > today {
            continue;
        }
        by_day.entry(posting_day(local)).or_default().insert(week);
    }
    by_day
        .into_iter()
        .filter(|(_, weeks)| weeks.len() <= MAX_WEEKS_PER_DAY)
        .filter_map(|(day, weeks)| {
            Some(Observation {
                day,
                week: *weeks.last()?,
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
                week: o.week,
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

/// A week some material or module names, and the day it was posted (`None`: it has no date).
/// Bulk uploads count here: they don't tell the week, but that the week exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub day: Option<NaiveDate>,
    pub week: u32,
}

/// "Week 8: Reading Week" names a week without classes.
static NO_CLASSES: LazyLock<Regex> = LazyLock::new(|| {
    // ("Reading Week 3" is the reading of week 3.)
    Regex::new(
        r"(?i)\b(reading|study)\s+week\s*($|[^\s\d])|\b(reading|study|fall|winter|spring|mid-?term)\s+break\b|\bno\s+class|阅读周|停课|放假",
    )
    .expect("valid regex")
});

/// Every week a material posted by `today`, or a module (locked ones too), names as a week with
/// classes.
pub(crate) fn named_weeks(
    modules: &[Module],
    materials: &[Material],
    tz: Option<Tz>,
    today: NaiveDate,
) -> Vec<Named> {
    let materials = materials
        .iter()
        .filter(|m| {
            m.published_at
                .is_none_or(|at| course_datetime(at, tz).date() <= today)
        })
        .map(|m| (m.title.as_str(), m.week_hint, m.published_at));
    let modules = modules
        .iter()
        .map(|m| (m.name.as_str(), m.week_hint, m.unlock_at));
    materials
        .chain(modules)
        .filter(|(title, ..)| !NO_CLASSES.is_match(title))
        .filter_map(|(_, week, at)| {
            Some(Named {
                day: at.map(|at| posting_day(course_datetime(at, tz))),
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
    /// After the latest break, or in the second half, too few materials agree with the count:
    /// the week shown is never High.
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
    /// The unnumbered breaks right before it, by their index, and the weeks they take.
    breaks: Vec<usize>,
    break_weeks: i64,
    /// The number `term` gives its first week.
    number: i64,
    /// The posts that name a new week, by day, and named week minus counted week of each.
    posts: Vec<Observation>,
    offsets: Vec<i64>,
}

impl Stretch {
    /// How many posts stand `offset` weeks from the count.
    fn fitting(&self, offset: i64) -> usize {
        self.offsets
            .iter()
            .filter(|other| **other == offset)
            .count()
    }
}

/// A post this many weeks ahead of the count is a preview ("Week 12 presentations: sign up"),
/// and says nothing about where the course is.
const PREVIEW_WEEKS: i64 = 3;
/// Posts that agree with the count before it is sure, and with a count they themselves moved.
const AGREEING: usize = 2;
const AGREEING_MOVED: usize = 3;

/// Count the weeks of `term` the way the professor does (design §6.7 rule 4). That the school's
/// breaks have no number, and that the second half goes on after the first, is only our guess:
///
/// - After a break: two posts that agree it counted give it its number, unless some material
///   names that number ("Week 8" slides say the reading week wasn't week 8).
/// - In the second half the numbers go on from our count, go on from the professor's last one,
///   or start at 1: the first post that fits one of the other two moves the count there. Any
///   other start takes two posts that agree.
/// - How the posts stood to the count before ("a week early") is no difference.
/// - Two posts that agree with the count make it sure; three, where they moved it. Until then,
///   and where the materials name no weeks, the week is never High.
pub(crate) fn follow_numbering(
    term: &mut TermResolution,
    observations: &[Observation],
    named: &[Named],
    today: NaiveDate,
) -> Numbering {
    let half = term
        .teaching
        .get(1)
        .map(|half| (week_one_monday(half.first_class), half.first_week_number));
    let (stretches, last_number) = stretches(term, observations, today);
    let names_week = |week: i64, second_half: bool| {
        named.iter().any(|named| {
            i64::from(named.week) == week
                && match (half, named.day) {
                    (None, _) => true,
                    (Some((monday, _)), Some(day)) => (day >= monday) == second_half,
                    (Some(_), None) => !second_half,
                }
        })
    };
    let mut result = Numbering::default();
    // The professor's numbers minus our count: where the posts are now, and what of it the
    // second half's first number takes.
    let mut moved = 0;
    let mut half_moved = 0;
    let mut first_half_moved = 0;
    let mut in_second_half = false;
    // How the posts usually stand to the professor's own numbers (1: a week early).
    let mut habit: Option<i64> = None;
    let mut posts = 0;
    for stretch in &stretches {
        posts += stretch.offsets.len();
        if !stretch.second_half && stretch.breaks.is_empty() {
            habit = usual(&stretch.offsets);
            continue;
        }
        let usually = habit.unwrap_or(0);
        let mut needed = AGREEING;
        let mut doubtful = false;
        if stretch.second_half
            && let Some((_, count)) = half
        {
            in_second_half = true;
            let count = i64::from(count);
            let goes_on = count + moved;
            // The professor's own next number, when ours is another.
            let own = last_number
                .or_else(|| {
                    named
                        .iter()
                        .filter(|n| n.day.is_some_and(|day| day < stretch.from))
                        .map(|n| n.week)
                        .filter(|week| i64::from(*week) < goes_on)
                        .max()
                })
                .map(|last| i64::from(last) + 1);
            let fitting = |first: i64| stretch.fitting(first - count + usually);
            // Most posts count from 1 (a week early or late is near enough). One alone may be a
            // fall file uploaded again in January: then the fall has lost it.
            let from_one: Vec<&Observation> = stretch
                .posts
                .iter()
                .zip(&stretch.offsets)
                .filter(|(_, offset)| (*offset - usually - (1 - count)).abs() <= 1)
                .map(|(post, _)| post)
                .collect();
            let restarts = 2 * from_one.len() > stretch.posts.len()
                && (from_one.len() >= AGREEING
                    || own.is_none()
                    || names_week(i64::from(from_one[0].week), false));
            // Any other start two posts agree on, unless it is one of those off by a post a week
            // early or late: near 1, a number the fall had, or the count's where its week exists.
            let other = usual(&stretch.offsets)
                .map(|offset| offset - usually + count)
                .filter(|first| {
                    *first > 2
                        && own.is_none_or(|own| *first > own)
                        && !(*first == goes_on + 1 && names_week(goes_on, true))
                });
            let mut first = goes_on;
            for other in [own, other].into_iter().flatten() {
                if fitting(other) > fitting(first) {
                    first = other;
                }
            }
            if restarts {
                first = 1;
            }
            if first != goes_on {
                needed = AGREEING_MOVED;
            }
            // Without a look at how the posts stood before, a start one lower fits as well, a
            // week early.
            doubtful = habit.is_none() && own == Some(first - 1);
            moved = first - count;
            half_moved = moved;
        } else {
            // The number the break would take, as the professor counts.
            let number = stretch.number + moved;
            let exists = (number..number + stretch.break_weeks)
                .any(|number| names_week(number, in_second_half));
            let counted = stretch.fitting(usually + moved + stretch.break_weeks);
            if !exists && counted >= AGREEING && counted > stretch.fitting(usually + moved) {
                for index in &stretch.breaks {
                    term.breaks[*index].numbered = true;
                }
                result.break_numbered = true;
                moved += stretch.break_weeks;
                if !in_second_half {
                    half_moved += stretch.break_weeks;
                    first_half_moved += stretch.break_weeks;
                }
                needed = AGREEING_MOVED;
            } else {
                // Posts that used to come a week early fit here too when they come on time and
                // the break had a number.
                doubtful = usually > 0 && !exists;
            }
        }
        let agreeing = stretch.fitting(usually + moved);
        result.open = doubtful || agreeing < needed;
        result.open_from =
            (agreeing < AGREEING && posts > stretch.offsets.len()).then_some(stretch.from);
        if agreeing >= AGREEING {
            habit = habit.or(Some(0));
        }
    }
    if half_moved != 0
        && let Some(half) = term.teaching.get_mut(1)
        && let Ok(number) = u32::try_from(i64::from(half.first_week_number) + half_moved)
        && number >= 1
    {
        half.first_week_number = number;
        result.second_half_from = (half_moved != first_half_moved).then_some(number);
    }
    result
}

/// The stretches of `term` up to `today`, with the posts of each, and the last number posted in
/// the first half.
fn stretches(
    term: &TermResolution,
    observations: &[Observation],
    today: NaiveDate,
) -> (Vec<Stretch>, Option<u32>) {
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
                    next.break_weeks += 1;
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
    // Only a post that names a week no earlier one had reached says where the course is:
    // solutions, corrected handouts and files uploaded again name an older one. The second half
    // starts over (January's "Week 1").
    let second_half = term
        .teaching
        .get(1)
        .map(|half| week_one_monday(half.first_class));
    let mut reached = [None, None];
    for o in observations {
        let half = usize::from(second_half.is_some_and(|monday| o.day >= monday));
        let Some(week) = teaching_week_on(term, o.day) else {
            continue;
        };
        let offset = i64::from(o.week) - i64::from(week);
        if offset > PREVIEW_WEEKS || reached[half].is_some_and(|reached| o.week <= reached) {
            continue;
        }
        reached[half] = Some(o.week);
        if let Some(stretch) = stretches.iter_mut().rev().find(|s| s.from <= o.day) {
            stretch.posts.push(*o);
            stretch.offsets.push(offset);
        }
    }
    (stretches, reached[0])
}

/// How the posts usually stand to the count: the most frequent offset, at least two posts (the
/// smaller one when two are as frequent).
fn usual(offsets: &[i64]) -> Option<i64> {
    let count = |offset: i64| offsets.iter().filter(|other| **other == offset).count();
    offsets
        .iter()
        .copied()
        .filter(|offset| count(*offset) >= 2)
        .max_by_key(|offset| (count(*offset), std::cmp::Reverse(offset.abs())))
}

/// The latest day a new week was posted on after the last class of `term`, when at least two
/// were: the course seems to run longer than these dates say.
pub(crate) fn numbered_after(
    observations: &[Observation],
    term: &TermResolution,
) -> Option<NaiveDate> {
    let last = term.teaching.last()?.last_class?;
    let mut seen = BTreeSet::new();
    let mut after = Vec::new();
    for o in observations {
        if seen.insert(o.week) && o.day > last {
            after.push(o.day);
        }
    }
    after.last().copied().filter(|_| after.len() >= 2)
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
        Observation { day, week }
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
