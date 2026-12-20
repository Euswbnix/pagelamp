//! Which of the lists of dated rows in a course's materials is its schedule (docs/design/
//! v0.3-course-calendar.md §7.2). An outline may have a list of deadlines, labs or quizzes beside
//! it, whose weeks have numbers and days too. The first and the last class come from the schedule
//! alone. What a list is called says first which one that is, where another one may be it. Then its
//! shape decides, how many weeks it has and how its rows look, because no list of words knows every
//! "Poster" and "Case study".

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;

use super::extraction::WeekKind;
use super::forms::{self, Work};
use super::proof::WeekMark;
use super::validate::{MIN_RUN_WEEKS, ValidWeek};
use super::wording;
use crate::dates::parse::{NumericOrder, dates_in};
use crate::dates::{add_days, days_between, monday_of};

/// A list with fewer weeks is no schedule, unless there is nothing else.
const MIN_WEEKS: usize = 4;
/// More days than this between two classes are the winter break of a full year.
const HALVES_APART_DAYS: i64 = 28;
/// So many lines between a list and its last row, and the row may be something else.
const FAR_LINES: usize = 3;

/// Where a row stands in its material, and how it looks there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPlace {
    look: Look,
    /// So many lines come before it, and so many are its own.
    line: usize,
    lines: usize,
    /// The line above it, or above its table's headings, when that is no row.
    above: Option<String>,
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
            above: wording::line_above(&before[..line_start]).map(str::to_string),
        }
    }

    fn headings(&self) -> Option<&[String]> {
        match &self.look {
            Look::Cells { headings, .. } => headings.as_deref(),
            Look::Line { .. } => None,
        }
    }

    /// Whether the rows of both stand in tables with the same columns, but for one heading that
    /// `is_same` finds no different.
    fn has_columns_of(&self, other: &RowPlace, is_same: impl Fn(&str, &str) -> bool) -> bool {
        let Some((own, its)) = self.headings().zip(other.headings()) else {
            return false;
        };
        let others = own.iter().zip(its).filter(|(own, its)| own != its);
        let others: Vec<_> = others.collect();
        own.len() == its.len()
            && self.has_cell_a_line() == other.has_cell_a_line()
            && others.len() <= 1
            && others.iter().all(|(own, its)| is_same(own, its))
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
        self.headings().is_some_and(wording::may_list_work)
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

/// What the rows leave open: another list, or a row or a line outside the schedule, may have
/// the class that comes first or last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unclear {
    /// Of each half of a full year.
    pub first: [bool; 2],
    /// Of the course.
    pub last: bool,
}

impl Unclear {
    pub(super) fn or(self, other: Unclear) -> Unclear {
        let [first, second] = self.first;
        Unclear {
            first: [first || other.first[0], second || other.first[1]],
            last: self.last || other.last,
        }
    }
}

/// What the text says of the classes beside their rows.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Said<'a> {
    pub weekdays: &'a [Weekday],
    /// The days of the first and the last class.
    pub stated: [Option<NaiveDate>; 2],
    /// The day on which the final exams begin.
    pub exams: Option<NaiveDate>,
    pub marks: &'a [WeekMark],
}

/// Rows that stand in one list.
#[derive(Default)]
struct List<'a> {
    rows: Vec<&'a ValidWeek>,
    /// Its rows among those that were given.
    at: Vec<usize>,
    /// Its latest day, the most lines between two of its rows, and how many rows its last week
    /// has, and at most one before that.
    until: Option<NaiveDate>,
    usual: Option<usize>,
    in_last_week: usize,
    in_a_week: usize,
    /// It is one row that stands far below the list it looks like.
    is_apart: bool,
}

/// How many lines stand between two rows.
fn between(one: &ValidWeek, next: &ValidWeek) -> usize {
    let places = one.place.as_ref().zip(next.place.as_ref());
    places.map_or(0, |(one, next)| one.lines_to(next))
}

/// The day a row gives for itself.
fn own_day(row: &ValidWeek) -> Option<NaiveDate> {
    row.starts_on
        .filter(|_| row.own_date && !row.evidence.derived)
}

impl<'a> List<'a> {
    fn of(row: &'a ValidWeek, at: usize) -> List<'a> {
        let mut list = List::default();
        list.push(row, at);
        list
    }

    fn push(&mut self, row: &'a ValidWeek, at: usize) {
        if let Some(last) = self.rows.last() {
            self.usual = self.usual.max(Some(between(last, row)));
            if last.week != row.week {
                self.in_a_week = self.in_a_week.max(self.in_last_week);
                self.in_last_week = 0;
            }
        }
        self.in_last_week += 1;
        self.until = self.until.max(own_day(row));
        self.rows.push(row);
        self.at.push(at);
    }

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

    /// Whether its days are the class's days of the week, but for a few, or the text names none.
    fn is_on(&self, weekdays: &[Weekday]) -> bool {
        let others = |day: &NaiveDate| !weekdays.contains(&day.weekday());
        weekdays.is_empty() || self.days().filter(others).count() * 4 <= self.days().count()
    }

    /// Whether most of its rows begin with the same word beside their number and day: "Poster 1"
    /// to "Poster 12" are things to do, and a schedule seldom says the same every week, but for
    /// what a class is called.
    fn has_items(&self) -> bool {
        let mut words: HashMap<String, usize> = HashMap::new();
        let rows = self.rows.iter().filter(|row| row.kind != WeekKind::Break);
        for row in rows.clone() {
            let is_class = |word: &str| wording::names_class(word) || wording::is_weekday(word);
            if let Some(word) = first_word(row).filter(|word| !is_class(word)) {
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

    /// The line above it: its title, or what stands before it.
    fn above(&self) -> Option<&'a str> {
        let places = self.rows.iter().filter_map(|row| row.place.as_ref());
        places.min_by_key(|place| place.line)?.above.as_deref()
    }

    fn title(&self) -> Option<&'a str> {
        self.above().filter(|line| wording::is_title(line))
    }

    /// Whether it has a name that says more than that these are the classes: "Guest speakers".
    fn has_name_of_its_own(&self) -> bool {
        self.is_called(|name| !name.is_empty() && !wording::names_only_classes(name))
    }

    /// Whether its title or its headings are so.
    fn is_called(&self, names: impl Fn(&str) -> bool) -> bool {
        let title = self.title();
        let headings = self.place().and_then(RowPlace::headings);
        title.is_some_and(&names)
            || headings.is_some_and(|headings| names(&wording::own_headings(headings)))
    }

    /// Whether it is called something beside the classes, or most of its rows are: "Labs".
    fn is_something_else(&self) -> bool {
        self.is_called(wording::names_something_else) || self.has_mostly(names_something_else)
    }

    fn has_mostly(&self, is_so: impl Fn(&ValidWeek) -> bool) -> bool {
        self.rows.iter().filter(|row| is_so(row)).count() * 4 >= self.rows.len() * 3
    }

    /// Whether nothing of it is a class: by its name, or as its rows are work, are due, or are
    /// the items of a series. One that is due may still be one ("Conclusion, paper due").
    fn is_no_class(&self, series: &HashMap<String, BTreeSet<u32>>) -> bool {
        let are_due = self.rows.len() >= MIN_WEEKS - 1;
        let is_item = |row: &ValidWeek| {
            let mut names = items(row).into_iter();
            names.any(|(name, _)| series.get(&name).is_some_and(|all| all.len() > 1))
        };
        self.is_called(wording::names_something_else)
            || self.is_called(wording::names_readings)
            || self.has_mostly(|row| {
                row.work == Work::Only
                    || are_due && row.work == Work::Perhaps
                    || names_something_else(row)
                    || is_item(row)
            })
    }

    /// Whether `row`, the next one that looks like these, goes on with the list: its number and
    /// its day aren't before the last ones. One row more than a week has elsewhere, with more
    /// lines before it than between the others, is another list's, unless the text names its
    /// weekday as one of the class's.
    fn goes_on_with(&self, row: &ValidWeek, weekdays: &[Weekday]) -> bool {
        let last = self.rows[self.rows.len() - 1];
        let is_before = |(day, until)| day < until;
        if row.week < last.week || own_day(row).zip(self.until).is_some_and(is_before) {
            return false;
        }
        let is_one_more = row.week == last.week
            && self.in_a_week > 0
            && self.in_last_week >= self.in_a_week
            && self.usual.is_some_and(|usual| between(last, row) > usual);
        !is_one_more || own_day(row).is_some_and(|day| weekdays.contains(&day.weekday()))
    }

    /// Whether `next` is the same table's next part: under the name of another month, or of
    /// another part ("Part I", "Part II").
    fn goes_on_in(&self, next: &List<'_>) -> bool {
        let is_part = |one: &str, other: &str| {
            let first = |cell: &str| cell.split_whitespace().next().map(str::to_lowercase);
            wording::is_month(one) && wording::is_month(other) || first(one) == first(other)
        };
        let (last, first) = (self.rows[self.rows.len() - 1], next.rows[0]);
        let places = last.place.as_ref().zip(first.place.as_ref());
        places.is_some_and(|(a, b)| a.line < b.line && a.has_columns_of(b, is_part))
            && last.evidence.material_id == first.evidence.material_id
            && (last.week..=last.week + 1).contains(&first.week)
            && self.until.zip(own_day(first)).is_some_and(|(a, b)| a < b)
            && !next.is_called(wording::names_something_else)
    }

    /// Whether its last row stands far below the others, after other words or under a title of
    /// its own.
    fn has_row_apart(&self, weekdays: &[Weekday]) -> bool {
        let [rows @ .., before, last] = &self.rows[..] else {
            return false;
        };
        let pairs = [rows, &[*before]].concat();
        let usual = pairs.windows(2).map(|pair| between(pair[0], pair[1]));
        let lines = between(before, last);
        let above = last.place.as_ref().and_then(|place| place.above.as_deref());
        rows.len() >= MIN_WEEKS
            && usual.max().is_some_and(|usual| lines > usual)
            && above.is_some_and(|line| lines >= FAR_LINES || wording::is_title(line))
            && !own_day(last).is_some_and(|day| weekdays.contains(&day.weekday()))
    }

    /// The one day of the week that most of its days are.
    fn weekday(&self) -> Option<Weekday> {
        let mut days = self.days().map(|day| day.weekday());
        days.find(|day| self.is_on(&[*day]))
    }

    /// Whether it has the class's other day of the week: a table with the same columns and the
    /// same weeks, and with no other name than "Thursday".
    fn is_other_day_of(&self, other: &List<'_>) -> bool {
        let days = |one: &str, other: &str| wording::is_weekday(one) && wording::is_weekday(other);
        let places = self.place().zip(other.place());
        let weeks = |list: &List<'_>| {
            list.rows
                .iter()
                .map(|row| row.week)
                .collect::<BTreeSet<_>>()
        };
        let (own, its) = (weeks(self), weeks(other));
        let is_named = |list: &List<'_>| {
            let headings = list
                .place()
                .and_then(RowPlace::headings)
                .unwrap_or_default();
            list.above().is_some_and(wording::is_weekday)
                || headings.iter().any(|cell| wording::is_weekday(cell))
        };
        let is_class = |list: &List<'_>| {
            let says =
                |line: &str| wording::names_something_else(line) || wording::names_readings(line);
            !list.above().is_some_and(says) && !list.has_items() && is_named(list)
        };
        // The second one's title says no more than the first one's and the weekday. (The last cell
        // of the first table is none.)
        let line = |list: &List<'_>| list.place().map(|place| place.line);
        let (first, second) = match line(self) <= line(other) {
            true => (self, other),
            false => (other, self),
        };
        let end = first.rows[first.rows.len() - 1].evidence.words();
        let title = second.title().unwrap_or_default();
        let name = wording::without_weekdays(title);
        let is_same = end.trim_end().ends_with(title)
            || name == wording::without_weekdays(first.title().unwrap_or_default());
        places.is_some_and(|(own, its)| own.has_columns_of(its, days))
            && own.intersection(&its).count() * 4 >= own.len().max(its.len()) * 3
            && self
                .weekday()
                .zip(other.weekday())
                .is_some_and(|(a, b)| a != b)
            && (name.is_empty() || is_same)
            && !self.has_topics_of(other)
            && is_class(self)
            && is_class(other)
    }

    /// Whether most weeks of both have the same words: two groups' lists.
    fn has_topics_of(&self, other: &List<'_>) -> bool {
        let of = |list: &List<'_>| -> BTreeSet<(u32, Option<String>)> {
            let rows = list.rows.iter();
            rows.map(|row| (row.week, own_words(row))).collect()
        };
        let (own, its) = (of(self), of(other));
        own.intersection(&its).count() * 2 >= own.len().min(its.len())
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

/// Whether a row begins with the name of something beside the classes: "Reading quiz 3".
fn names_something_else(row: &ValidWeek) -> bool {
    let words = own_words(row).unwrap_or_default();
    let start: Vec<&str> = words.split_whitespace().take(2).collect();
    wording::names_something_else(&start.join(" "))
}

/// Whether a row may have a class by its own words: nothing is due in it, and it is no day off.
fn may_have_class(row: &ValidWeek) -> bool {
    row.work == Work::No && !wording::says_no_classes(&row.evidence.words(), None)
}

/// The series in which a row is an item: of its name, and of those with the name that say they are
/// due, where a place or a time may follow ("Case study 2 due on Moodle"; not "due in class").
fn items(row: &ValidWeek) -> Vec<(String, u32)> {
    static DUE_AT: LazyLock<Regex> = LazyLock::new(|| {
        let due =
            r"(?:(?-u:\b)(?:due|handed\s+in|abgabe|abzugeben)|à\s+(?:rendre|remettre))(?-u:\b)";
        let at = r"(?:on|by|in|via|at|sur|par|avant|dans|auf|bis|über|per)(?-u:\b)(?:\s+\p{L}[\p{L}-]*)?";
        let zh = r"(?:[在于於]\s*\p{L}+?\s*)?(?:截止|提交)";
        Regex::new(&format!(r"{due}(?:\s+{at})*|{zh}")).expect("valid list regex")
    });
    let words = own_words(row).unwrap_or_default();
    let at = DUE_AT
        .find(&words)
        .filter(|at| !wording::names_class(at.as_str()));
    let due = at.and_then(|at| item(&words.replacen(at.as_str(), " due ", 1)));
    let due = due.map(|(name, number)| (name + " due", number));
    item(&words).into_iter().chain(due).collect()
}

/// The name and the number of a row that says nothing else, beside a weight, a weekday or a
/// time: "Article 3", "Case study 2 | 10%". Not "Lecture 5", which is a class.
fn item(words: &str) -> Option<(String, u32)> {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| {
        let item = format!(
            concat!(
                r"(?is)^(?P<name>\p{{L}}[^\d|\t\n]*?)[\s#.]*(?P<number>\d{{1,2}})",
                r"(?:[\s|()（）,;:.–—-]|\d+(?:[.,]\d+)?\s*(?:%|marks?|points?|pts?|punkte)|(?-u:\b){weekday}(?-u:\b)",
                r"|\d{{1,2}}(?:[:.h]\d{{2}})?\s*(?:[ap]\.?m\.?|h|uhr)|\d{{1,2}}:\d{{2}}|(?:week|wk|due)(?-u:\b)|(?-u:\b)\d{{1,2}}(?-u:\b))*$",
            ),
            weekday = forms::WEEKDAY
        );
        Regex::new(&item).expect("valid list regex")
    });
    let found = ITEM.captures(words)?;
    let name = found["name"].trim().to_string();
    (!wording::names_class(&name)).then_some((name, found["number"].parse().ok()?))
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
            // (The rows of one week may still stand in their order.)
            all.reverse();
            for week in all.chunk_by_mut(|a, b| rows[*a].week == rows[*b].week) {
                if own_day(rows[week[0]]) > own_day(rows[week[week.len() - 1]]) {
                    week.reverse();
                }
            }
        }
        let first = lists.len();
        for at in all {
            let goes_on = |list: &&mut List<'_>| list.goes_on_with(rows[at], weekdays);
            match lists[first..].last_mut().filter(goes_on) {
                Some(list) => list.push(rows[at], at),
                None => lists.push(List::of(rows[at], at)),
            }
        }
    }
    // (In the order of the text: the parts of a table are.)
    let line = |list: &List<'_>| list.place().map(|place| place.line);
    lists.sort_by_key(line);
    let mut whole: Vec<List<'a>> = Vec::new();
    for mut list in lists {
        if list.has_row_apart(weekdays) {
            let row = list.rows.pop().zip(list.at.pop());
            whole.extend(row.map(|(row, at)| List {
                is_apart: true,
                ..List::of(row, at)
            }));
        }
        match whole.iter_mut().find(|part| part.goes_on_in(&list)) {
            Some(part) => {
                let rows = list.rows.into_iter().zip(list.at);
                rows.for_each(|(row, at)| part.push(row, at));
            }
            None => whole.push(list),
        }
    }
    let mut lists = whole;
    for (at, first) in again {
        if let Some(list) = lists.iter_mut().find(|list| list.at.contains(&first)) {
            list.at.push(at);
        }
    }
    lists
}

/// For each of `rows` whether it stands in a list beside the schedule, and what isn't clear by
/// that.
pub(super) fn beside(rows: &[&ValidWeek], said: &Said<'_>) -> (Vec<bool>, Unclear) {
    let weekdays = said.weekdays;
    let mut beside = vec![false; rows.len()];
    let lists = lists(rows, weekdays);
    let (mut dated, undated): (Vec<&List<'_>>, Vec<&List<'_>>) =
        lists.iter().partition(|list| list.first_day().is_some());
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
    let has_others = said.stated.iter().all(Option::is_some)
        || dated.iter().any(stays)
        || undated.iter().any(|list| has_days(list));
    let mut aside: Vec<&List<'_>> = Vec::new();
    dated.retain(|list| {
        let is_aside = is_short(list) || has_others && steps_back(list);
        aside.extend(is_aside.then_some(*list));
        !is_aside
    });
    // What a list is called goes before its length, where another one may be the schedule; and
    // what the text says of the classes before both.
    let is_on = |list: &List<'_>| list.is_on(weekdays);
    let may_be = |list: &&&List<'_>| {
        list.weeks() >= MIN_WEEKS
            && list.has_classes()
            && !list.has_items()
            && !list.is_something_else()
    };
    let others: Vec<&List<'_>> = dated.iter().filter(may_be).copied().collect();
    let is_called_so = |list: &List<'_>| {
        list.is_something_else() && others.iter().any(|other| is_on(other) || !is_on(list))
    };
    // The longest list is the schedule: first among those with classes, or with exercises every
    // week where the others are much shorter.
    let with_classes = dated.iter().filter(|list| list.has_classes());
    let longest = with_classes.map(|list| list.weeks()).max().unwrap_or(0);
    dated.sort_by_cached_key(|list| {
        let practice = || longest * 3 < list.weeks() * 2 && is_practice(&list.rows);
        let rank = (
            !is_called_so(list),
            list.has_classes() || practice(),
            list.weeks(),
        );
        (std::cmp::Reverse(rank), list.at[0])
    });
    if dated.first().is_none_or(|list| list.weeks() < MIN_WEEKS) {
        let small = aside.iter().flat_map(|list| &list.at);
        small.for_each(|at| beside[*at] = true);
        // (The short ones are the schedule together.)
        let mut unclear = Unclear::default();
        look_outside(rows, said, &dated, aside, &[], &mut beside, &mut unclear);
        return (beside, unclear);
    }
    // What the text says of the classes goes before what a list looks like.
    let is_stated = |list: &List<'_>| {
        let ends = [list.first_day(), list.last_day()];
        let mut ends = ends.iter().zip(&said.stated);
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
        let is_one = list.has_classes() && !is_called_so(list);
        if is_one && is_near(list, dated[0]) && is_rather(list, dated[main]) {
            main = at;
        }
    }
    let main = dated.remove(main);
    let is_named = !main.is_something_else();
    let mut schedule: Vec<&List<'_>> = vec![main];
    let mut unclear = Unclear::default();
    if main.may_be_work() {
        unclear = BOTH;
    }
    // Lists that may be the schedule as well, or one group's.
    let mut open: Vec<&List<'_>> = Vec::new();
    for list in dated {
        let is_other = is_named && list.is_something_else();
        if list.is_outside(&schedule) {
            let is_beside = list.is_apart || is_other && list.weeks() >= MIN_WEEKS;
            if !is_beside && list.goes_on_after(&schedule) {
                schedule.push(list);
                continue;
            }
            // A few rows in another table, all after the last class or before the first one.
            if list.is_apart || list.has_classes() && !list.is_side_form() && is_on(list) {
                let after = list.first_day() > main.last_day();
                unclear.last |= after;
                unclear.first[0] |= !after;
            }
            aside.push(list);
            continue;
        }
        // The part of the schedule that it stands beside.
        let overlaps = |part: &&&List<'_>| !list.is_outside(&[part]);
        let part = schedule.iter().find(overlaps).copied().unwrap_or(main);
        let is_section = |list: &List<'_>| list.is_called(wording::names_section);
        if is_section(list) && is_section(part) && !is_other {
            open.extend([part, list]);
            continue;
        }
        let week = |day: Option<NaiveDate>| day.map(monday_of);
        let (from, to) = (week(part.first_day()), week(part.last_day()));
        let within = list.weeks_where(|row| {
            let monday = own_day(row).map(monday_of);
            monday.is_none() || (from <= monday && monday <= to)
        });
        let are_days = !weekdays.is_empty() && is_on(list) && is_on(part) && list.has_classes();
        if !is_other && within >= MIN_WEEKS && (are_days || list.is_other_day_of(part)) {
            // One list for each day of the week on which the class meets.
            schedule.push(list);
            continue;
        }
        let is_clear = is_other
            || within * 3 < part.weeks() * 2
            || part.has_classes() && !list.has_classes()
            || is_rather(part, list);
        match is_clear {
            true => aside.push(list),
            false => open.push(list),
        }
    }
    for at in aside.iter().flat_map(|list| &list.at) {
        beside[*at] = true;
    }
    look_outside(
        rows,
        said,
        &schedule,
        aside,
        &open,
        &mut beside,
        &mut unclear,
    );
    // A schedule without any dates, and a short list of something with some.
    let numbers = schedule.iter().flat_map(|list| &list.rows);
    let numbers: BTreeSet<u32> = numbers.map(|row| row.week).collect();
    if undated.iter().any(|list| list.weeks() > numbers.len() * 2) {
        unclear = BOTH;
    }
    (beside, unclear)
}

const BOTH: Unclear = Unclear {
    first: [true; 2],
    last: true,
};

/// Whether the first or the last class may stand outside the schedule: in a list that was set
/// aside, in one that may be the schedule as well (`open`), or in a line. What may be one is no
/// longer `beside`, where the text names another day as the first or the last.
fn look_outside(
    rows: &[&ValidWeek],
    said: &Said<'_>,
    schedule: &[&List<'_>],
    aside: Vec<&List<'_>>,
    open: &[&List<'_>],
    beside: &mut [bool],
    unclear: &mut Unclear,
) {
    let is_on = |list: &List<'_>| list.is_on(said.weekdays);
    let mut series: HashMap<String, BTreeSet<u32>> = HashMap::new();
    for (name, number) in aside
        .iter()
        .flat_map(|list| &list.rows)
        .flat_map(|row| items(row))
    {
        series.entry(name).or_default().insert(number);
    }
    let weeks_of = |lists: &[&List<'_>]| {
        let rows = lists.iter().flat_map(|list| &list.rows);
        let weeks: BTreeSet<_> = rows.map(|row| (row.run, row.week)).collect();
        weeks.len()
    };
    // A name or a look says too little of a list that is longer than the schedule, where that has
    // a name of its own ("Guest speakers"), or the longer list is called the classes.
    let has_name = schedule
        .first()
        .is_some_and(|list| list.has_name_of_its_own());
    let is_longer = |list: &List<'_>| {
        weeks_of(&[list]) > weeks_of(schedule)
            && (has_name || list.title().is_some_and(wording::names_only_classes))
    };
    // A few rows on another day of the week may be a class that was moved.
    let may_be = |list: &&List<'_>| {
        (is_on(list) || list.weeks() < MIN_WEEKS) && (!list.is_no_class(&series) || is_longer(list))
    };
    let sides: Vec<&List<'_>> = aside.into_iter().filter(may_be).collect();
    let marks = said.marks.iter().filter(|mark| {
        let words = mark.evidence.words();
        let is_row = |row: &&ValidWeek| row.week == mark.week && own_day(row) == Some(mark.on);
        // (Such a table may still have a class: "Final lecture | 13 | Dec 8".)
        let is_work = match mark.of_work {
            true => !wording::names_class(&words),
            false => wording::is_about_work(&words),
        };
        !rows.iter().any(is_row)
            && (!is_work || forms::prepares_for_exam(&words))
            && !wording::says_no_classes(&words, None)
    });
    let marks: Vec<&WeekMark> = marks.collect();
    let is_exam_time = |day: NaiveDate| said.exams.is_some_and(|from| from <= day);
    let may_be = |list: &List<'_>, row: &ValidWeek| {
        is_on(list) || may_have_class(row) && !own_day(row).is_some_and(is_exam_time)
    };
    for (at, half) in halves(schedule).iter().enumerate() {
        for list in sides.iter().chain(open) {
            let days = || {
                let rows = list.rows.iter().filter(|row| may_be(list, row));
                rows.filter_map(|row| own_day(row).filter(|day| half.has(*day)))
            };
            let Some((first, last)) = days().min().zip(days().max()) else {
                continue;
            };
            let in_half = |row: &ValidWeek| own_day(row).is_some_and(|day| half.has(day));
            let is_long = list.weeks_where(in_half) >= MIN_WEEKS;
            unclear.first[at] |= first < half.first || is_long && first != half.first;
            let is_other = last > half.last || is_long && last != half.last;
            unclear.last |= half.until.is_none() && is_other;
        }
        for mark in marks.iter().filter(|mark| half.has(mark.on)) {
            unclear.first[at] |= mark.week < half.weeks.0 && mark.on < half.first;
            let is_after = mark.week > half.weeks.1 && mark.on > half.last;
            unclear.last |= half.until.is_none() && is_after;
        }
        // What the text calls the last class isn't, if a row after it may be one.
        let [first, last] = said.stated.map(|day| day.filter(|day| half.has(*day)));
        for list in &sides {
            let rows = list.rows.iter().zip(&list.at);
            for (row, at) in rows.filter(|(row, _)| may_be(list, row)) {
                let day = own_day(row).filter(|day| half.has(*day));
                beside[*at] &= !day.is_some_and(|day| {
                    first.is_some_and(|first| day < first) || last.is_some_and(|last| last < day)
                });
            }
        }
    }
}

/// A half of a full year, or the whole term: its first and last day in the schedule, the weeks
/// of these, and from and until when a day belongs to it.
struct Half {
    first: NaiveDate,
    last: NaiveDate,
    weeks: (u32, u32),
    from: Option<NaiveDate>,
    until: Option<NaiveDate>,
}

impl Half {
    fn has(&self, day: NaiveDate) -> bool {
        self.from.is_none_or(|from| from <= day) && self.until.is_none_or(|until| day < until)
    }
}

/// The halves of the schedule: its longest gap is between them, if that is a winter break's.
fn halves(schedule: &[&List<'_>]) -> Vec<Half> {
    let rows = schedule.iter().flat_map(|list| &list.rows);
    let mut rows: Vec<(NaiveDate, u32)> = rows
        .filter_map(|row| Some((own_day(row)?, row.week)))
        .collect();
    rows.sort_unstable();
    let gap = |at: &usize| days_between(rows[at - 1].0, rows[*at].0);
    let second = (1..rows.len()).max_by_key(gap);
    let second = second.filter(|at| gap(at) > HALVES_APART_DAYS);
    let middle = second.map(|at| add_days(rows[at - 1].0, gap(&at) / 2));
    let (one, two) = rows.split_at(second.unwrap_or(rows.len()));
    let of = |rows: &[(NaiveDate, u32)], from, until| {
        let weeks = || rows.iter().map(|(_, week)| *week);
        Some(Half {
            first: rows.first()?.0,
            last: rows.last()?.0,
            weeks: (weeks().min()?, weeks().max()?),
            from,
            until,
        })
    };
    let halves = [of(one, None, middle), of(two, middle, None)];
    halves.into_iter().flatten().collect()
}

/// Says of the rows of each material that their days stand for their weeks, if they do.
pub(super) fn mark_weeks<'a>(
    rows: impl Iterator<Item = &'a mut ValidWeek>,
    weekdays: impl Fn(&str) -> &'a [Weekday],
) {
    let mut of: HashMap<String, Vec<&mut ValidWeek>> = HashMap::new();
    for row in rows.filter(|row| row.starts_on.is_some() && !row.beside) {
        let material = row.evidence.material_id.clone();
        of.entry(material).or_default().push(row);
    }
    for (material, rows) in of {
        let days: Vec<NaiveDate> = rows.iter().filter_map(|row| row.starts_on).collect();
        if forms::are_weeks(&days, weekdays(&material)) {
            rows.into_iter().for_each(|row| row.week_of = true);
        }
    }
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
