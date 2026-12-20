//! Rows of the schedule that have a date and no number of a week: the week's second class below
//! its numbered row ("12 | Nov 25 | Soils", then "Nov 27 | Soils II" under an empty cell), or
//! something else. `validate` takes those in the week of the row above as its second class. What
//! they leave open about the first and the last class is asked here (docs/design/
//! v0.3-course-calendar.md §7.2).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;

use super::forms::{self, Work};
use super::lists::Unclear;
use super::proof::{Facts, LooseRow, has_class};
use super::validate::{DateEvidence, ValidWeek};
use super::wording;
use crate::dates::{days_between, monday_of};

/// A row this many days before the first class may still have an earlier one.
const BEFORE_FIRST_DAYS: i64 = 21;

/// What so many rows say is something else than the class.
const SAME_ROWS: usize = 3;

/// The loose rows of the schedule.
pub(super) struct Loose<'a> {
    rows: Vec<&'a LooseRow>,
    /// The days of rows that say the same thing in several weeks, with a number or without.
    same: BTreeSet<NaiveDate>,
    /// The days of class that rows with a number give.
    numbered: BTreeMap<NaiveDate, &'a DateEvidence>,
    /// How many such rows most weeks have: these are the week's other classes.
    usual: usize,
}

/// A day that may be the first or the last class, and its words.
pub(super) type Day<'a> = (NaiveDate, &'a DateEvidence);

impl<'a> Loose<'a> {
    pub(super) fn of(schedule: &[&'a ValidWeek], facts: &'a Facts) -> Loose<'a> {
        let days = || {
            let rows = schedule.iter().filter(|row| !row.beside);
            rows.filter_map(|row| Some((row.starts_on?, *row)))
        };
        // (Not what a table of something else has.)
        let is_of_schedule = |loose: &&LooseRow| {
            let material = &loose.evidence.material_id;
            days().any(|(on, row)| on == loose.beside && row.evidence.material_id == *material)
        };
        // ("TA session" on the day of the week's class adds no day.)
        let adds_a_day = |loose: &&LooseRow| loose.on != loose.beside;
        let all = facts.loose.iter().filter(is_of_schedule);
        let all: Vec<&LooseRow> = all.filter(adds_a_day).collect();
        let numbered: BTreeMap<NaiveDate, &DateEvidence> = days()
            .filter(|(_, row)| has_class(row))
            .map(|(on, row)| (on, &row.evidence))
            .collect();
        let is_same = say_the_same(&all);
        let same: BTreeSet<NaiveDate> = all
            .iter()
            .filter(|loose| loose.says.iter().any(&is_same))
            .map(|loose| loose.on)
            .collect();
        let rows: Vec<&LooseRow> = all
            .iter()
            .copied()
            .filter(|loose| !loose.numbered)
            .collect();
        let mut weeks: BTreeMap<NaiveDate, BTreeSet<NaiveDate>> = BTreeMap::new();
        for on in numbered.keys() {
            weeks.entry(monday_of(*on)).or_default();
        }
        for loose in rows.iter().filter(|loose| !same.contains(&loose.on)) {
            let days = weeks.get_mut(&monday_of(loose.on));
            days.into_iter().for_each(|days| _ = days.insert(loose.on));
        }
        let have = |count: usize| weeks.values().filter(|days| days.len() >= count).count();
        Loose {
            usual: (1..7)
                .take_while(|count| have(*count) * 2 > weeks.len())
                .count(),
            rows,
            same,
            numbered,
        }
    }

    pub(super) fn has(&self, on: NaiveDate) -> bool {
        self.rows.iter().any(|loose| loose.on == on)
    }

    /// Whether `on` is the day of a loose row that may be no class.
    pub(super) fn is_doubtful(&self, on: NaiveDate) -> bool {
        let others = self.rows.iter().map(|loose| loose.on);
        let until: BTreeSet<_> = others
            .filter(|day| (monday_of(on)..=on).contains(day) && !self.same.contains(day))
            .collect();
        let is_usual = until.len() <= self.usual;
        let mut rows = self.rows.iter().filter(|loose| loose.on == on);
        self.same.contains(&on)
            || rows.any(|loose| !is_usual || may_be_no_class(&loose.evidence.words()))
    }

    /// `days` from one end of the schedule on, up to the first that is a class for sure.
    fn until_sure(&self, days: impl Iterator<Item = Day<'a>>) -> Vec<Day<'a>> {
        let mut found = Vec::new();
        for (on, evidence) in days {
            found.push((on, evidence));
            if !self.is_doubtful(on) {
                break;
            }
        }
        found
    }

    /// The other days that may be the last class, where the calendar has `last`: of the rows after
    /// it, until the exams; and where that may be no class itself, of those before it.
    pub(super) fn instead_of_last(
        &self,
        last: NaiveDate,
        exams: Option<NaiveDate>,
    ) -> Vec<Day<'a>> {
        let is_after = |on: NaiveDate| last < on && exams.is_none_or(|exams| on < exams);
        let mut days = self.days(is_after);
        if self.is_doubtful(last) {
            let before = self.all().into_iter().rev().filter(|(on, _)| *on < last);
            days.extend(self.until_sure(before));
        }
        days
    }

    /// The same for the first class.
    pub(super) fn instead_of_first(&self, first: NaiveDate) -> Vec<Day<'a>> {
        let is_before = |on: NaiveDate| (1..=BEFORE_FIRST_DAYS).contains(&days_between(on, first));
        let mut days = self.days(is_before);
        if self.is_doubtful(first) {
            let after = self.all().into_iter().filter(|(on, _)| *on > first);
            days.extend(self.until_sure(after));
        }
        days
    }

    /// The days of all rows, in their order.
    fn all(&self) -> BTreeMap<NaiveDate, &'a DateEvidence> {
        let numbered = self.numbered.iter().map(|(on, evidence)| (*on, *evidence));
        numbered.chain(self.days(|_| true)).collect()
    }

    fn days(&self, is_so: impl Fn(NaiveDate) -> bool) -> Vec<Day<'a>> {
        let rows = self.rows.iter().filter(|loose| !loose.is_long);
        let rows = rows.map(|loose| (loose.on, &loose.evidence));
        rows.filter(|(on, _)| is_so(*on)).collect()
    }

    /// A row with a stretch of days outside the schedule's own ("Nov 30 – Dec 4: Presentations")
    /// gives no day to choose.
    pub(super) fn leaves_open(&self, exams: Option<NaiveDate>) -> Unclear {
        let mut unclear = Unclear::default();
        let (first, last) = (
            self.numbered.first_key_value(),
            self.numbered.last_key_value(),
        );
        let Some(((first, _), (last, _))) = first.zip(last) else {
            return unclear;
        };
        for loose in self.rows.iter().filter(|loose| loose.is_long) {
            let before = days_between(loose.on, *first);
            unclear.first[0] |= (1..=BEFORE_FIRST_DAYS).contains(&before);
            unclear.last |= *last < loose.on && exams.is_none_or(|exams| loose.on < exams);
        }
        unclear
    }
}

/// Tells what several of the `rows` say: "TA session" every week, "Screening: Maps" and "Screening:
/// Roads", or most of them with the same word first or last ("TA session with Ann").
fn say_the_same(rows: &[&LooseRow]) -> impl Fn(&String) -> bool {
    let words = |said: &str| {
        let words: Vec<String> = said.split(' ').map(Into::into).collect();
        let [first, last] = [words.first(), words.last()].map(|word| word.cloned());
        let is_own = |word: &String| !wording::only_names_class(word);
        [(0, Some(said.to_string())), (1, first), (2, last)]
            .into_iter()
            .filter_map(move |(at, word)| Some((at, word.filter(|word| at == 0 || is_own(word))?)))
    };
    let days: BTreeSet<NaiveDate> = rows.iter().map(|loose| loose.on).collect();
    let mut on: BTreeMap<(i32, String), BTreeSet<NaiveDate>> = BTreeMap::new();
    for loose in rows {
        for word in loose.says.iter().flat_map(|said| words(said)) {
            on.entry(word).or_default().insert(loose.on);
        }
    }
    move |said| {
        words(said).any(|word| {
            let same = on.get(&word).map_or(0, BTreeSet::len);
            same >= SAME_ROWS && (word.0 == 0 || same * 2 > days.len())
        })
    }
}

/// Whether the words of a loose row may be about something else than a class: "Essay due",
/// "Make-up class", "Review", "Lab 12".
fn may_be_no_class(words: &str) -> bool {
    static ELSE: LazyLock<Regex> = LazyLock::new(|| {
        let words = concat!(
            r"(?i)(?-u:\b)(?:make[-\s]?ups?|reviews?|revisions?|catch[-\s]?up|optional|drop[-\s]?in|q\s*&\s*a|consultations?|reserved?|if\s+needed",
            r"|rattrapage|r[ée]visions?|facultatif|facultative|nachhol\w*|wiederholung|fragestunde|optionale?)(?-u:\b)|[补補][课課]|[复復][习習]|答疑|[选選][修做]",
        );
        Regex::new(words).expect("valid regex")
    });
    forms::work(words) != Work::No
        || wording::is_about_work(words)
        || wording::names_something_else(words)
        || ELSE.is_match(words)
}

#[cfg(test)]
mod tests {
    use super::super::assemble::{CalendarConflict, DateKind};
    use super::super::proof::{NotShown, NotShownCode};
    use super::super::reading::tests::{FALL, day, inputs};
    use super::*;
    use crate::dates::add_days;

    const HEADING: [&str; 4] = ["Week", "Date", "Topic", "Reading"];
    const EXAMS: &str = "Final exam period: December 7 to 18, 2026.";
    /// For `rows`: a class, with a topic of its own.
    const CLASS: &str = "a class";
    const TOPICS: [&str; 12] = [
        "Maps", "Roads", "Rivers", "Towns", "Mills", "Wells", "Walls", "Gates", "Squares", "Ports",
        "Parks", "Soils",
    ];

    /// Twelve weeks from September 8 on (the last one begins on November 24), each with the row
    /// of its number and, where `second` gives its words, one of two days later.
    fn rows(second: impl Fn(u32) -> Option<&'static str>) -> Vec<[String; 4]> {
        let mut rows = Vec::new();
        for week in 1..=12 {
            let on = add_days(day("2026-09-08"), 7 * i64::from(week) - 7);
            let cells = |number: String, on: NaiveDate, topic: String, reading: String| {
                [number, on.format("%B %-d").to_string(), topic, reading]
            };
            let reading = format!("Ch. {week}");
            rows.push(cells(week.to_string(), on, format!("Clay {week}"), reading));
            let second = second(week).map(|topic| {
                let topic = match topic {
                    CLASS => TOPICS[week as usize - 1],
                    topic => topic,
                };
                cells(String::new(), add_days(on, 2), topic.into(), String::new())
            });
            rows.extend(second);
        }
        rows
    }

    /// With tabs, as a Word file or a page has them (the empty cells at the end are left out), and
    /// with bars.
    fn tables(heading: &[&str], rows: &[[String; 4]]) -> [String; 2] {
        let heading = heading
            .iter()
            .map(|cell| cell.to_string())
            .collect::<Vec<_>>();
        let rows = || std::iter::once(&heading[..]).chain(rows.iter().map(|row| &row[..]));
        let tabs = rows().map(|row| row.join("\t").trim_end().to_string() + "\n");
        let bars = rows().map(|row| format!("| {} |\n", row.join(" | ")));
        [tabs.collect(), bars.collect()]
    }

    /// The first and the last class, each with the days to choose from.
    fn ends(text: &str) -> [String; 2] {
        let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}\n\n{text}");
        let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
        let segment = &found.calendar.segments[0];
        let of = |kind: DateKind, code: NotShownCode, day: Option<NaiveDate>| {
            let name = |day: NaiveDate| day.format("%m-%d").to_string();
            let asked = found.conflicts.iter().filter(|asked| asked.kind == kind);
            let days: Vec<String> = asked
                .flat_map(|asked| asked.options.iter().map(|option| name(option.date)))
                .collect();
            let is_open = found.not_shown.iter().any(|what| what.code == code);
            let day = if is_open {
                "open".into()
            } else {
                day.map_or("none".into(), name)
            };
            match days.is_empty() {
                true => day,
                false => days.join(" or "),
            }
        };
        [
            of(
                DateKind::FirstClass,
                NotShownCode::FirstClass,
                Some(segment.first_class),
            ),
            of(
                DateKind::LastClass,
                NotShownCode::LastClass,
                segment.last_class,
            ),
        ]
    }

    fn assert_ends(name: &str, rows: &[[String; 4]], expected: [&str; 2]) {
        for text in tables(&HEADING, rows) {
            assert_eq!(ends(&text), expected, "{name}\n{text}");
        }
    }

    #[test]
    fn the_last_second_class_is_the_last_class_where_most_weeks_have_one() {
        let of = |last: &'static str| rows(move |week| Some(if week == 12 { last } else { CLASS }));
        assert_ends("every week", &of(CLASS), ["09-08", "11-26"]);
        assert_ends("no week", &rows(|_| None), ["09-08", "11-24"]);
        let but_one = rows(|week| (week < 12).then_some(CLASS));
        assert_ends("every week but the last", &but_one, ["09-08", "11-24"]);
        let more = |last: u32| {
            let mut rows = rows(move |week| (week <= last).then_some(CLASS));
            let third = ["", "November 27", "Harbours", ""].map(String::from);
            rows.push(third);
            rows
        };
        assert_ends("a third one", &more(12), ["09-08", "11-27 or 11-26"]);
        assert_ends("a second one", &more(11), ["09-08", "11-27"]);
        // Three classes a week.
        let friday = |row: &[String; 4]| {
            let on = format!("{}, 2026", row[1]);
            let on = NaiveDate::parse_from_str(&on, "%B %d, %Y").unwrap();
            let on = add_days(on, 1).format("%B %-d").to_string();
            [String::new(), on, format!("{} II", row[2]), String::new()]
        };
        let three = rows(|_| Some(CLASS))
            .chunks(2)
            .flat_map(|week| [&week[0], &week[1], &friday(&week[1])].map(Clone::clone))
            .collect::<Vec<_>>();
        assert_ends("three a week", &three, ["09-08", "11-27"]);
        // (The days go back to the last one that is a class for sure.)
        let mut unsure = three.clone();
        unsure[35][2] = "Exam".into();
        assert_ends("an exam", &unsure, ["09-08", "11-27 or 11-26"]);
        for topic in ["Review", "Portfolio"] {
            unsure[34][2] = topic.into();
            assert_ends(topic, &unsure, ["09-08", "11-27 or 11-24 or 11-26"]);
        }
        // Only the last week, or some.
        let last_only = rows(|week| (week == 12).then_some(CLASS));
        assert_ends("the last week", &last_only, ["09-08", "11-26 or 11-24"]);
        let some = rows(|week| [3, 7, 12].contains(&week).then_some(CLASS));
        assert_ends("some weeks", &some, ["09-08", "11-26 or 11-24"]);
        // It may be something else than a class.
        for words in [
            "Exam",
            "Lab 12",
            "Wrap-up; portfolio due",
            "Make-up class",
            "Review",
            "Optional Q&A",
            "Essay workshop",
        ] {
            assert_ends(words, &of(words), ["09-08", "11-26 or 11-24"]);
        }
        for words in ["Essay 2 due", "Portfolio", "Grades posted"] {
            assert_ends(words, &of(words), ["09-08", "11-24 or 11-26"]);
        }
        // Nothing but its date.
        assert_ends("a date", &of(""), ["09-08", "11-26"]);
        let only = rows(|week| (week == 12).then_some(""));
        assert_ends("the last week's date", &only, ["09-08", "11-26 or 11-24"]);
        for words in [
            "No class (conference)",
            "Thanksgiving holiday",
            "Class cancelled",
            "Cancelled",
        ] {
            assert_ends(words, &of(words), ["09-08", "11-24"]);
        }
    }

    #[test]
    fn a_row_without_a_number_beside_the_schedule_may_be_its_first_or_last_class() {
        let cells = |cells: [&str; 4]| cells.map(String::from);
        let once = || rows(|_| None);
        let every = || rows(|_| Some(CLASS));
        let above = |rows: Vec<[String; 4]>, on: &str, topic: &str| {
            let row = cells(["", on, topic, ""]);
            [vec![row], rows].concat()
        };
        let below = |rows: Vec<[String; 4]>, on: &str, topic: &str| {
            let row = cells(["", on, topic, ""]);
            [rows, vec![row]].concat()
        };
        // Above the first week.
        for (on, topic, first) in [
            ("September 1", "Orientation", "09-08 or 09-01"),
            ("September 7", "Introduction", "09-08 or 09-07"),
            ("August 31 \u{2013} September 4", "Introduction", "open"),
            ("September 7", "Labour Day", "09-08"),
            ("September 1", "No class", "09-08"),
            ("August 1", "Registration opens", "09-08"),
        ] {
            assert_ends(topic, &above(once(), on, topic), [first, "11-24"]);
            assert_ends(topic, &above(every(), on, topic), [first, "11-26"]);
        }
        // In a week of its own below the last one, until the exams.
        for (on, topic, last) in [
            ("December 1", "Harbours", "11-24 or 12-01"),
            ("December 1", "Essay due", "11-24 or 12-01"),
            ("November 30 \u{2013} December 4", "Presentations", "open"),
            ("December 1", "No class", "11-24"),
            ("December 9", "Final exam", "11-24"),
            ("December 7 \u{2013} 18", "Final exams", "11-24"),
        ] {
            assert_ends(topic, &below(once(), on, topic), ["09-08", last]);
        }
        let more = below(
            below(every(), "December 1", "Harbours"),
            "December 3",
            "Ports",
        );
        assert_ends("two", &more, ["09-08", "11-26 or 12-01 or 12-03"]);
        // The first week's numbered row is no class.
        let off = |mut rows: Vec<[String; 4]>| {
            rows[0][2] = "Labour Day, no class".into();
            rows
        };
        assert_ends("every week", &off(every()), ["09-10", "11-26"]);
        let only = rows(|week| (week == 1).then_some(CLASS));
        assert_ends("the first week", &off(only), ["09-10 or 09-15", "11-24"]);
    }

    #[test]
    fn a_date_alone_is_a_row_in_every_order_of_the_columns() {
        for at in [[0, 1, 2], [1, 0, 2], [2, 0, 1], [0, 2, 1]] {
            let order = |row: [&str; 3]| {
                let [a, b, c] = at.map(|at| row[at].to_string());
                [a, b, c, String::new()]
            };
            let dated = rows(|week| (week == 12).then_some(""));
            let rows: Vec<_> = dated
                .iter()
                .map(|row| order([&row[0], &row[1], &row[2]]))
                .collect();
            for text in tables(
                &order(["Week", "Date", "Topic"])
                    .each_ref()
                    .map(String::as_str),
                &rows,
            ) {
                let found = ends(&text);
                assert!(
                    ["11-24 or 11-26", "11-26 or 11-24"].contains(&found[1].as_str()),
                    "{found:?} {text}"
                );
            }
        }
    }

    #[test]
    fn a_row_that_lost_its_first_cell_is_asked_about() {
        let unit = |(at, [week, on, topic, _]): (usize, [String; 4])| {
            let unit = match at % 4 {
                0 => format!("Unit {}", at / 4 + 1),
                _ => String::new(),
            };
            [unit, week, on, topic]
        };
        let rows = || rows(|_| None).into_iter().enumerate().map(unit);
        let heading = ["Unit", "Week", "Date", "Topic"];
        for (last, expected) in [
            (["", "13", "December 1", "Harbours"], "12-01"),
            (["13", "December 1", "Harbours", ""], "11-24 or 12-01"),
        ] {
            let rows: Vec<_> = rows().chain([last.map(String::from)]).collect();
            for text in tables(&heading, &rows) {
                assert_eq!(ends(&text), ["09-08", expected], "{text}");
            }
        }
    }

    /// The part's name beside such a row says nothing about it.
    #[test]
    fn the_second_row_may_open_a_unit() {
        let table = |last: &str| {
            let mut rows = rows(|week| Some(if week == 12 { "LAST" } else { CLASS }));
            for (at, row) in rows.iter_mut().enumerate() {
                let unit = match at {
                    0 => "Unit 1",
                    23 => "Unit 2",
                    _ => "",
                };
                let [week, on, topic, _] = row.clone();
                *row = [unit.into(), week, on, topic.replace("LAST", last)];
            }
            tables(&["Unit", "Week", "Date", "Topic"], &rows)
        };
        for (last, expected) in [
            (CLASS, "11-26"),
            ("Presentations due", "11-26 or 11-24"),
            ("Review", "11-26 or 11-24"),
        ] {
            for text in table(last) {
                let found = ends(&text);
                let days = |found: &str| {
                    found
                        .split(" or ")
                        .map(String::from)
                        .collect::<BTreeSet<_>>()
                };
                assert_eq!(days(&found[1]), days(expected), "{text}");
            }
        }
    }

    /// The week's name may stand in its cell and not in the heading.
    #[test]
    fn the_weeks_can_be_named_in_their_cells() {
        for (last, sure) in [(CLASS, "11-26"), ("Review", "11-26 or 11-24")] {
            let mut rows = rows(|week| Some(if week == 12 { last } else { CLASS }));
            for row in rows.iter_mut().filter(|row| !row[0].is_empty()) {
                row[0] = format!("Week {}", row[0]);
            }
            assert_ends("weeks", &rows, ["09-08", sure]);
            // Without a heading for them, it asks. (With bars it reads no such table.)
            for heading in [
                "Class\tDate\tTopic\tReading\n",
                "\tDate\tTopic\tReading\n",
                "",
            ] {
                let [text, _] = tables(&[], &rows);
                let text = format!("{heading}{}", text.trim_start());
                assert_eq!(ends(&text), ["09-08", "11-24 or 11-26"], "{text}");
            }
            // Beside a schedule with a column for its weeks it lists something else.
            let list = "Event\tDate\nWeek 12: Peer review\tNov 24\nOpen studio\tNov 27\n";
            for text in tables(&HEADING, &rows) {
                for text in [format!("{text}\n{list}"), format!("{list}\n{text}")] {
                    assert_eq!(ends(&text), ["09-08", sure], "{text}");
                }
            }
        }
    }

    /// The last column has no heading, so the file's first line ends before it.
    #[test]
    fn a_column_without_a_heading_is_no_indentation() {
        let table = |heading: &str, second: fn(u32) -> Option<&'static str>, date: &str| {
            let rows = rows(second).into_iter().map(|row| {
                let [week, on, topic, _] = row;
                format!("{week}\t{}\t{topic}", date.replace("{on}", &on))
            });
            let rows = rows.collect::<Vec<_>>().join("\n");
            format!("DEMO101 Clay\n\n{EXAMS}\n\n{heading}\n{rows}")
        };
        for date in ["{on}", "{on}, 2026"] {
            for heading in ["Week\tDate", "Week\tStarts on"] {
                let text = table(heading, |_| Some(CLASS), date);
                assert_eq!(ends(&text), ["09-08", "11-26"], "{text}");
            }
            let text = table("Week\tDate", |_| Some("TA session"), date);
            assert_eq!(ends(&text), ["09-08", "11-26 or 11-24"], "{text}");
            // With an empty column before the date.
            let text = table("Week\tUnit\tDate", |_| Some(CLASS), &format!("\t{date}"));
            assert_eq!(ends(&text), ["09-08", "11-26"], "{text}");
            // One that is indented.
            let text = table("Week\tDate\tTopic", |_| Some(CLASS), date);
            let indented = text.replace('\n', "\n\t").replace("\n\tWeek", "\nWeek");
            assert_eq!(ends(&indented), ["09-08", "11-26"], "{indented}");
        }
    }

    /// What the second rows say every week is something beside the class.
    #[test]
    fn the_same_words_every_week_may_be_no_class() {
        let of = |second: &dyn Fn(usize) -> String| {
            let mut rows = rows(|_| Some(CLASS));
            for (week, row) in rows.iter_mut().skip(1).step_by(2).enumerate() {
                row[2] = second(week);
            }
            rows
        };
        let twice = |rows: &[[String; 4]]| {
            let mut rows = rows.to_vec();
            for at in (1..rows.len()).step_by(2) {
                rows[at][0] = rows[at - 1][0].clone();
            }
            rows
        };
        let both = ["09-08", "11-26 or 11-24"];
        for (words, expected) in [
            ("TA session", both),
            ("TA session with {name}", both),
            ("Slides posted", both),
            ("Reading response {week}", both),
            ("Reading response #{week}, {topic}", both),
            ("Screening: {topic}", both),
            ("Screening \u{2013} {topic}", both),
            ("{topic} screening", both),
            ("Screening of {topic}", both),
            ("Check-in (week {week})", both),
            ("习题课", both),
            ("第{week}次习题课", both),
            ("讨论课：{topic}", both),
            ("{topic}", ["09-08", "11-26"]),
            ("{topic} II", ["09-08", "11-26"]),
            ("{topic}: a case study", ["09-08", "11-26"]),
            ("{topic}, continued", ["09-08", "11-26"]),
            ("{topic} (cont.)", ["09-08", "11-26"]),
            ("{topic} lecture", ["09-08", "11-26"]),
            ("Lecture", ["09-08", "11-26"]),
            ("Lecture on {topic}", ["09-08", "11-26"]),
            ("Class {week}", ["09-08", "11-26"]),
            ("Seminar {week}", ["09-08", "11-26"]),
            ("Seminar: {topic}", ["09-08", "11-26"]),
            ("Part {week}: {topic}", ["09-08", "11-26"]),
            ("continued", ["09-08", "11-26"]),
            ("", ["09-08", "11-26"]),
        ] {
            let rows = of(&|week| {
                let words = words.replace("{topic}", TOPICS[week]);
                let words = words.replace("{name}", ["Ann", "Ben", "Carl"][week % 3]);
                words.replace("{week}", &(week + 1).to_string())
            });
            assert_ends(words, &rows, expected);
            // The same with the week's number in both rows.
            assert_ends(words, &twice(&rows), expected);
        }

        // Two of them are no habit, three are; and what the week's first row says too is the class.
        let last = |count: usize, words: &'static str| {
            of(&move |week| match week + count >= 12 {
                true => words.into(),
                false => TOPICS[week].into(),
            })
        };
        assert_ends("two", &last(2, "Presentations"), ["09-08", "11-26"]);
        assert_ends("three", &last(3, "Presentations"), both);
        // A word that a few of them begin with says little.
        let few = of(&|week| match TOPICS[week] {
            topic if week >= 9 => format!("Introducing {topic}"),
            topic => topic.into(),
        });
        assert_ends("three with one word", &few, ["09-08", "11-26"]);
        let mut same = last(3, "Presentations");
        for week in 9..12 {
            same[2 * week][2] = "Presentations".into();
        }
        assert_ends("as the first row", &same, ["09-08", "11-26"]);
        // Where only one week has something else than that, it isn't what the others have.
        let but_last = of(&|week| ["TA session", "Soils II"][usize::from(week == 11)].into());
        assert_ends("another row", &but_last, both);
    }

    /// The words can stand in any column. But a room, a teacher or a reading that only the second
    /// classes have is no sign, nor is the work beside a class.
    #[test]
    fn the_same_words_in_any_column_count() {
        let ends_of = |headings: [&str; 2], second: fn(&str) -> [String; 2]| {
            let mut rows = rows(|_| Some(CLASS));
            for (week, row) in rows.iter_mut().skip(1).step_by(2).enumerate() {
                let [left, right] = second(TOPICS[week]);
                (row[2], row[3]) = (left, right);
            }
            for row in rows.iter_mut().step_by(2) {
                row[3].clear();
            }
            let [one, two] = tables(&["Week", "Date", headings[0], headings[1]], &rows);
            assert_eq!(ends(&one), ends(&two), "{headings:?}");
            ends(&one)
        };
        let both = ["09-08", "11-26 or 11-24"];
        let last = ["09-08", "11-26"];
        type Second = fn(&str) -> [String; 2];
        let cases: [([&str; 2], Second, [&str; 2]); 8] = [
            (["Topic", "Type"], |t| [t.into(), "TA session".into()], both),
            (["Type", "Topic"], |t| ["TA session".into(), t.into()], both),
            (
                ["Topic", "Notes"],
                |_| ["".into(), "TA session".into()],
                both,
            ),
            (["Topic", "Room"], |t| [t.into(), "North Hall".into()], last),
            (
                ["Class", "Instructor"],
                |t| [t.into(), "Ann Demo".into()],
                last,
            ),
            (["Topic", "Readings"], |t| [t.into(), "Sample".into()], last),
            (
                ["Topic", "Assignments"],
                |t| [t.into(), "Reading response".into()],
                last,
            ),
            (
                ["Topic", "Assignments"],
                |_| ["".into(), "Reading response".into()],
                both,
            ),
        ];
        for (headings, second, expected) in cases {
            assert_eq!(ends_of(headings, second), expected, "{headings:?}");
        }
    }

    /// Weekdays repeat every week, also by their short names.
    #[test]
    fn the_names_of_weekdays_say_nothing() {
        for names in [
            ["Tuesday", "Thursday"],
            ["Tue", "Thu"],
            ["Tu", "Th"],
            ["T", "Th"],
            ["T", "R"],
            ["Tue", "Th"],
            ["mardi", "jeudi"],
            ["mar.", "jeu."],
            ["Ma", "Je"],
            ["Dienstag", "Donnerstag"],
            ["Di", "Do"],
            ["Di.,", "Do.,"],
            ["周二", "周四"],
            ["二", "四"],
        ] {
            let mut own = rows(|_| Some(CLASS));
            let mut beside = own.clone();
            for at in 0..own.len() {
                own[at][3] = names[at % 2].into();
                beside[at][3].clear();
                beside[at][1] = format!("{} {}", names[at % 2], beside[at][1]);
            }
            for text in tables(&["Week", "Date", "Topic", "Day"], &own) {
                assert_eq!(ends(&text), ["09-08", "11-26"], "{text}");
            }
            assert_ends(names[0], &beside, ["09-08", "11-26"]);
            // What stands beside them still counts.
            for at in (1..own.len()).step_by(2) {
                own[at][3] = format!("{} lab", names[1]);
            }
            for text in tables(&["Week", "Date", "Topic", "Day"], &own) {
                assert_eq!(ends(&text), ["09-08", "11-26 or 11-24"], "{text}");
            }
        }
    }

    /// The second class may be on a Sunday, "Di" in French and "Do" in Spanish, or have the name of
    /// the wrong day. The rows with a number have no doubt about theirs.
    #[test]
    fn a_weekday_that_does_not_fit_its_date_is_asked_about() {
        let schedule = |name: &str, until: usize| {
            let mut rows = rows(|_| Some(CLASS));
            for (at, row) in rows.iter_mut().enumerate() {
                let on = format!("{}, 2026", row[1]);
                let on = NaiveDate::parse_from_str(&on, "%B %d, %Y").unwrap();
                let own = ["Di", "Do"][at % 2];
                let name = if at % 2 == 1 && at / 2 >= until {
                    name
                } else {
                    own
                };
                row[1] = format!("{name} {}", on.format("%d.%m."));
            }
            rows
        };
        assert_ends("as it is", &schedule("Do", 0), ["09-08", "11-26"]);
        for name in ["Fr", "So"] {
            let asked = ["09-08", "11-24 or 11-26"];
            assert_ends("the last one", &schedule(name, 11), asked);
        }
        // Wednesdays and Sundays in Spanish, and Saturdays and Sundays in French.
        for (names, days) in [(["Mi", "Do"], [1, 5]), (["Sa", "Di"], [4, 5])] {
            let mut rows = rows(|_| Some(CLASS));
            for (at, row) in rows.iter_mut().enumerate() {
                let on = format!("{}, 2026", row[1]);
                let on = NaiveDate::parse_from_str(&on, "%B %d, %Y").unwrap();
                let on = add_days(on, days[at % 2] - 2 * (at as i64 % 2));
                row[1] = format!("{} {}", names[at % 2], on.format("%d.%m."));
            }
            for text in tables(&HEADING, &rows) {
                assert!(ends(&text)[1].contains("11-29"), "{:?} {text}", ends(&text));
            }
        }
        // "Do 3.4." is an exercise of another chapter than the week's date.
        let mut exercises = rows(|_| None);
        for week in (1..=12).rev() {
            let exercise = format!("Do {}.{}.", week % 5 + 2, week % 7 + 1);
            exercises.insert(week, ["".into(), exercise, "at home".into(), "".into()]);
        }
        assert_ends("exercises", &exercises, ["09-08", "11-24"]);
        // Nor is it the day of another week, or of a week in a list of work.
        exercises[4][1] = "Do 2.12.".into();
        assert_ends("an exercise in December", &exercises, ["09-08", "11-24"]);
        let homework: Vec<String> = (1..=12)
            .map(|week| format!("Week {week}: Do {week}.12."))
            .collect();
        for text in tables(&HEADING, &rows(|_| None)) {
            let text = format!("{text}\nHomework\n{}", homework.join("\n"));
            assert_eq!(ends(&text), ["09-08", "11-24"], "{text}");
            let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}\n\n{text}");
            let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
            assert_eq!(found.not_shown, [], "{text}");
        }
        // The last week's own day isn't read.
        let mut last = rows(|_| None);
        last[11][1] = "Do 26.11.".into();
        for text in tables(&HEADING, &last) {
            let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}\n\n{text}");
            let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
            let unread = |what: &NotShown| what.code == NotShownCode::UnreadDate;
            assert!(found.not_shown.iter().any(unread), "{text}");
        }
    }

    /// "TU" is a tutorial, and "T" one beside "L", where the numbered rows don't name their days.
    #[test]
    fn a_short_name_may_be_something_else_than_a_weekday() {
        let asked = ["09-08", "11-26 or 11-24"];
        let type_column = ["Week", "Date", "Topic", "Type"];
        for (class, other) in [
            ("LE", "TU"),
            ("L", "T"),
            ("L", "F"),
            ("VL", "SA"),
            ("VO", "MI"),
            ("Lecture", "Do"),
            // (Thursday, as the rows below are.)
            ("LE", "TH"),
            ("L", "R"),
            // A Tuesday in French and a Thursday in German.
            ("MA", "DO"),
            ("", "Th"),
            // Only one of them is its own row's day.
            ("T", "W"),
            ("M", "R"),
        ] {
            let mut rows = rows(|_| Some(CLASS));
            for (at, row) in rows.iter_mut().enumerate() {
                row[3] = [class, other][at % 2].into();
            }
            for text in tables(&type_column, &rows) {
                assert_eq!(ends(&text), asked, "{text}");
            }
            for words in ["", ": Roads", " Roads", " 5", " session"] {
                let mut topics = rows.clone();
                for (at, row) in topics.iter_mut().enumerate() {
                    if at % 2 == 1 {
                        row[2] = format!("{other}{}", words.replace("Roads", &row[2]));
                    }
                    row[3].clear();
                }
                assert_ends(&format!("{other}{words}"), &topics, asked);
            }
        }
        // Where the date has its weekday, a short name is no other one.
        for in_date in [true, false] {
            let mut named = rows(|_| Some(CLASS));
            for (at, row) in named.iter_mut().enumerate() {
                let kind = ["LE", "TH"][at % 2];
                row[1] = format!("{}, {}", ["Tue", "Thu"][at % 2], row[1]);
                match in_date {
                    true => row[1] += &format!(" ({kind})"),
                    false => row[3] = kind.into(),
                }
            }
            for text in tables(&type_column, &named) {
                assert_eq!(ends(&text), asked, "{text}");
            }
        }
        // A letter behind other words counts for none, nor does the one of a few topics.
        let letters = rows(|week| Some(["Clay A", "Glazes A", "Kilns A"][week as usize % 3]));
        assert_ends("a letter", &letters, asked);
        let mut few = rows(|_| Some(CLASS));
        for row in few.iter_mut().skip(1).step_by(6) {
            row[2] = format!("L'art des {}", row[2]);
        }
        assert_ends("an article", &few, ["09-08", "11-26"]);
        let mut letters = rows(|_| Some(CLASS));
        for row in letters.iter_mut().skip(1).step_by(2) {
            row[2] += " A";
        }
        assert_ends("topics with a letter", &letters, ["09-08", "11-26"]);
        for row in letters.iter_mut().skip(1).step_by(2) {
            row[2] = "Lecture B".into();
        }
        assert_ends("the second lecture", &letters, ["09-08", "11-26"]);
    }

    /// The other days of the week are classes.
    #[test]
    fn only_one_of_the_weeks_rows_is_the_same() {
        let mut three = Vec::new();
        for pair in rows(|_| Some(CLASS)).chunks(2) {
            three.extend(pair.to_vec());
            let mut more = pair[1].clone();
            let week = i64::try_from(three.len() / 3).unwrap();
            let on = add_days(day("2026-09-12"), 7 * week);
            more[1] = on.format("%B %-d").to_string();
            more[2] = "TA session".into();
            three.push(more);
        }
        assert_ends("at the end", &three, ["09-08", "11-28 or 11-26"]);
        // Before the week's second class, and on the day of one.
        let mut between = three.clone();
        for week in between.chunks_mut(3) {
            (week[1][2], week[2][2]) = (week[2][2].clone(), week[1][2].clone());
        }
        assert_ends("between", &between, ["09-08", "11-28"]);
        let mut same_day = between;
        for week in same_day.chunks_mut(3) {
            week[1][1] = week[0][1].clone();
        }
        assert_ends("on the first day", &same_day, ["09-08", "11-28"]);
    }

    /// Only a row with a class is one to choose. Its day may follow from the other rows.
    #[test]
    fn a_numbered_row_without_a_class_is_no_choice() {
        let mut rows = rows(|week| Some(if week == 12 { "Review" } else { CLASS }));
        rows[22][2] = "No class".into();
        assert_ends("no class", &rows, ["09-08", "11-26 or 11-19"]);
        rows.remove(21);
        rows[20][1] = String::new();
        assert_ends("no day", &rows, ["09-08", "11-26 or 11-17"]);
    }

    /// The rows of a table in another material aren't the schedule's.
    #[test]
    fn the_rows_of_another_material_are_no_classes() {
        let rows = rows(|_| None);
        let labs = [
            ["11", "November 17", "Lab 11", ""],
            ["12", "November 24", "Lab 12", ""],
            ["", "December 1", "Make-up", ""],
        ];
        let labs = labs.map(|row| row.map(String::from));
        let outlines = tables(&HEADING, &rows);
        for (outline, labs) in outlines.iter().zip(tables(&["Week", "Date", "Lab"], &labs)) {
            let outline = format!("DEMO101 Demo, Fall 2026\n{EXAMS}\n\n{outline}");
            let labs = format!("Labs\n\n{labs}");
            let found = inputs(&[("outline", &outline), ("labs", &labs)], FALL).scan(None);
            let found = found.unwrap();
            let days = |asked: &CalendarConflict| {
                let days = asked.options.iter().map(|option| option.date.to_string());
                days.collect::<Vec<_>>()
            };
            let asked: Vec<_> = found.conflicts.iter().map(days).collect();
            assert!(asked.is_empty(), "{asked:?}");
            let last = found.calendar.segments[0].last_class;
            assert_eq!(last, Some(day("2026-11-24")));
        }
    }

    #[test]
    fn the_rows_of_another_table_are_no_classes() {
        for text in tables(&HEADING, &rows(|_| None)) {
            let border = if text.contains('|') { " | " } else { "\t" };
            let guests = [
                ["A. Demo", "11", "November 19"],
                ["B. Demo", "", "December 1"],
            ];
            for (heading, rows) in [
                (
                    ["Quiz", "Date", "Weight"],
                    &[["Quiz 4", "December 1", "5%"]][..],
                ),
                (["Work", "Week", "Date"], &[["Portfolio", "", "December 1"]]),
                (["Guest", "Week", "Date"], &guests[1..]),
                (["Guest", "Week", "Date"], &guests),
            ] {
                let rows: String = rows.iter().map(|row| row.join(border) + "\n").collect();
                let heading = heading.join(border);
                let text = format!("{text}\nOther\n{heading}\n{rows}");
                assert_eq!(ends(&text), ["09-08", "11-24"], "{text}");
            }
        }
    }

    #[test]
    fn a_stated_day_settles_the_second_class_unless_the_table_goes_on_after_it() {
        let last_only = rows(|week| (week == 12).then_some(CLASS));
        for text in tables(&HEADING, &last_only) {
            for (said, last) in [("November 26", "11-26"), ("November 24", "11-24 or 11-26")] {
                let text = format!("Last class: {said}, 2026.\n\n{text}");
                assert_eq!(ends(&text), ["09-08", last], "{text}");
            }
            // One question, with each day once.
            let said = "Last class: November 24, 2026.\nLast class: November 26, 2026.";
            let text = format!("{said}\n\n{text}");
            assert_eq!(ends(&text), ["09-08", "11-24 or 11-26"], "{text}");
        }
    }

    /// A row between the two halves of a full-year course may be the second one's first class.
    #[test]
    fn the_second_half_has_a_first_class_too() {
        let half = |from: &str, weeks: std::ops::RangeInclusive<i64>| {
            let (from, first) = (day(from), *weeks.start());
            let row = move |week: i64| {
                let on = add_days(from, 7 * (week - first));
                let on = on.format("%B %-d").to_string();
                [week.to_string(), on, format!("Clay {week}"), String::new()]
            };
            weeks.map(row).collect::<Vec<_>>()
        };
        for (on, topic, expected) in [
            ("January 5", "Harbours", vec!["2027-01-12", "2027-01-05"]),
            ("January 5", "No class", vec![]),
            ("December 10", "Exams begin", vec![]),
        ] {
            let between = vec![["", on, topic, ""].map(String::from)];
            let rows = [
                half("2026-09-08", 1..=12),
                between,
                half("2027-01-12", 13..=24),
            ]
            .concat();
            for text in tables(&HEADING, &rows) {
                let text = format!("DEMO101 Demo, Fall 2026 to Winter 2027\n\n{text}");
                let found = inputs(&[("outline", &text)], FALL).scan(None).unwrap();
                let asked = found.conflicts.iter();
                let asked = asked.filter(|asked| asked.kind == DateKind::FirstClass);
                let days = asked.flat_map(|asked| asked.options.iter());
                let days: Vec<String> = days.map(|option| option.date.to_string()).collect();
                assert_eq!(days, expected, "{text}");
            }
        }
    }
}
