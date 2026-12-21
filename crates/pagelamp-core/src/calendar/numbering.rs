//! How a course numbers its weeks, as its schedule rows fit best (docs/design/
//! v0.3-course-calendar.md §7.6). Pure.
//!
//! Two things aren't written down in most outlines: the number of a half's first week, and
//! whether a break week takes a number. `solve` tries every combination against what the rows
//! say and takes the one that contradicts them least; where they leave it open, the usual way
//! to count: from 1, on into the second half, past a whole week off, and through a week with
//! some classes in it. Whether the materials show the numbers is for `proof` to say.
//!
//! What a row can say:
//! - stated (its own words give its date): its week has its number;
//! - a break row without a date: the week with its number is a break week, where the half has
//!   one; a teaching row without a date: it isn't;
//! - a row without a date is no week before the first class (but "Week 0: orientation" may be
//!   the one before it, where a dated row shows the number);
//! - a break row without a number between two numbered rows: the numbers go on past it, or
//!   leave one out for it (heard only where the other rows leave it open).
//!
//! Weeks are counted by `term::phase::teaching_week_on`, as everywhere in the app.

use chrono::{Datelike, NaiveDate, Weekday};

use super::validate::NotedBreak;
use super::{CourseCalendar, number_after};
use crate::dates::{add_days, days_between, monday_of, week_one_monday};
use crate::term::phase::{makes_break_week, teaching_week_on};
use crate::term::{CalendarBreak, DateSpan, TeachingSegment, TermResolution};

/// More breaks than this aren't tried one by one (the proposal doesn't pass anyway, V7).
const MAX_BREAKS: usize = 6;
/// How many numbers of rows are tried for a half's first week, the most frequent ones.
const MAX_SUGGESTED: usize = 4;
/// Weeks of a half whose last class isn't known.
const OPEN_WEEKS: i64 = 30;
/// A week with at most this many weekdays off has classes: it usually takes a number.
const PART_WEEK_DAYS: usize = 3;

/// A schedule row, as far as the numbers go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub number: u32,
    /// The table started again before this row (a second half).
    pub restarted: bool,
    /// The week and the day the row's own words state.
    pub stated: Option<Stated>,
    /// Whether the row's week is a break's: by its words, `None` when they leave it open.
    pub week_off: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stated {
    pub on: NaiveDate,
    pub monday: NaiveDate,
}

/// What the materials say about the numbers of the weeks (the parts of a `Table` beside the dates).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Said {
    pub rows: Vec<Row>,
    pub noted: Vec<NotedBreak>,
    pub restarts: bool,
}

impl Said {
    /// Whether it speaks more against the numbers of `other` than against those of `calendar`.
    /// Both have a half.
    pub(super) fn prefers(&self, calendar: &CourseCalendar, other: &CourseCalendar) -> bool {
        let against = |calendar: &CourseCalendar| {
            let table = Table {
                halves: &calendar.segments,
                breaks: &calendar.breaks,
                schools: &[],
                rows: &self.rows,
                noted: &self.noted,
                restarts: self.restarts,
            };
            let first = calendar.segments.iter().map(|half| half.first_week_number);
            let first: Vec<u32> = first.collect();
            let starts_again = !self.restarts || first.get(1).is_none_or(|first| *first == 1);
            let deciding: Vec<usize> = (0..calendar.breaks.len())
                .filter(|index| table.takes_week(&calendar.breaks[*index].span))
                .collect();
            let tried = table.judge(Try {
                numbered: calendar.breaks.iter().map(|b| b.numbered).collect(),
                first,
                wrong: 0,
                jumps: false,
                beyond: 0,
                incomplete: 0,
            });
            // (As `solve` weighs it, without what is only usual.)
            (
                tried.wrong,
                !table.fits_noted(&tried, &deciding),
                tried.incomplete,
                tried.beyond,
                !starts_again,
            )
        };
        against(other) > against(calendar)
    }
}

/// What `solve` found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Numbering {
    /// The first week number of each half.
    pub first: Vec<u32>,
    /// For each break, whether its weeks take numbers.
    pub numbered: Vec<bool>,
    /// Some combination contradicts no row.
    pub fits: bool,
}

/// One combination, and what speaks against it.
#[derive(Clone, Debug)]
struct Try {
    numbered: Vec<bool>,
    first: Vec<u32>,
    /// Rows it contradicts.
    wrong: usize,
    /// The second half neither goes on from the first nor starts again.
    jumps: bool,
    /// Rows whose number comes after the last class.
    beyond: usize,
    /// Halves whose table leaves out the number of a week of classes, between two that it lists.
    /// (How many weeks says nothing: a list of some weeks would give every break a number.)
    incomplete: usize,
}

/// The course's halves and breaks, and the rows to fit them to.
pub(super) struct Table<'a> {
    /// The halves; their `first_week_number` is what is looked for.
    pub halves: &'a [TeachingSegment],
    /// The breaks; `numbered` is what is looked for.
    pub breaks: &'a [CalendarBreak],
    /// The breaks that only the school's calendar gives.
    pub schools: &'a [DateSpan],
    pub rows: &'a [Row],
    /// Break rows without a number.
    pub noted: &'a [NotedBreak],
    /// The words say that the second half is counted from 1 again.
    pub restarts: bool,
}

impl Table<'_> {
    /// The first Monday of half `index`.
    pub(super) fn first_week(&self, index: usize) -> NaiveDate {
        week_one_monday(self.halves[index].first_class)
    }

    /// The last Monday of half `index`, as far as it is known.
    fn last_week(&self, index: usize) -> NaiveDate {
        let next = self.halves.get(index + 1);
        let before_next = next.map(|next| add_days(week_one_monday(next.first_class), -7));
        self.halves[index]
            .last_class
            .map(monday_of)
            .or(before_next)
            .unwrap_or_else(|| add_days(self.first_week(index), 7 * (OPEN_WEEKS - 1)))
    }

    /// The half the week starting `monday` is in.
    pub(super) fn half_of(&self, monday: NaiveDate) -> Option<usize> {
        (0..self.halves.len())
            .rev()
            .find(|index| self.first_week(*index) <= monday)
            .filter(|index| monday <= self.last_week(*index))
    }

    pub(super) fn mondays(&self, index: usize) -> impl Iterator<Item = NaiveDate> + '_ {
        let (first, last) = (self.first_week(index), self.last_week(index));
        let weeks = (days_between(first, last) / 7).clamp(-1, 60);
        (0..=weeks).map(move |week| add_days(first, 7 * week))
    }

    /// Whether `span` takes a whole week of classes: only then does a number depend on it.
    pub(super) fn takes_week(&self, span: &DateSpan) -> bool {
        self.any_week(|monday| makes_break_week(span, monday))
    }

    /// Whether a week of classes is so.
    pub(super) fn any_week(&self, is_so: impl Fn(NaiveDate) -> bool) -> bool {
        (0..self.halves.len()).any(|index| self.mondays(index).any(&is_so))
    }

    /// Whether the weeks a break takes usually have a number all the same: some days of each
    /// have classes ("no classes Wednesday to Friday").
    fn usually_numbered(&self, span: &DateSpan) -> bool {
        let days_off = |monday: NaiveDate| {
            let days = (0..5).map(|day| add_days(monday, day));
            days.filter(|day| self.breaks.iter().any(|b| b.span.contains(*day)))
                .count()
        };
        !self.any_week(|monday| makes_break_week(span, monday) && days_off(monday) > PART_WEEK_DAYS)
    }

    /// The weeks of half `index` with their numbers (the last class left open).
    fn term(&self, tried: &Try, index: usize) -> TermResolution {
        let breaks = self.breaks.iter().zip(&tried.numbered);
        TermResolution {
            teaching: vec![TeachingSegment {
                last_class: None,
                first_week_number: tried.first[index],
                ..self.halves[index].clone()
            }],
            breaks: breaks
                .map(|(b, numbered)| CalendarBreak {
                    numbered: *numbered,
                    kind: b.kind,
                    span: b.span,
                    label: String::new(),
                })
                .collect(),
            ..TermResolution::default()
        }
    }

    /// The rows whose week is stated, with their half.
    fn stated(&self) -> impl Iterator<Item = (usize, &Row, Stated)> {
        self.rows.iter().filter_map(|row| {
            let stated = row.stated?;
            Some((self.half_of(stated.monday)?, row, stated))
        })
    }

    /// The row of the first class itself, when that is on a Saturday: the app counts from the
    /// week after it (`week_one_monday`), so that week has the next number.
    fn first_saturday(&self, index: usize) -> Option<u32> {
        let first = self.halves[index].first_class;
        let same_day = |row: &&Row| row.stated.is_some_and(|stated| stated.on == first);
        let row = self.rows.iter().find(same_day)?;
        (first.weekday() == Weekday::Sat && row.stated?.monday < self.first_week(index))
            .then_some(row.number + 1)
    }

    /// Weeks with a number between the start of half `index` and the week starting `monday`.
    fn weeks_before(&self, numbered: &[bool], index: usize, monday: NaiveDate) -> Option<u32> {
        let mut first = vec![1; self.halves.len()];
        first[index] = 0;
        let from_zero = Try {
            numbered: numbered.to_vec(),
            first,
            wrong: 0,
            jumps: false,
            beyond: 0,
            incomplete: 0,
        };
        teaching_week_on(&self.term(&from_zero, index), monday)
    }

    /// Numbers the first half's first week may have, the usual one first.
    fn first_numbers(&self, numbered: &[bool]) -> Vec<u32> {
        let mut numbers = vec![1];
        if self.rows.is_empty() {
            return numbers;
        }
        if self
            .rows
            .iter()
            .any(|row| row.number == 0 && !row.restarted)
        {
            numbers.push(0);
        }
        numbers.extend(self.first_saturday(0));
        if self.halves[0].first_class.weekday() == Weekday::Sat {
            numbers.push(2);
        }
        let mut suggested = Vec::new();
        for (_, row, stated) in self.stated().filter(|(half, ..)| *half == 0) {
            // Above 1 only where no break could explain the difference.
            let no_break = self
                .mondays(0)
                .take_while(|monday| *monday < stated.monday)
                .all(|monday| {
                    !self
                        .breaks
                        .iter()
                        .any(|b| makes_break_week(&b.span, monday))
                });
            let before = self.weeks_before(numbered, 0, stated.monday);
            if let Some(number) = before.and_then(|before| row.number.checked_sub(before))
                && no_break
                && number > 1
            {
                suggested.push(number);
            }
        }
        numbers.extend(most_frequent(suggested));
        dedup(numbers)
    }

    /// Numbers the second half's first week may have: it goes on, starts again, or the numbers
    /// its rows give it.
    fn second_numbers(&self, numbered: &[bool], goes_on: u32) -> Vec<u32> {
        let mut numbers = vec![goes_on];
        let restarted = self.rows.iter().filter(|row| row.restarted);
        numbers.push(restarted.map(|row| row.number).min().unwrap_or(1));
        numbers.extend(self.first_saturday(1));
        let rows = self.stated().filter(|(half, ..)| *half == 1);
        let suggested = rows.filter_map(|(_, row, stated)| {
            let before = self.weeks_before(numbered, 1, stated.monday)?;
            row.number.checked_sub(before)
        });
        numbers.extend(most_frequent(suggested.collect()));
        dedup(numbers)
    }

    fn judge(&self, mut tried: Try) -> Try {
        let terms: Vec<TermResolution> = (0..self.halves.len())
            .map(|half| self.term(&tried, half))
            .collect();
        let mut first_shown = false;
        for (half, row, stated) in self.stated() {
            let fits = teaching_week_on(&terms[half], stated.monday) == Some(row.number);
            tried.wrong += usize::from(!fits);
            first_shown |= fits && half == 0;
        }
        for half in 0..self.halves.len() {
            let saturday = self.first_saturday(half);
            tried.wrong += usize::from(saturday.is_some_and(|first| first != tried.first[half]));
        }
        // Each half's numbers, and whether each is a break week's.
        let is_break = |monday| {
            self.breaks
                .iter()
                .any(|b| makes_break_week(&b.span, monday))
        };
        let numbers: Vec<Vec<(u32, bool)>> = (0..self.halves.len())
            .map(|half| {
                let weeks = self.mondays(half).filter_map(|monday| {
                    Some((teaching_week_on(&terms[half], monday)?, is_break(monday)))
                });
                weeks.collect()
            })
            .collect();
        let mut listed: Vec<Vec<u32>> = vec![Vec::new(); self.halves.len()];
        for row in self.rows {
            let in_half = |half: usize| {
                let mut weeks = numbers.get(half)?.iter();
                let (_, is_break) = weeks.find(|(number, _)| *number == row.number)?;
                Some((half, *is_break))
            };
            if let Some(stated) = row.stated {
                if let Some(half) = self.half_of(stated.monday) {
                    listed[half].push(row.number);
                }
                continue;
            }
            let week = if row.restarted {
                in_half(1)
            } else {
                in_half(0).or_else(|| in_half(1))
            };
            if let Some((half, _)) = week {
                listed[half].push(row.number);
            }
            let has_break = |half: usize| self.mondays(half).any(is_break);
            match (week, row.week_off) {
                (Some((half, false)), Some(true)) if has_break(half) => tried.wrong += 1,
                (Some((_, true)), Some(false)) => tried.wrong += 1,
                (None, _) if !row.restarted && row.number < tried.first[0] => {
                    let just_before = first_shown && row.number + 1 == tried.first[0];
                    tried.wrong += usize::from(!just_before);
                }
                (None, _) => tried.beyond += 1,
                _ => {}
            }
        }
        for (weeks, listed) in numbers.iter().zip(&listed) {
            let (Some(from), Some(to)) = (listed.iter().min(), listed.iter().max()) else {
                continue;
            };
            let is_missing = |(number, is_break): &(u32, bool)| {
                !is_break && (from..=to).contains(&number) && !listed.contains(number)
            };
            tried.incomplete += usize::from(weeks.iter().any(is_missing));
        }
        tried
    }

    /// Whether `tried` numbers the breaks as the break rows without a number tell.
    fn fits_noted(&self, tried: &Try, deciding: &[usize]) -> bool {
        self.noted.iter().all(|row| {
            let as_told = |index: &usize| tried.numbered[*index] == row.numbered;
            match row.span {
                Some(span) => deciding
                    .iter()
                    .filter(|index| {
                        let own = self.breaks[**index].span;
                        own.start <= span.end && span.start <= own.end
                    })
                    .all(as_told),
                None => deciding.len() != 1 || deciding.iter().all(as_told),
            }
        })
    }

    /// The number the app gives the week starting `monday` in half `index` under `numbering`.
    pub(super) fn counted(
        &self,
        numbering: &Numbering,
        index: usize,
        monday: NaiveDate,
    ) -> Option<u32> {
        let tried = Try {
            numbered: numbering.numbered.clone(),
            first: numbering.first.clone(),
            wrong: 0,
            jumps: false,
            beyond: 0,
            incomplete: 0,
        };
        teaching_week_on(&self.term(&tried, index), monday)
    }

    /// The number of the week starting `monday` under `numbering`, counted back from the first
    /// class ("Week 0: orientation") and on after the last one.
    pub(super) fn number(&self, numbering: &Numbering, monday: NaiveDate) -> Option<u32> {
        let mut halves = (0..self.halves.len()).rev();
        match halves.find(|half| self.first_week(*half) <= monday) {
            Some(half) => self.counted(numbering, half, monday),
            None => {
                let before = days_between(monday, self.first_week(0)) / 7;
                numbering.first[0].checked_sub(u32::try_from(before).ok()?)
            }
        }
    }

    /// `solve`, and for a day off whether it has a number: where a row is about that day.
    pub(super) fn numbers(&self) -> Numbering {
        let mut numbering = self.solve();
        for (numbered, b) in numbering.numbered.iter_mut().zip(self.breaks) {
            if !self.takes_week(&b.span) {
                let about_it = |row: &Row| row.stated.is_some_and(|s| b.span.contains(s.on));
                *numbered = self.rows.iter().any(about_it);
            }
        }
        numbering
    }

    pub(super) fn solve(&self) -> Numbering {
        let (halves, breaks) = (self.halves.len(), self.breaks.len());
        // Breaks whose weeks would take a number.
        let deciding: Vec<usize> = (0..breaks)
            .filter(|index| self.takes_week(&self.breaks[*index].span))
            .collect();
        let usual =
            |index| deciding.contains(&index) && self.usually_numbered(&self.breaks[index].span);
        let plain = Try {
            numbered: (0..breaks).map(usual).collect(),
            first: vec![1; halves],
            wrong: 0,
            jumps: false,
            beyond: 0,
            incomplete: 0,
        };
        let no_rows = self.rows.is_empty();
        let tried_breaks = if no_rows || deciding.len() > MAX_BREAKS {
            &[][..]
        } else {
            &deciding[..]
        };
        let mut all: Vec<Try> = Vec::new();
        for choice in 0..1usize << tried_breaks.len() {
            let mut numbered = plain.numbered.clone();
            for (bit, index) in tried_breaks.iter().enumerate() {
                numbered[*index] = choice >> bit & 1 == 1;
            }
            for first in self.first_numbers(&numbered) {
                let mut tried = Try {
                    numbered: numbered.clone(),
                    ..plain.clone()
                };
                tried.first[0] = first;
                if halves < 2 {
                    all.push(self.judge(tried));
                    continue;
                }
                let first_half = TeachingSegment {
                    first_week_number: first,
                    ..self.halves[0].clone()
                };
                let goes_on = number_after(&first_half, &self.term(&tried, 0).breaks);
                let seconds = if no_rows {
                    vec![if self.restarts { 1 } else { goes_on }]
                } else {
                    self.second_numbers(&numbered, goes_on)
                };
                for second in seconds {
                    let mut tried = tried.clone();
                    tried.first[1] = second;
                    tried.jumps = second > 1 && second != goes_on;
                    all.push(self.judge(tried));
                }
            }
        }
        all.retain(|t| t.first[0] <= 1 || self.proves_first(t));
        let least = all.iter().map(|t| (t.wrong, t.jumps)).min();
        all.retain(|t| Some((t.wrong, t.jumps)) == least);
        let fits = least.is_none_or(|(wrong, _)| wrong == 0);
        if all.iter().any(|t| self.fits_noted(t, tried_breaks)) {
            all.retain(|t| self.fits_noted(t, tried_breaks));
        }
        // Rows beyond the last class, or a number no row has, say little (the reader may have
        // passed over a row), and then the usual way to count decides.
        let unusual = |t: &Try| {
            let breaks = t.numbered.iter().zip(&plain.numbered);
            let restarts = self.restarts && t.first.get(1).is_some_and(|first| *first != 1);
            (restarts, breaks.filter(|(own, usual)| own != usual).count())
        };
        // A number that is skipped is the week off that the outline names, and not the school's.
        let own_with_number = |t: &Try| {
            let own = self.breaks.iter().zip(&t.numbered);
            own.filter(|(b, numbered)| **numbered && !self.schools.contains(&b.span))
                .count()
        };
        let chosen = all
            .iter()
            .min_by_key(|t| (t.incomplete, t.beyond, unusual(t), own_with_number(t)))
            .unwrap_or(&plain);
        Numbering {
            first: chosen.first.clone(),
            numbered: chosen.numbered.clone(),
            fits,
        }
    }

    /// A first week above 1 takes a row of that very week, or two weeks' rows.
    fn proves_first(&self, tried: &Try) -> bool {
        let term = self.term(tried, 0);
        let mut weeks: Vec<NaiveDate> = self
            .stated()
            .filter(|(half, row, stated)| {
                *half == 0 && teaching_week_on(&term, stated.monday) == Some(row.number)
            })
            .map(|(_, _, stated)| stated.monday)
            .collect();
        weeks.sort();
        weeks.dedup();
        self.first_saturday(0).is_some()
            || weeks.first() == Some(&self.first_week(0))
            || weeks.len() > 1
    }
}

/// The numbers that most rows suggest, at most `MAX_SUGGESTED`.
fn most_frequent(suggested: Vec<u32>) -> Vec<u32> {
    let times = |number: &u32| suggested.iter().filter(|other| *other == number).count();
    let mut numbers = dedup(suggested.clone());
    numbers.sort_by_key(|number| std::cmp::Reverse(times(number)));
    numbers.truncate(MAX_SUGGESTED);
    numbers
}

fn dedup(numbers: Vec<u32>) -> Vec<u32> {
    let mut seen = Vec::new();
    for number in numbers {
        if !seen.contains(&number) {
            seen.push(number);
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::BreakKind;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn half(first: &str, last: Option<&str>) -> TeachingSegment {
        TeachingSegment {
            first_class: day(first),
            last_class: last.map(day),
            first_week_number: 1,
        }
    }

    fn weeks_off(start: &str, end: &str) -> CalendarBreak {
        CalendarBreak {
            kind: BreakKind::ReadingWeek,
            span: DateSpan {
                start: day(start),
                end: day(end),
            },
            numbered: false,
            label: String::new(),
        }
    }

    /// A row of classes: its number and its date, if it has one.
    fn row(number: u32, on: Option<&str>) -> Row {
        let on = on.map(day);
        Row {
            number,
            restarted: false,
            stated: on.map(|on| Stated {
                on,
                monday: monday_of(on),
            }),
            week_off: Some(false),
        }
    }

    fn off(row: Row) -> Row {
        Row {
            week_off: Some(true),
            ..row
        }
    }

    const FALL: (&str, Option<&str>) = ("2026-09-08", Some("2026-12-01"));

    /// One fall half with a break (a reading week on October 26, if nothing else is said).
    fn solve_with(span: DateSpan, rows: &[Row], noted: &[NotedBreak]) -> Numbering {
        let table = Table {
            halves: &[half(FALL.0, FALL.1)],
            breaks: &[CalendarBreak {
                span,
                ..weeks_off("2026-10-26", "2026-10-30")
            }],
            schools: &[],
            rows,
            noted,
            restarts: false,
        };
        table.solve()
    }

    fn solve(rows: &[Row], noted: &[NotedBreak]) -> Numbering {
        solve_with(weeks_off("2026-10-26", "2026-10-30").span, rows, noted)
    }

    /// The first number, and whether the break takes one.
    fn found(numbering: &Numbering) -> (u32, bool) {
        (numbering.first[0], numbering.numbered[0])
    }

    /// What the rows say for or against the numbers of a calendar, and what they leave open.
    #[test]
    fn the_rows_say_which_of_two_numberings_is_wrong() {
        let calendar = |halves: &[(u32, TeachingSegment)], numbered| CourseCalendar {
            segments: halves
                .iter()
                .map(|(first_week_number, half)| TeachingSegment {
                    first_week_number: *first_week_number,
                    ..half.clone()
                })
                .collect(),
            breaks: vec![CalendarBreak {
                numbered,
                ..weeks_off("2026-10-26", "2026-10-30")
            }],
            exam_period: None,
            final_exam_on: None,
            weeks: Vec::new(),
        };
        let fall = [(1, half(FALL.0, FALL.1))];
        let (counted, not_counted) = (calendar(&fall, true), calendar(&fall, false));
        let list = |numbers: &[u32]| Said {
            rows: numbers.iter().map(|number| row(*number, None)).collect(),
            ..Said::default()
        };
        // (The break would be week 8. Counted, the last class is in week 13, else in week 12.)
        let dated = Said {
            rows: vec![row(9, Some("2026-11-03"))],
            ..Said::default()
        };
        let noted = Said {
            noted: vec![NotedBreak {
                span: None,
                numbered: true,
            }],
            ..Said::default()
        };
        for says_counted in [dated, noted, list(&[7, 9]), list(&[13])] {
            assert!(says_counted.prefers(&counted, &not_counted));
            assert!(!says_counted.prefers(&not_counted, &counted));
        }
        assert!(list(&[8]).prefers(&not_counted, &counted));
        // Some weeks of many, and nothing at all.
        for open in [list(&[3, 6, 11]), list(&[]), list(&[2, 3])] {
            assert!(!open.prefers(&counted, &not_counted));
            assert!(!open.prefers(&not_counted, &counted));
        }
        // "The winter starts again at week 1."
        let winter = || half("2027-01-11", Some("2027-04-09"));
        let year = |second| calendar(&[fall[0].clone(), (second, winter())], false);
        let again = |restarts| Said {
            restarts,
            ..Said::default()
        };
        assert!(again(true).prefers(&year(1), &year(13)));
        assert!(!again(true).prefers(&year(13), &year(1)));
        assert!(!again(false).prefers(&year(1), &year(13)));
    }

    #[test]
    fn rows_on_both_sides_of_a_break_tell_whether_it_has_a_number() {
        let before = row(7, Some("2026-10-20"));
        let next = |number| row(number, Some("2026-11-03"));
        assert_eq!(found(&solve(&[before, next(8)], &[])), (1, false));
        assert_eq!(found(&solve(&[before, next(9)], &[])), (1, true));
        // From one side: the first class is week 1 unless a row shows otherwise.
        assert_eq!(found(&solve(&[next(9)], &[])), (1, true));
        assert_eq!(found(&solve(&[next(8)], &[])), (1, false));
    }

    #[test]
    fn a_week_off_usually_has_no_number_and_a_part_of_a_week_has_one() {
        let days = |start: &str, end: &str| weeks_off(start, end).span;
        for rows in [&[][..], &[row(7, Some("2026-10-20"))]] {
            let week = solve_with(days("2026-10-26", "2026-10-30"), rows, &[]);
            assert_eq!(found(&week), (1, false));
            let part = solve_with(days("2026-10-28", "2026-10-30"), rows, &[]);
            assert_eq!(found(&part), (1, true));
        }
        // Not where the rows say otherwise.
        let next = [row(8, Some("2026-11-03"))];
        let part = solve_with(days("2026-10-28", "2026-10-30"), &next, &[]);
        assert_eq!(found(&part), (1, false));
    }

    #[test]
    fn a_row_without_a_date_tells_by_its_number() {
        let seven = row(7, Some("2026-10-20"));
        let eight = row(8, None);
        // Week 8 is off, or has classes.
        assert_eq!(found(&solve(&[seven, off(eight)], &[])), (1, true));
        assert_eq!(found(&solve(&[seven, eight], &[])), (1, false));
    }

    #[test]
    fn a_break_row_without_a_number_tells_by_the_rows_around_it() {
        let rows = [row(1, None), row(2, None)];
        let noted = |numbered| NotedBreak {
            span: Some(weeks_off("2026-10-26", "2026-10-30").span),
            numbered,
        };
        assert_eq!(found(&solve(&rows, &[noted(false)])), (1, false));
        assert_eq!(found(&solve(&rows, &[noted(true)])), (1, true));
    }

    #[test]
    fn the_first_week_is_0_only_where_the_table_has_a_week_0() {
        let late = [row(1, Some("2026-09-15")), row(2, Some("2026-09-22"))];
        let numbering = solve(&late, &[]);
        assert_eq!(numbering.first, [1]);
        assert!(!numbering.fits);
        let with_zero = [&[row(0, None)][..], &late].concat();
        let numbering = solve(&with_zero, &[]);
        assert_eq!(numbering.first, [0]);
        assert!(numbering.fits);
    }

    /// However many numbers a hostile table gives its weeks, few are tried, and the one that most
    /// rows have is among them.
    #[test]
    fn only_a_few_numbers_are_tried() {
        let halves = [
            half("2026-09-08", Some("2026-12-08")),
            half("2027-01-12", Some("2027-04-06")),
        ];
        let every = |on: &'static str| (1..=40).map(move |number| row(number, Some(on)));
        let mut rows: Vec<Row> = every("2026-09-08").chain(every("2027-01-12")).collect();
        rows.extend([row(8, Some("2026-09-15")), row(21, Some("2027-01-19"))]);
        let table = Table {
            halves: &halves,
            breaks: &[],
            schools: &[],
            rows: &rows,
            noted: &[],
            restarts: false,
        };
        let first = table.first_numbers(&[]);
        assert!(first.len() <= 4 + MAX_SUGGESTED, "{first:?}");
        assert!(first.contains(&7));
        let second = table.second_numbers(&[], 1);
        assert!(second.len() <= 4 + MAX_SUGGESTED, "{second:?}");
        assert!(second.contains(&20));
        assert!(!table.solve().fits);
    }

    /// "Week 0: orientation" without a date, above a table that shows Week 1 for the first class.
    #[test]
    fn a_week_before_the_first_one_may_stand_above_the_dated_rows() {
        let dated = [row(1, Some("2026-09-08")), row(2, Some("2026-09-15"))];
        let numbering = solve(&[&[row(0, None)][..], &dated].concat(), &[]);
        assert_eq!(numbering.first, [1]);
        assert!(numbering.fits);
        // Two weeks before it are too many.
        let third = [row(3, Some("2026-09-08")), row(4, Some("2026-09-15"))];
        assert!(solve(&[&[row(2, None)][..], &third].concat(), &[]).fits);
        assert!(!solve(&[&[row(1, None)][..], &third].concat(), &[]).fits);
        // Without a date on any row, the first of them is the first week.
        assert_eq!(solve(&[row(0, None), row(1, None)], &[]).first, [0]);
    }

    #[test]
    fn a_day_off_has_the_number_of_a_row_about_it() {
        let numbered = |on: &str| {
            let table = Table {
                halves: &[half(FALL.0, FALL.1)],
                breaks: &[weeks_off("2026-10-13", "2026-10-13")],
                schools: &[],
                rows: &[off(row(6, Some(on)))],
                noted: &[],
                restarts: false,
            };
            table.numbers().numbered
        };
        assert_eq!(numbered("2026-10-13"), [true]);
        assert_eq!(numbered("2026-10-20"), [false]);
    }

    #[test]
    fn a_first_week_above_1_takes_its_own_row_or_two_weeks_rows() {
        let first = |rows: &[Row]| solve(rows, &[]).first[0];
        assert_eq!(first(&[row(2, Some("2026-09-08"))]), 2);
        let two = [row(4, Some("2026-09-22")), row(5, Some("2026-09-29"))];
        assert_eq!(first(&two), 2);
        // One date that may be wrong would move the whole term.
        assert_eq!(first(&two[..1]), 1);
    }

    #[test]
    fn rows_that_contradict_each_other_fit_nothing() {
        let rows = [
            row(1, Some("2026-09-08")),
            row(4, Some("2026-09-22")),
            row(5, Some("2026-10-06")),
        ];
        assert!(!solve(&rows, &[]).fits);
    }

    #[test]
    fn a_second_half_goes_on_or_starts_again_as_its_rows_say() {
        let halves = [
            half("2026-09-08", Some("2026-12-01")),
            half("2027-01-12", Some("2027-04-06")),
        ];
        let breaks = [weeks_off("2026-10-26", "2026-10-30")];
        let solve_as = |restarts: bool, rows: &[Row]| {
            let table = Table {
                halves: &halves,
                breaks: &breaks,
                schools: &[],
                rows,
                noted: &[],
                restarts,
            };
            let numbering = table.solve();
            (
                numbering.first.clone(),
                numbering.numbered[0],
                numbering.fits,
            )
        };
        let solve = |rows: &[Row]| solve_as(false, rows);
        // Thirteen calendar weeks, one of them off: the second half starts at 13.
        assert_eq!(solve(&[]), (vec![1, 13], false, true));
        let winter = |number| row(number, Some("2027-01-12"));
        assert_eq!(solve(&[winter(13)]), (vec![1, 13], false, true));
        // One number more: the reading week has it.
        assert_eq!(solve(&[winter(14)]), (vec![1, 14], true, true));
        let again = Row {
            restarted: true,
            ..winter(1)
        };
        assert_eq!(solve(&[again]).0, [1, 1]);
        // By the words alone, unless the rows say otherwise.
        assert_eq!(solve_as(true, &[]).0, [1, 1]);
        assert_eq!(solve_as(true, &[row(2, Some("2026-09-15"))]).0, [1, 1]);
        assert_eq!(solve_as(true, &[winter(13)]).0, [1, 13]);
    }

    #[test]
    fn a_saturday_courses_first_day_is_counted_with_the_next_week() {
        let table = Table {
            halves: &[half("2026-09-12", Some("2026-11-14"))],
            breaks: &[],
            schools: &[],
            rows: &[row(1, Some("2026-09-12")), row(2, Some("2026-09-19"))],
            noted: &[],
            restarts: false,
        };
        let numbering = table.solve();
        assert_eq!(numbering.first, [2]);
        assert!(numbering.fits);
        assert_eq!(
            table.counted(&numbering, 0, day("2026-09-14")),
            Some(2),
            "the week of the second Saturday"
        );
    }
}
