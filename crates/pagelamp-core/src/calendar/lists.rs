//! Which of the lists of dated rows in a course's materials is its schedule (docs/design/
//! v0.3-course-calendar.md §7.2). An outline may have a list of deadlines, labs or quizzes beside
//! it, whose weeks have numbers and days too. The first and the last class come from the schedule
//! alone. Which list that is, its shape decides: how many weeks it has and how its rows look, not
//! what they are about, because no list of words knows every "Poster" and "Case study".

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;

use super::extraction::WeekKind;
use super::forms::{self, Work};
use super::validate::{MIN_RUN_WEEKS, ValidWeek};
use super::wording;
use crate::dates::parse::{NumericOrder, dates_in};
use crate::dates::{days_between, monday_of};

/// A list with fewer weeks is no schedule, unless there is nothing else.
const MIN_WEEKS: usize = 4;

/// Where a row stands in its material, and how it looks there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPlace {
    look: Look,
    /// So many lines come before it, and so many are its own.
    line: usize,
    lines: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Look {
    /// A table's, under these headings (if any); `one_a_line` when each cell has a line.
    Cells {
        headings: Option<Vec<String>>,
        one_a_line: bool,
    },
    /// A line of its own, after this mark of a list (if any). With the date before the number:
    /// "Dec 4 (week 13): …".
    Line { mark: Option<char>, day_first: bool },
}

impl RowPlace {
    /// The place of a row with these words, after the text `before` it.
    pub(super) fn of(before: &str, words: &str, order: Option<NumericOrder>) -> RowPlace {
        // (A quote may start in the middle of its line.)
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        let opening = &before[line_start..];
        let words = words.trim_matches('\n');
        let one_a_line = words.trim().contains('\n');
        let look = if one_a_line || opening.contains(['|', '\t']) || words.contains(['|', '\t']) {
            Look::Cells {
                headings: wording::headings(before),
                one_a_line,
            }
        } else {
            let start = [opening, words].concat();
            let mut chars = start.trim_start().chars();
            let mark = chars.next().filter(|c| "-*+•·".contains(*c));
            Look::Line {
                mark: mark.filter(|_| chars.next().is_some_and(char::is_whitespace)),
                day_first: dates_in(&start, order).first().is_some_and(|day| {
                    !start[..day.range.start].chars().any(char::is_alphanumeric)
                }),
            }
        };
        RowPlace {
            look,
            line: before[..line_start].lines().count(),
            lines: words.lines().count().max(1),
        }
    }

    /// How many lines stand between the row and the one at `next`.
    fn lines_to(&self, next: &RowPlace) -> usize {
        next.line.saturating_sub(self.line + self.lines)
    }

    /// A list of points, or of days: more often something beside the schedule than the schedule.
    fn is_side_form(&self) -> bool {
        match &self.look {
            Look::Cells { .. } => false,
            Look::Line { mark, day_first } => mark.is_some() || *day_first,
        }
    }

    /// Whether it stands in a table that may list something else than classes, by its headings.
    fn may_be_work(&self) -> bool {
        match &self.look {
            Look::Cells { headings, .. } => headings.as_deref().is_some_and(wording::may_list_work),
            Look::Line { .. } => false,
        }
    }

    /// Whether the row is one of a table, and of one with a line for each cell.
    pub(super) fn is_cells(&self) -> bool {
        matches!(self.look, Look::Cells { .. })
    }

    pub(super) fn has_cell_a_line(&self) -> bool {
        matches!(
            self.look,
            Look::Cells {
                one_a_line: true,
                ..
            }
        )
    }
}

/// What the rows say about the first and the last class, when two lists may be the schedule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unclear {
    /// They start on different days.
    pub first: bool,
    /// They end on different days.
    pub last: bool,
}

/// Rows that stand in one list.
struct List<'a> {
    rows: Vec<&'a ValidWeek>,
    /// Its rows among those that were given.
    at: Vec<usize>,
}

/// The day a row gives for itself.
fn own_day(row: &ValidWeek) -> Option<NaiveDate> {
    row.starts_on
        .filter(|_| row.own_date && !row.evidence.derived)
}

impl<'a> List<'a> {
    fn place(&self) -> Option<&'a RowPlace> {
        self.rows[0].place.as_ref()
    }

    fn days(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        self.rows.iter().filter_map(|row| own_day(row))
    }

    fn first_day(&self) -> Option<NaiveDate> {
        self.days().min()
    }

    fn last_day(&self) -> Option<NaiveDate> {
        self.days().max()
    }

    /// How many weeks its rows number.
    fn weeks(&self) -> usize {
        self.weeks_where(|_| true)
    }

    fn weeks_where(&self, is_so: impl Fn(&ValidWeek) -> bool) -> usize {
        let weeks = self.rows.iter().filter(|row| is_so(row));
        weeks.map(|row| row.week).collect::<BTreeSet<_>>().len()
    }

    /// Whether most of its weeks have a class: a row that is neither work nor perhaps some.
    fn has_classes(&self) -> bool {
        let sure = |row: &ValidWeek| row.kind != WeekKind::Break && row.work == Work::No;
        let sure = self.weeks_where(sure);
        sure * 2 > self.weeks_where(|row| row.kind != WeekKind::Break)
    }

    fn is_side_form(&self) -> bool {
        self.place().is_some_and(RowPlace::is_side_form)
    }

    fn may_be_work(&self) -> bool {
        self.place().is_some_and(RowPlace::may_be_work)
    }

    /// Whether its days are the class's days of the week, but for a few.
    fn is_on(&self, weekdays: &[Weekday]) -> bool {
        let others = |day: &NaiveDate| !weekdays.contains(&day.weekday());
        self.days().filter(others).count() * 4 <= self.days().count()
    }

    /// Whether most of its rows begin with the same word beside their number and day: "Poster 1"
    /// to "Poster 12" are things to do, and a schedule seldom says the same every week.
    fn has_items(&self) -> bool {
        let mut words: HashMap<String, usize> = HashMap::new();
        let rows = self.rows.iter().filter(|row| row.kind != WeekKind::Break);
        for row in rows.clone() {
            if let Some(word) = first_word(row) {
                *words.entry(word).or_default() += 1;
            }
        }
        words.into_values().max().unwrap_or(0) * 4 >= rows.count() * 3
    }

    /// Whether `other` is rather something beside the schedule than this list, by their looks.
    fn looks_more_like_it(&self, other: &List<'_>) -> bool {
        let form = other.is_side_form().cmp(&self.is_side_form());
        let words = other.has_items().cmp(&self.has_items());
        form.then(words).is_gt() && form.is_ge() && words.is_ge()
    }

    /// Whether `row`, the next one that looks like these, goes on with the list: its number and
    /// its day aren't before the last ones. One row more than a week has elsewhere, with more
    /// lines before it than between the others, is another list's, unless the text names its
    /// weekday as one of the class's.
    fn goes_on_with(&self, row: &ValidWeek, weekdays: &[Weekday]) -> bool {
        let last = self.rows[self.rows.len() - 1];
        let in_order = row.week >= last.week
            && own_day(row)
                .zip(self.last_day())
                .is_none_or(|(day, last)| day >= last);
        let between = |a: &ValidWeek, b: &ValidWeek| {
            let places = a.place.as_ref().zip(b.place.as_ref());
            places.map_or(0, |(a, b)| a.lines_to(b))
        };
        let in_week = |week: u32| self.rows.iter().filter(|row| row.week == week).count();
        let another = || {
            let pairs = self.rows.windows(2);
            let usual = pairs.map(|pair| between(pair[0], pair[1])).max();
            let others = self.rows.iter().filter(|other| other.week != row.week);
            let most = others.map(|other| in_week(other.week)).max();
            !own_day(row).is_some_and(|day| weekdays.contains(&day.weekday()))
                && usual.is_some_and(|usual| between(last, row) > usual)
                && most.is_some_and(|most| in_week(row.week) >= most)
        };
        in_order && !another()
    }

    /// Whether the list, whose days are after or before the others', is part of the schedule with
    /// them: it has several weeks, or its numbers go on from theirs.
    fn goes_on_after(&self, others: &[&List<'_>]) -> bool {
        let is_line = matches!(
            self.place().map(|place| &place.look),
            Some(Look::Line { .. })
        );
        let ends = |list: &List<'_>| {
            let weeks = || list.rows.iter().map(|row| row.week);
            weeks().min().zip(weeks().max())
        };
        let own = ends(self);
        let mut next = others.iter().filter_map(|other| ends(other).zip(own));
        self.weeks() >= MIN_WEEKS
            || is_line && next.any(|((from, to), own)| own.0 == to + 1 || own.1 + 1 == from)
    }

    /// Whether the list's days are all after the others', or all before them.
    fn is_outside(&self, others: &[&List<'_>]) -> bool {
        let Some((first, last)) = self.first_day().zip(self.last_day()) else {
            return false;
        };
        let mut spans = others
            .iter()
            .filter_map(|list| list.first_day().zip(list.last_day()));
        spans.all(|(from, to)| to < first || last < from)
    }
}

/// Whether the rows of a list are work of every week: "Exercise 1" to "Exercise 12" is what the
/// class does. A list of deadlines leaves out weeks, or says "due".
pub(super) fn is_practice(rows: &[&ValidWeek]) -> bool {
    let is_break = |row: &ValidWeek| row.kind == WeekKind::Break || row.week_off == Some(true);
    let is_work =
        |row: &ValidWeek| row.work == Work::Only && !forms::says_due(&row.evidence.words());
    let gap = |pair: &[&ValidWeek]| pair[1].week > pair[0].week + 1;
    let many = rows.iter().filter(|row| is_work(row)).count() >= MIN_RUN_WEEKS as usize;
    let all = rows.iter().all(|row| is_work(row) || is_break(row));
    many && all && !rows.windows(2).any(gap)
}

/// What a row says beside its week's number and its day, from its first word on.
fn own_words(row: &ValidWeek) -> Option<String> {
    let mut words = row.evidence.words();
    for day in dates_in(&words.clone(), None).iter().rev() {
        words.replace_range(day.range.clone(), " ");
    }
    let mut starts = words.split(|c: char| !c.is_alphabetic());
    let start = starts.find(|word| {
        let word = word.to_lowercase();
        !word.is_empty() && !["week", "wk", "semaine", "woche", "第", "周", "週"].contains(&&*word)
    });
    let at = start?.as_ptr() as usize - words.as_ptr() as usize;
    Some(words[at..].to_lowercase())
}

/// The first of these words.
fn first_word(row: &ValidWeek) -> Option<String> {
    let words = own_words(row)?;
    let end = words.find(|c: char| !c.is_alphabetic());
    Some(words[..end.unwrap_or(words.len())].to_string())
}

/// Whether a row begins with a name and its number: "Quiz 1", "Lab report 5", "小测2".
pub(super) fn names_item(row: &ValidWeek) -> bool {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\p{L}+(?:\s+\p{L}+)?\s*\d{1,2}(?:\D|$)").expect("valid list regex")
    });
    own_words(row).is_some_and(|words| ITEM.is_match(&words))
}

/// The lists that the rows stand in: of one material, in one form, in the order of the text,
/// their numbers and days going up.
fn lists<'a>(rows: &[&'a ValidWeek], weekdays: &[Weekday]) -> Vec<List<'a>> {
    let mut lists: Vec<List<'a>> = Vec::new();
    let mut places: Vec<(&str, Option<&RowPlace>, usize)> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        places.push((&row.evidence.material_id, row.place.as_ref(), at));
    }
    // (A row that isn't found in its material stays where its reader put it.)
    places.sort_by_key(|(material, place, at)| (*material, place.map(|place| place.line), *at));
    // Several readers give the same row: the first one's says where it belongs.
    let mut again: Vec<(usize, usize)> = Vec::new();
    let mut looks: Vec<(&str, Option<&Look>, Vec<usize>)> = Vec::new();
    for (index, (material, place, at)) in places.iter().enumerate() {
        let same = |(other, its, _): &&(&str, Option<&RowPlace>, usize)| {
            *other == *material && place.is_some() && its.map(|p| p.line) == place.map(|p| p.line)
        };
        if let Some((_, _, first)) = places[..index].iter().rev().take_while(same).last() {
            again.push((*at, *first));
            continue;
        }
        let look = place.map(|place| &place.look);
        match looks
            .iter_mut()
            .find(|(of, its, _)| of == material && *its == look)
        {
            Some((.., all)) => all.push(*at),
            None => looks.push((material, look, vec![*at])),
        }
    }
    for (.., mut all) in looks {
        // A page that shows the latest week first.
        let pairs = all.windows(2).map(|pair| (rows[pair[0]], rows[pair[1]]));
        let (down, up): (Vec<_>, Vec<_>) = pairs
            .filter(|(a, b)| a.week != b.week)
            .partition(|(a, b)| a.week > b.week);
        if down.len() > up.len() {
            all.reverse();
        }
        let first = lists.len();
        for at in all {
            match lists[first..].last_mut() {
                Some(list) if list.goes_on_with(rows[at], weekdays) => {
                    list.rows.push(rows[at]);
                    list.at.push(at);
                }
                _ => lists.push(List {
                    rows: vec![rows[at]],
                    at: vec![at],
                }),
            }
        }
    }
    for (at, first) in again {
        if let Some(list) = lists.iter_mut().find(|list| list.at.contains(&first)) {
            list.at.push(at);
        }
    }
    lists
}

/// For each of `rows` whether it stands in a list beside the schedule, and whether it isn't clear
/// which list that is. The text may say on which `weekdays` the class meets, and which days are
/// the first and the last class (`stated`).
pub(super) fn beside(
    rows: &[&ValidWeek],
    weekdays: &[Weekday],
    stated: [Option<NaiveDate>; 2],
) -> (Vec<bool>, Unclear) {
    let mut beside = vec![false; rows.len()];
    let lists = lists(rows, weekdays);
    let (mut dated, undated): (Vec<&List<'_>>, Vec<&List<'_>>) =
        lists.iter().partition(|list| list.first_day().is_some());
    let mut leave = |list: &List<'_>| list.at.iter().for_each(|at| beside[*at] = true);
    // Points with a number and a day, but too few of them. And the tutorials of some weeks, where
    // the schedule itself has no days.
    let has_more_weeks = |list: &List<'_>| {
        let mut others = undated.iter().filter(|other| !other.may_be_work());
        others.any(|other| other.weeks() >= list.weeks().max(MIN_WEEKS))
    };
    let is_short = |list: &List<'_>| list.is_side_form() && list.weeks() < MIN_WEEKS;
    let steps_back = |list: &List<'_>| list.may_be_work() && has_more_weeks(list);
    // Not the only table that gives any day: then the student is asked about its ends.
    let stays =
        |list: &&List<'_>| !is_short(list) && !steps_back(list) && list.weeks() >= MIN_WEEKS;
    let has_days = |list: &List<'_>| list.rows.iter().any(|row| row.starts_on.is_some());
    let has_others = stated.iter().all(Option::is_some)
        || dated.iter().any(stays)
        || undated.iter().any(|list| has_days(list));
    dated.retain(|list| {
        let is_beside = is_short(list) || has_others && steps_back(list);
        if is_beside {
            leave(list);
        }
        !is_beside
    });
    // The longest list is the schedule: first among those with classes, or with exercises every
    // week where the others are much shorter.
    let with_classes = dated.iter().filter(|list| list.has_classes());
    let longest = with_classes.map(|list| list.weeks()).max().unwrap_or(0);
    dated.sort_by_key(|list| {
        let practice = || longest * 3 < list.weeks() * 2 && is_practice(&list.rows);
        let rank = (list.has_classes() || practice(), list.weeks());
        (std::cmp::Reverse(rank), list.at[0])
    });
    if dated.first().is_none_or(|list| list.weeks() < MIN_WEEKS) {
        return (beside, Unclear::default());
    }
    // What the text says of the classes goes before what a list looks like.
    let is_on = |list: &List<'_>| weekdays.is_empty() || list.is_on(weekdays);
    let is_stated = |list: &List<'_>| {
        let ends = [list.first_day(), list.last_day()];
        let mut ends = ends.iter().zip(&stated);
        ends.any(|(day, stated)| stated.is_some() && day == stated)
    };
    let is_rather = |list: &List<'_>, other: &List<'_>| {
        let said = (is_on(list), is_stated(list)).cmp(&(is_on(other), is_stated(other)));
        said.is_gt() || said.is_eq() && list.looks_more_like_it(other)
    };
    // About as long as another: not shorter by more than a third.
    let is_near = |list: &List<'_>, other: &List<'_>| list.weeks() * 3 >= other.weeks() * 2;
    let mut main = 0;
    for at in 1..dated.len() {
        let list = dated[at];
        if list.has_classes() && is_near(list, dated[0]) && is_rather(list, dated[main]) {
            main = at;
        }
    }
    let main = dated.remove(main);
    let mut schedule: Vec<&List<'_>> = vec![main];
    let mut unclear = Unclear::default();
    if main.may_be_work() {
        unclear.first = true;
        unclear.last = true;
    }
    for list in dated {
        if list.is_outside(&schedule) {
            if list.goes_on_after(&schedule) {
                schedule.push(list);
                continue;
            }
            // A few rows in another table, all after the last class or before the first one.
            if list.has_classes() && !list.is_side_form() && is_on(list) {
                let after = list.first_day() > main.last_day();
                unclear.last |= after;
                unclear.first |= !after;
            }
            leave(list);
            continue;
        }
        // The part of the schedule that it stands beside.
        let overlaps = |part: &&&List<'_>| !list.is_outside(&[part]);
        let part = schedule.iter().find(overlaps).copied().unwrap_or(main);
        let week = |day: Option<NaiveDate>| day.map(monday_of);
        let (from, to) = (week(part.first_day()), week(part.last_day()));
        let within = list.weeks_where(|row| {
            let monday = own_day(row).map(monday_of);
            monday.is_none() || (from <= monday && monday <= to)
        });
        let are_days = !weekdays.is_empty() && is_on(list) && is_on(part);
        if are_days && list.has_classes() && within >= MIN_WEEKS {
            // One list for each day of the week on which the class meets.
            schedule.push(list);
            continue;
        }
        let is_clear = within * 3 < part.weeks() * 2
            || part.has_classes() && !list.has_classes() && within * 2 <= part.weeks() * 3
            || is_rather(part, list);
        if is_clear {
            leave(list);
            continue;
        }
        let starts = list.first_day() != part.first_day() && week(list.first_day()) <= from;
        let ends = list.last_day() != part.last_day() && week(list.last_day()) >= to;
        let mut others = schedule.iter();
        unclear.first |= starts && others.all(|other| other.first_day() >= part.first_day());
        let mut others = schedule.iter();
        unclear.last |= ends && others.all(|other| other.last_day() <= part.last_day());
    }
    // A schedule without any dates, and a short list of something with some.
    let numbers = schedule.iter().flat_map(|list| &list.rows);
    let numbers: BTreeSet<u32> = numbers.map(|row| row.week).collect();
    if undated.iter().any(|list| list.weeks() > numbers.len() * 2) {
        unclear.first = true;
        unclear.last = true;
    }
    (beside, unclear)
}

/// Counts the halves again without the rows beside the schedule: a single "Dec 9 (week 14): …"
/// above it makes no second half of the whole table. (`Tables::list` counts them in the reader's
/// order, before it's known what the lists are.)
pub(super) fn count_halves(rows: &mut [ValidWeek]) {
    let aside: BTreeSet<String> = rows
        .iter()
        .filter(|row| row.beside)
        .map(|row| row.evidence.material_id.clone())
        .collect();
    for material in aside {
        let of = |row: &&mut ValidWeek| row.evidence.material_id == material;
        let (beside, mut schedule): (Vec<_>, Vec<_>) =
            rows.iter_mut().filter(of).partition(|row| row.beside);
        if schedule.iter().any(|row| row.place.is_none()) {
            continue;
        }
        schedule.sort_by_key(|row| row.place.as_ref().map(|place| place.line));
        let (mut run, mut before, mut last) = (0, 0, None);
        let mut starts: Vec<NaiveDate> = Vec::new();
        for row in schedule {
            let day = own_day(row);
            let is_later = day
                .zip(last)
                .is_none_or(|(day, last)| (1..=186).contains(&days_between(last, day)));
            if row.week <= 1 && before >= MIN_RUN_WEEKS && is_later {
                run += 1;
            }
            (before, last, row.run) = (row.week, day.or(last), run);
            if let Some(day) = day.filter(|_| starts.len() == run as usize) {
                starts.push(day);
            }
        }
        for row in beside {
            let day = own_day(row);
            let halves = starts.iter().skip(1);
            let half = halves.filter(|start| day.is_some_and(|day| **start <= day));
            row.run = u32::try_from(half.count()).unwrap_or(0);
        }
    }
}
