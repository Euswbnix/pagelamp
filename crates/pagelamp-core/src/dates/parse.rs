//! The date grammar: dates as course materials write them (docs/design/v0.3-course-calendar.md
//! §7.2, §7.5 V4/V5). Used by the calendar validator (a proposed date must parse from its
//! quote) and the deterministic syllabus scan. Pure; no clock.
//!
//! Recognised, case-insensitively:
//! - English month names and abbreviations, with or without a dot ("Sept. 8", "September
//!   8th, 2026", "8 Sept"), with an optional weekday before or after ("Tuesday, Sept. 8",
//!   "Sept 8 (Tue)");
//! - French dates, day first ("le mardi 8 septembre 2026", "1er déc."): month names and their
//!   abbreviations, with or without accents. "mars" counts in lower case only (in English text
//!   "4 Mars" is about the planet);
//! - as spreadsheets write them ("14-Sep", "14-Sep-2026", "Sep-14");
//! - German dates, day first with a dot ("Mittwoch, den 14. Oktober 2026", "26.–30. Okt."), also
//!   in numbers ("14.10.2026", "Mi, 14.10.", "am 13. und 20.10."), only where something shows
//!   that the text is German (`german_dates`): in English "… up to 25. September 8 is …" ends one
//!   sentence and starts another, and "3.10." is a section;
//! - ISO dates ("2026-09-08", "2026/09/08");
//! - Chinese dates ("9月8日", "2026年9月8日", "9月8日（周二）");
//! - numeric dates "9/22" or "22/9" (optionally "/2026" or "/26"): only when unambiguous (one
//!   part is above 12), or when the same material has an unambiguous numeric date that fixes
//!   the order (`numeric_order`). "9/8" alone is rejected; "24/7" is a date only in a material
//!   that writes the day first.
//! - ranges: "Oct 26–30", "Oct 26 - Nov 1", "October 26 to November 1", "Mon Oct 26 – Fri Oct
//!   30", "10月26日至30日", "Dec. 10-22, 2026" (a trailing year applies to both ends), and
//!   ranges that name the month once, at the end ("the 26th to the 30th of October", "26–30
//!   October", "du 26 au 30 octobre"), unless the first number may be a week, a lecture or a
//!   chapter ("Week 3 – 14 September").
//! - a month or weekday name broken by a hyphen at the end of a line ("Decem-" / "ber 2").
//!
//! A date without a year is a `PartialDate`; `place_first` / `place_after` choose its year as
//! V5 says: relative to the course, and checked against a weekday when the text names one.
//!
//! Week tokens for schedule tables (`week_number`, `leading_week_number`) accept Week 0,
//! unlike `timeline::parse_week_hint` (material titles, 1-based).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::{Captures, Regex};
use unicode_normalization::UnicodeNormalization;

use super::{add_days, days_between};

/// A date as written: the year may be missing, the weekday is what the text says (if any).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartialDate {
    pub year: Option<i32>,
    pub month: u32,
    pub day: u32,
    pub weekday: Option<Weekday>,
}

impl PartialDate {
    fn new(year: Option<i32>, month: u32, day: u32, weekday: Option<Weekday>) -> Option<Self> {
        // February 29 is checked with the year when it is placed.
        let possible = (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && NaiveDate::from_ymd_opt(2024, month, day).is_some();
        possible.then_some(PartialDate {
            year,
            month,
            day,
            weekday,
        })
    }
}

/// How a date was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateForm {
    Iso,
    MonthName,
    Chinese,
    Numeric,
}

/// A date (or range) found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateMention {
    pub start: PartialDate,
    /// The end of a range ("Oct 26–30" → Oct 30).
    pub end: Option<PartialDate>,
    /// Byte range in the text given to `find_dates`.
    pub range: Range<usize>,
    pub form: DateForm,
}

/// How the numeric dates in a material are read: the order its dates with slashes show, and
/// whether it is German, or only the names of its weekdays are. These are two facts: a timetable of
/// German books may write "9/8".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericOrder {
    /// "9/22" = September 22.
    MonthFirst,
    /// "22/9" = September 22.
    DayFirst,
    /// The material is German: "3.11." and "3. November" are days also where nothing else in
    /// the line shows it. Nothing shows the order of "3/11".
    German,
    /// German, and "9/22" = September 22.
    GermanMonthFirst,
    /// German, and "22/9" = September 22.
    GermanDayFirst,
    /// In another language, with German weekdays: "Do 10.09." is a Thursday, and no exercise to do
    /// (`has_german_days`). Nothing shows the order of "3/11".
    GermanDays,
    /// With German weekdays, and "9/22" = September 22.
    GermanDaysMonthFirst,
    /// With German weekdays, and "22/9" = September 22.
    GermanDaysDayFirst,
}

impl NumericOrder {
    /// Whether the month comes first in "9/8"; None: nothing shows it.
    fn month_first(self) -> Option<bool> {
        use NumericOrder as Order;
        match self {
            Order::MonthFirst | Order::GermanMonthFirst | Order::GermanDaysMonthFirst => Some(true),
            Order::DayFirst | Order::GermanDayFirst | Order::GermanDaysDayFirst => Some(false),
            Order::German | Order::GermanDays => None,
        }
    }

    fn is_german(self) -> bool {
        use NumericOrder as Order;
        matches!(
            self,
            Order::German | Order::GermanMonthFirst | Order::GermanDayFirst
        )
    }

    /// The same order, and "Di 13.09." is a day whatever "Di" is. In French it is a Sunday, so its
    /// weekday may be wrong.
    pub(crate) fn with_german_days(order: Option<NumericOrder>) -> NumericOrder {
        use NumericOrder as Order;
        match order {
            None => Order::GermanDays,
            Some(Order::MonthFirst) => Order::GermanDaysMonthFirst,
            Some(Order::DayFirst) => Order::GermanDaysDayFirst,
            Some(german) => german,
        }
    }

    fn has_german_days(self) -> bool {
        use NumericOrder as Order;
        self.is_german()
            || matches!(
                self,
                Order::GermanDays | Order::GermanDaysMonthFirst | Order::GermanDaysDayFirst
            )
    }
}

const WEEKDAY: &str = r"(?:mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:r(?:s(?:day)?)?)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?)\.?";
const MONTH: &str = r"(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)";
const FRENCH_WEEKDAY: &str = r"(?:lun(?:di)?|mar(?:di)?|mer(?:c(?:redi)?)?|jeu(?:di)?|ven(?:d(?:redi)?)?|sam(?:edi)?|dim(?:anche)?)\.?";
const FRENCH_MONTH: &str = r"(?:janv(?:ier)?|f[ée]v(?:r(?:ier)?)?|(?-i:mars)|avr(?:il)?|mai|juin|juil(?:l(?:et)?)?|ao[ûu]t|sept(?:embre)?|oct(?:obre)?|nov(?:embre)?|d[ée]c(?:embre)?)";

const GERMAN_WEEKDAY: &str = r"(?:mo(?:ntags?)?|di(?:enstags?)?|mi(?:ttwochs?)?|do(?:nnerstags?)?|fr(?:eitags?)?|sa(?:mstags?)?|sonnabends?|so(?:nntags?)?)\.?";
/// German names that are no English or French ones.
const GERMAN_ONLY_MONTH: &str =
    r"(?:januar|jänner|februar|märz|maerz|mrz|juni|juli|okt(?:ober)?|dez(?:ember)?)";
/// Names and abbreviations that English or French has too.
const SHARED_MONTH: &str =
    r"(?:jan|feb|apr(?:il)?|mai|jun|jul|aug(?:ust)?|sep(?:t(?:ember)?)?|nov(?:ember)?)";

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid date regex")
}

/// "Tuesday, September 8th, 2026", "Sept. 8", "Sept 8 (Tue)"; of "Thursday and Friday, October
/// 15–16" the first weekday is the first day's.
static MONTH_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{WEEKDAY})(?:\s+(?:and|to)\s+{WEEKDAY}|\s*[-–—]\s*{WEEKDAY})?\s*,?\s+)?(?P<mon>{MONTH}\.?)\s+(?P<day>\d{{1,2}})(?:st|nd|rd|th)?(?-u:\b)(?:\s*\(\s*(?P<wd2>{WEEKDAY})\s*\))?(?:\s*,?\s*(?P<year>\d{{4}})(?-u:\b))?"
    ))
});

/// "8 September 2026", "Tue 8 Sept", "8th of October".
static DAY_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{WEEKDAY})\s*,?\s+)?(?P<day>\d{{1,2}})(?:st|nd|rd|th)?\s+(?:of\s+)?(?P<mon>{MONTH})(?-u:\b)(?:(?P<dot>\.)?\s*,?\s*(?P<year>\d{{4}})(?-u:\b))?"
    ))
});

/// "8 septembre 2026", "mardi 8 sept.", "le 1er décembre".
static FRENCH: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{FRENCH_WEEKDAY})\s*,?\s+(?:le\s+)?)?(?P<day>\d{{1,2}})(?:er)?\s+(?P<mon>{FRENCH_MONTH})(?-u:\b)(?:(?P<dot>\.)?\s*,?\s*(?P<year>\d{{4}})(?-u:\b))?"
    ))
});

/// "14-Sep", "Mon 14-Sep-2026".
static DASHED_DAY_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{WEEKDAY})\s*,?\s+)?(?P<day>\d{{1,2}})-(?P<mon>{MONTH}|{FRENCH_MONTH})(?:-(?P<year>\d{{4}}|\d{{2}}))?(?-u:\b)"
    ))
});

/// "Sep-14", "Sep-14-2026".
static DASHED_MONTH_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{WEEKDAY})\s*,?\s+)?(?P<mon>{MONTH})-(?P<day>\d{{1,2}})(?:-(?P<year>\d{{4}}))?(?-u:\b)"
    ))
});

/// "2026-09-08", "2026/09/08".
static ISO: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?-u:\b)(?P<year>\d{4})[-/](?P<mon>\d{1,2})[-/](?P<day>\d{1,2})(?-u:\b)")
});

/// "9月8日", "2026年9月8日", "9月8日（周二）".
static CHINESE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?:(?P<year>\d{4})\s*年\s*)?(?P<mon>\d{1,2})\s*月\s*(?P<day>\d{1,2})\s*[日号號](?:\s*[（(]?\s*(?:星期|周|週|礼拜|禮拜)(?P<cwd>[一二三四五六日天])\s*[）)]?)?",
    )
});

/// "9/22", "22/9/2026", "Tue 9/22".
static NUMERIC: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?:(?-u:\b)(?P<wd>{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+)?(?-u:\b)(?P<a>\d{{1,2}})/(?P<b>\d{{1,2}})(?:/(?P<year>\d{{4}}|\d{{2}}))?(?-u:\b)(?:\s*\(\s*(?P<wd2>{WEEKDAY})\s*\))?"
    ))
});

/// Between the ends of a range.
static RANGE_JOIN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:-+|–+|—+|~|～|to|through|thru|until|till|至|到|au|jusqu['’]au)\s*(?:(?:the|le)\s+)?",
    )
});

/// "bis", "bis zum", "bis einschl.", before the last day of a range.
const GERMAN_BIS: &str =
    r"bis(?:\s+(?:einschlie(?:ß|ss)lich|einschl\.?|inklusive|inkl\.?))?(?:\s+(?:zum|zu\s+dem))?";

/// "26. Oktober bis (zum) 30. Oktober".
static GERMAN_UNTIL: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)^\s*,?\s*{GERMAN_BIS}\s+(?:den\s+)?")));

/// A bare end day after a range joiner: "30", "30th", "Fri 30", "30日", "30, 2026".
static END_DAY: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)^(?:(?P<wd>{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+)?(?P<day>\d{{1,2}})(?:st|nd|rd|th)?(?:\s*[日号號])?(?:\s*,\s*(?P<year>\d{{4}}))?"
    ))
});

/// What must not follow a bare end day: then it is the start of something else (a time, a
/// longer number, another date). A colon that ends the phrase ("October 26 to 30: no
/// classes") isn't a time.
static NOT_A_BARE_DAY: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)^(?:\d|\s*(?:/|:\d|\.\d|{MONTH}(?-u:\b)|{FRENCH_MONTH}(?-u:\b)|月|[ap]\.?m(?-u:\b)|h(?:\d|(?-u:\b))))"
    ))
});

/// After a number in a list: it counts something ("October 13 and 15 points").
static COUNTED: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*-?\s*(?:%|(?:percent|points?|pts|marks?|min(?:ute)?s?|hours?|hrs?|students?|people|pages?|pp|questions?|problems?|weeks?|days?|times|credits?|words?|others?|more|minuten|stunden?|std|pl[äa]tze|personen|teilnehmer(?:innen)?|teilnehmende|studierende|seiten|punkte|prozent|fragen|aufgaben)(?-u:\b))",
    )
});

/// The first day of a range whose month follows its last day: "26–" before "30 October", "the
/// 26th to the " before "30th of October".
static FIRST_DAY: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?:^|[^\w/.,:$-])(?:(?P<wd>{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+)?(?P<day>\d{{1,2}})(?P<ordinal>st|nd|rd|th|er)?(?:(?P<dash>\s*(?:-|–|—|~)\s*)|\s+(?:to|through|thru|until|till|au|jusqu['’]au)\s+(?:(?:the|le)\s+)?)$"
    ))
});

/// A word that numbers things: the number after it isn't a day ("Week 3-14 September"), also
/// after a colon or a dash ("Week: 3 - 14 September").
static NUMBERING_WORD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?:(?-u:\b)(?:week|wk|lecture|lec|lesson|class|session|seminar|workshop|meeting|unit|chapter|chap|ch|module|topic|part|section|sec|page|pg|pp|p|paper|assignment|homework|essay|project|presentation|midterm|quiz|test|exam|lab|tutorial|tut|problem|set|reading|group|room|day|no|nos|semaine|sem|cours|s[ée]ance|examen|chapitre|partie|salle|jour|woche|sitzung|vorlesung|kapitel|termin|teil|raum|blatt|nr)s?\.?|#|[周週第章])\s*[-–—:]?\s*$",
    )
});

/// "No class" and "first class" before a day: the class isn't numbered by it.
static NO_CLASS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:no|first|last)\s+(?:class(?:es)?|lectures?|seminars?|sessions?)\s*[:–—-]?\s*$",
    )
});

/// Days off or of exams with a name, not a number: "Reading week 26–30 October", "Exams 10–22
/// December". "Exam 1 – 14 October" and "Reading 3 – 14 September" are numbered.
static NAMED_WEEK: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:(?:reading|study|exam|examination|revision)(?:\s+(?:week|period|break)\s*:?|\s*:)|(?:break|exams|examinations|examens|semaine\s+de\s+(?:lecture|rel[âa]che))\s*:?)\s*$",
    )
});

/// What may come before "26 – 30 October"; any other word may be numbered by the 26 ("Essay 2
/// – 14 September", "Case 3–14 October").
static BEFORE_DAYS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?:[^\w\s#]|(?-u:\b)(?:from|between|on|of|the|is|are|be|runs?|held|dates?|period|breaks?|recess|vacations?|holidays?|off|thanksgiving|easter|christmas|no\s+(?:class(?:es)?|lectures?|teaching)|exams|examinations|closed|du|les?|entre|est|examens|cong[ée]s?|vacances|rel[âa]che))\s*$",
    )
});

/// Days from the first to the last of a week written as a range: Monday to Friday, or to the
/// weekend. A number this near before a date is hardly a lecture's or a case's.
const WEEKS_SPAN: std::ops::RangeInclusive<u32> = 4..=6;

/// After a number: it is a time, not a day ("28 September 10:00", "10.30", "10 am", "14 h").
static TIME_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^(?:[:.]\d{2}(?-u:\b)|\s*(?:[ap]\.?m(?-u:\b)|h(?:\d{2})?(?-u:\b)|uhr(?-u:\b)))")
});

/// Two-digit years a date may be written with ("28 Sep 26").
const SHORT_YEARS: std::ops::RangeInclusive<u32> = 20..=40;
/// A number above this that opens a line is hardly its week's.
const LAST_ROW_NUMBER: u32 = 16;

/// How far before a date its range's first day may start, in bytes.
const FIRST_DAY_REACH: usize = 48;

/// The names `normalise` puts together again when a line broke them.
static FULL_NAME: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:january|february|march|april|june|july|august|september|october|november|december|monday|tuesday|wednesday|thursday|friday|saturday|sunday|janvier|f[ée]vrier|avril|juillet|septembre|octobre|novembre|d[ée]cembre|lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche|januar|februar|oktober|dezember|montag|dienstag|mittwoch|donnerstag|freitag|samstag|sonnabend|sonntag)$",
    )
});

/// Two pieces of a word around a hyphen, the second perhaps on the next line.
static BROKEN_WORD: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?-u:\b)(?P<a>\p{L}{1,9})-\s*(?P<b>\p{L}{1,8})(?-u:\b)"));

/// Full-width digits, the full-width slash, odd spaces and hyphens to their ASCII forms;
/// accents written as combining marks to one letter; Markdown's underscores around words ("_No
/// class_") away; and a month or weekday name a line end broke ("Decem-" / "ber") back to one
/// word. `find_dates` works on (and reports byte ranges into) this normalised text; normalised
/// text stays as it is, so that ranges point into it.
pub fn normalise(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from_digit(u32::from(c) - u32::from('０'), 10).unwrap_or(c),
            '／' => '/',
            '\u{00a0}' | '\u{2009}' | '\u{202f}' | '\u{3000}' => ' ',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2212}' => '-',
            other => other,
        })
        .collect();
    let has_marks = text.contains(['\u{0300}', '\u{0301}', '\u{0302}', '\u{0308}']);
    let mut text: String = if has_marks {
        text.nfc().collect()
    } else {
        text
    };
    if text.contains('_') {
        text = without_emphasis(&text);
        // (A mark can stand next to its letter only now.)
        if has_marks {
            text = text.nfc().collect();
        }
    }
    // Until nothing changes: a word put together can free the next one's first piece.
    while text.contains('-') {
        let joined = BROKEN_WORD.replace_all(&text, |captures: &Captures<'_>| {
            let word = format!("{}{}", &captures["a"], &captures["b"]);
            if FULL_NAME.is_match(&word) {
                word
            } else {
                captures[0].to_string()
            }
        });
        if joined == text {
            break;
        }
        text = joined.into_owned();
    }
    text
}

/// `text` without the underscores at the edge of a word; those inside a name stay.
fn without_emphasis(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('_') {
        let (before, from) = rest.split_at(at);
        let after = from.trim_start_matches('_');
        out.push_str(before);
        let in_word =
            before.ends_with(char::is_alphanumeric) && after.starts_with(char::is_alphanumeric);
        if in_word {
            out.push_str(&from[..from.len() - after.len()]);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The order numeric dates have in `material`: fixed by the unambiguous ones ("9/22" → month
/// first, "22/9" → day first). One is enough with a year, a weekday or its week's number beside
/// it ("Week 3 (9/22)"); without, it takes two different days, since "10/20" may be a mark.
/// None when there are none, or when both kinds appear, and neither the material nor its weekdays
/// are German. Dates with dots never show the order of "9/8".
pub fn numeric_order(material: &str) -> Option<NumericOrder> {
    static NUMBERED_WEEK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:week|wk|semaine)\s*\d{1,2}|第\s*\d{1,2}\s*[周週])[\s(（:：|–—-]*$",
        )
    });
    let text = normalise(material);
    // The days shown to come after the month, and those before it.
    let (mut after, mut before) = (Vec::new(), Vec::new());
    let mut sure = [false; 2];
    for captures in NUMERIC.captures_iter(&text) {
        let (Some(a), Some(b)) = (number(&captures, "a"), number(&captures, "b")) else {
            continue;
        };
        let whole = captures.get(0).map_or(0..0, |whole| whole.range());
        if is_round_the_clock(&captures) || is_part_of_a_number(&text, &captures) {
            continue;
        }
        let (days, day, at) = match (a, b) {
            (1..=12, 13..=31) => (&mut after, b, 0),
            (13..=31, 1..=12) => (&mut before, a, 1),
            _ => continue,
        };
        if !days.contains(&day) {
            days.push(day);
        }
        sure[at] |= ["year", "wd", "wd2"]
            .iter()
            .any(|name| captures.name(name).is_some())
            || NUMBERED_WEEK.is_match(&text[..whole.start]);
    }
    let shown = (sure[0] || after.len() > 1, sure[1] || before.len() > 1);
    use NumericOrder as Order;
    let [month_first, day_first, unknown] = if is_german(&text) {
        [
            Some(Order::GermanMonthFirst),
            Some(Order::GermanDayFirst),
            Some(Order::German),
        ]
    } else if has_german_days(&text) {
        [
            Some(Order::GermanDaysMonthFirst),
            Some(Order::GermanDaysDayFirst),
            Some(Order::GermanDays),
        ]
    } else {
        [Some(Order::MonthFirst), Some(Order::DayFirst), None]
    };
    match shown {
        (true, false) => month_first,
        (false, true) => day_first,
        _ => unknown,
    }
}

/// "08/25" in "2026/08/25", "1/13" in "2.1/13".
fn is_part_of_a_number(text: &str, numeric: &Captures<'_>) -> bool {
    let (Some(first), Some(whole)) = (numeric.name("a"), numeric.get(0)) else {
        return false;
    };
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let mut before = text[..first.start()].chars().rev();
    let mut after = text[whole.end()..].chars();
    before.next().is_some_and(|c| matches!(c, '/' | '-' | '.')) && digit(before.next())
        || after.next().is_some_and(|c| matches!(c, '/' | '-' | '.')) && digit(after.next())
}

/// "24/7", which is a date only where the day comes first.
fn is_round_the_clock(numeric: &Captures<'_>) -> bool {
    let is = |name: &str, value: u32| number(numeric, name) == Some(value);
    is("a", 24) && is("b", 7) && numeric.name("year").is_none()
}

/// Every date and date range in `text` (normalised first; ranges point into the normalised
/// text), in order. Ambiguous numeric dates are left out unless `order` says how to read them.
pub fn find_dates(text: &str, order: Option<NumericOrder>) -> Vec<DateMention> {
    dates_in(&normalise(text), order)
}

/// `text` with a bar for each tab, the border between two cells of a row: "Final exam", "December",
/// "30%" name no day. Only a weekday may have its own cell. (Positions stay.)
pub(crate) fn with_bars(text: &str) -> Cow<'_, str> {
    if !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let mut bars = text.replace('\t', "|").into_bytes();
    for inside in tabs_in_dates(text) {
        for at in inside.filter(|at| text.as_bytes()[*at] == b'\t') {
            bars[at] = b'\t';
        }
    }
    String::from_utf8(bars).map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Where a tab is no border: behind a weekday, in "Week\t1 Sept 8", and inside a day or a stretch of
/// days that has its year or a label ("December\t8, 2026", "Exams: December 10\t–\t22"). Others may
/// be cells: "Final exam", "December", "30"; "Oct 20", "–", "12 pages".
fn tabs_in_dates(text: &str) -> Vec<Range<usize>> {
    static DATES: LazyLock<[Regex; 4]> = LazyLock::new(|| {
        let month = format!("(?:{MONTH}|{FRENCH_MONTH}|{GERMAN_ONLY_MONTH}|{SHARED_MONTH})");
        // (Not the short "mar.", which is March, too.)
        let weekday = format!(
            r"(?:{WEEKDAY}|{GERMAN_WEEKDAY}|(?:lun(?:di)?|mardi|mer(?:credi)?|jeu(?:di)?|ven(?:dredi)?|sam(?:edi)?|dim(?:anche)?)\.?)"
        );
        let label = format!(r"(?i)(?P<label>:\s*(?:{weekday}\s*,?\s+)?)?(?-u:\b)");
        let year = r"(?P<year>\s*,?\s*20\d\d(?-u:\b))?";
        let day = r"\d{1,2}(?:st|nd|rd|th|er|\.)?";
        [
            format!(r"(?i)(?-u:\b){weekday}\t"),
            format!(r"(?i)(?-u:\b)(?:week|wk|semaine|woche)\t\d{{1,2}}[^\S\t]+{month}\.?\s+\d"),
            format!(r"{label}(?:{month}\.?\t{day}|{day}\t{month})(?-u:\b){year}"),
            format!(
                r"{label}(?:{month}\.?\s+)?{day}(?:\s+{month}\.?)?\s*[-–—]\s*(?:{month}\.?\s+)?{day}(?-u:\b)(?:\s+{month}(?-u:\b))?{year}"
            ),
        ]
        .map(|pattern| regex(&pattern))
    });
    // ("Final exam: December" and "30 marks" are two cells.)
    static COUNTED: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[^\S\t]*(?:%|(?:percent|points?|pts|marks?|hours?|hrs?|min(?:utes?)?|questions?|pages?|pp|pour\s+cent|heures?|prozent|punkte?|stunden?|minuten|fragen|seiten?)(?-u:\b))",
        )
    });
    let [weekday, week, day, days] = &*DATES;
    let plain = [weekday, week].into_iter().flat_map(|date| {
        let found = date.find_iter(text);
        found.map(|found| found.range())
    });
    let dated = [day, days].into_iter().flat_map(|date| {
        let found = date.captures_iter(text).filter_map(|found| {
            let range = found.get(0)?.range();
            let is_count = COUNTED.is_match(&text[range.end..]);
            let label = found.name("label").filter(|_| !is_count);
            let is_date = found.name("year").or(label).is_some();
            is_date.then_some(range)
        });
        found.collect::<Vec<_>>()
    });
    plain.chain(dated).collect()
}

/// `find_dates` in normalised text, or in a piece cut out of it: the ranges point into `text`
/// itself. (A piece need not be normalised any more: "_Course" of "Nov 9_Course".)
pub(crate) fn dates_in(text: &str, order: Option<NumericOrder>) -> Vec<DateMention> {
    let text = &*with_bars(text);
    let month_first = order.and_then(NumericOrder::month_first);
    let mut found: Vec<DateMention> = Vec::new();
    for pattern in [
        &*MONTH_FIRST,
        &*DAY_FIRST,
        &*FRENCH,
        &*DASHED_DAY_FIRST,
        &*DASHED_MONTH_FIRST,
    ] {
        for captures in pattern.captures_iter(text) {
            found.extend(month_name_date(text, &captures));
        }
    }
    found.extend(german_dates(text, order, &found));
    // "September 10:00" names no day.
    found.retain(|m| !is_time(text, m));
    for captures in ISO.captures_iter(text) {
        found.extend(simple_date(&captures, DateForm::Iso, None));
    }
    for captures in CHINESE.captures_iter(text) {
        let weekday = captures
            .name("cwd")
            .and_then(|m| chinese_weekday(m.as_str()));
        found.extend(simple_date(&captures, DateForm::Chinese, weekday));
    }
    for captures in NUMERIC.captures_iter(text) {
        if month_first == Some(false) || !is_round_the_clock(&captures) {
            found.extend(numeric_date(&captures, month_first));
        }
    }
    // Overlapping matches: keep the earliest-starting (the longest on a tie); month names
    // that can go with the number on either side of them, as `month_name_readings` says.
    found.sort_by_key(|m| (m.range.start, std::cmp::Reverse(m.range.end)));
    let mut kept: Vec<DateMention> = Vec::new();
    let mut run: Vec<DateMention> = Vec::new();
    for mention in found {
        let overlaps = run
            .last()
            .is_some_and(|last| mention.range.start < last.range.end);
        if !overlaps {
            kept.extend(month_name_readings(text, std::mem::take(&mut run)));
            run.push(mention);
            continue;
        }
        let names_month = |m: &DateMention| m.form == DateForm::MonthName;
        let runs_on = run
            .last()
            .is_some_and(|last| mention.range.end > last.range.end && names_month(last));
        if runs_on && names_month(&mention) {
            run.push(mention);
        }
    }
    kept.extend(month_name_readings(text, run));
    let kept = without_overlaps(text, kept);
    let dates = with_listed_days(text, join_ranges(text, kept));
    join_between(text, without_open_ends(text, dates))
}

/// Each date begins where the one before it has ended: "mar" in "2 Mar 29 Nov" is the first
/// one's month, and no mardi. One that has no day of its own left is none.
fn without_overlaps(text: &str, dates: Vec<DateMention>) -> Vec<DateMention> {
    let mut out: Vec<DateMention> = Vec::with_capacity(dates.len());
    for mut date in dates {
        let from = out.last().map_or(0, |last| last.range.end);
        if date.range.start < from {
            let rest = text.get(from..date.range.end);
            let Some(day) = rest.and_then(|rest| rest.find(char::is_numeric)) else {
                continue;
            };
            date.range.start = from + day;
            date.start.weekday = None;
        }
        out.push(date);
    }
    out
}

/// Without the dates that another number is joined to which may be a day of theirs and wasn't
/// read ("October 13 and 15–17", "13/15 October" in a line's first words): such a date is
/// unread, not guessed.
fn without_open_ends(text: &str, mut dates: Vec<DateMention>) -> Vec<DateMention> {
    static JOINED_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^(?:st|nd|rd|th)?\s*(?:(?P<comma>[,、])|[/&]|-+|–+|—+|(?-u:\b)(?:and|or|et|ou|und|oder)(?-u:\b))\s*(?:(?:the|le)\s+)?(?:(?:{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+)?(?P<n>\d{{1,2}})(?:st|nd|rd|th|[日号號])?(?-u:\b)"
        ))
    });
    static SLASHED_BEFORE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:^|[^\w/.,:$-])(?P<n>\d{1,2})\s*/\s*$"));
    // "26. bis ", "3. und " and "21 bis " before a German date; "3–" too. "26.10–" has no dot after
    // the month: "10.15–11.45, " are hours, and "Raum 2.12, " is a room.
    static GERMAN_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            concat!(
                r"(?i)(?:^|[^\w/.,:$-])(?:(?P<n>\d{{1,2}})\.(?:\s?\d{{1,2}}\.(?:\s?\d{{4}}|\d{{2}})?)?\s*(?:[-–—/,&+]|,?\s*{bis}|und|oder|sowie)",
                r"|(?P<short>(?:0?[1-9]|[12]\d|3[01])\.(?:0?[1-9]|1[0-2]))\s*(?:[-–—]|{bis}\s)",
                r"|(?P<bare>\d{{1,2}})(?:[-–—]|\s+{bis}\s))\s*(?:(?:de[nm]|am)\s+)?$",
            ),
            bis = GERMAN_BIS
        ))
    });
    // "26.10.–" before a last day that can't be one ("30.13."); "14.10.2026 – 1.3.1 Karten" has
    // the number of a section.
    static GERMAN_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^\s*(?:-|–|—|{GERMAN_BIS}\s)\s*(?:(?:den)\s+)?(?:{GERMAN_WEEKDAY}(?:\s*,\s*|\s+))?(?P<n>\d{{1,2}})\.\s?\d{{1,2}}\.(?:\s?\d{{4}}(?:\D|$)|[2-4]\d(?:\D|$)|\D|$)"
        ))
    });
    static ENDS: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:$|[^\w\s–—-]|\n)"));
    let number = |found: &Captures<'_>| found["n"].parse::<u32>().unwrap_or(0);
    loop {
        let is_open = |date: &DateMention| {
            let read = |at: usize| dates.iter().any(|other| other.range.contains(&at));
            let in_german = is_german_form(&text[date.range.clone()]);
            let german_before = GERMAN_BEFORE.captures(&text[..date.range.start]);
            let is_unread = |found: &Captures<'_>| {
                let day = |name: &str| found.name(name).map(|day| day.start());
                let day = |name: &str| day(name).filter(|at| !read(*at));
                day("n").is_some()
                    // "Raum 2.12 – 14.10.2026" and "Raum 5–14. Oktober" have one day.
                    || day("short").is_some_and(|at| !is_section_or_room(&text[..at]))
                    || day("bare").is_some_and(|at| !is_counted(&text[..at]))
            };
            if in_german && german_before.is_some_and(|found| is_unread(&found)) {
                return true;
            }
            if in_german
                && GERMAN_AFTER
                    .captures(&text[date.range.end..])
                    .is_some_and(|found| {
                        let day = found.name("n").map_or(0, |day| day.start());
                        date.form == DateForm::Numeric && !read(date.range.end + day)
                    })
            {
                return true;
            }
            if !matches!(date.form, DateForm::MonthName | DateForm::Chinese) {
                return false;
            }
            let rest = &text[date.range.end..];
            let after = JOINED_AFTER.captures(rest).is_some_and(|found| {
                let (day, whole) = (found.name("n").map_or(0..0, |n| n.range()), found[0].len());
                let tail = &rest[whole..];
                let other = NOT_A_BARE_DAY.is_match(tail) || COUNTED.is_match(tail);
                // After a comma something new may begin ("October 13, 14 short stories").
                let begins = found.name("comma").is_some() && !ENDS.is_match(tail);
                let last = date.end.unwrap_or(date.start).day;
                (last + 1..=31).contains(&number(&found))
                    && !(other || begins || read(date.range.end + day.start))
            });
            let before = SLASHED_BEFORE
                .captures(&text[..date.range.start])
                .is_some_and(|found| {
                    let at = found.name("n").map_or(0, |n| n.start());
                    (1..date.start.day).contains(&number(&found)) && !read(at)
                });
            after || before && day_comes_first(&text[date.range.clone()])
        };
        let Some(open) = dates.iter().position(is_open) else {
            return dates;
        };
        dates.remove(open);
    }
}

/// Whether another weekday stands right before the date's own: nothing says which day is whose
/// in "Mo–Fr, 16.11.–20.11.", "Sa/So, 14.11./15.11." or "Monday to Friday, 26 to 30 October".
fn is_second_weekday(text: &str, date: &DateMention) -> bool {
    date.start.weekday.is_some() && ends_with_weekday(&text[..date.range.start])
}

fn ends_with_weekday(before: &str) -> bool {
    static WEEKDAY_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?:^|[^\w])(?:{WEEKDAY}|{FRENCH_WEEKDAY}|{GERMAN_WEEKDAY})\s*(?:[-–—/&+]|(?:and|to|through|et|au|und|bis)\s)\s*$"
        ))
    });
    WEEKDAY_BEFORE.is_match(before)
}

/// Whether the number after the month is a time.
fn is_time(text: &str, mention: &DateMention) -> bool {
    !day_comes_first(&text[mention.range.clone()])
        && TIME_AFTER.is_match(&text[mention.range.end..])
}

/// What the number before a month is, when another one follows it ("3 Sept 26").
#[derive(Clone, Copy, PartialEq, Eq)]
enum NumberBefore {
    /// A lecture's, a week's or a schedule row's.
    Counts,
    /// The day: after a weekday or a word that counts nothing ("on 13 October 10–12").
    Day,
    /// Nothing tells.
    Open,
    /// A German day, perhaps, or an English sentence's last number: neither is read.
    Unread,
}

fn number_before(text: &str, first: &DateMention, second: &DateMention) -> NumberBefore {
    if first.start.weekday.is_some() {
        return NumberBefore::Day;
    }
    if is_german_form(&text[first.range.clone()]) {
        // "am 2. September 8 Uhr", but "We meet from 10 to 12. September 8 is …".
        return match stands_in_german(text, first) {
            true => NumberBefore::Day,
            false => NumberBefore::Unread,
        };
    }
    let before = &text[..first.range.start];
    let opens_line = before
        .lines()
        .next_back()
        .is_none_or(|line| before.ends_with('\n') || !line.chars().any(char::is_alphanumeric));
    let after = text[second.range.end..].trim_start();
    let small = first.start.day <= LAST_ROW_NUMBER;
    // "2 Sep 7–11 Maps", "4 Sep 28 – Oct 2": the days go on from the number after the month.
    let joined = after.trim_start_matches(['-', '–', '—']).trim_start();
    let end_day = END_DAY.captures(joined).filter(|end| {
        let day = end.name("day").map_or(0..0, |day| day.range());
        joined[day.clone()]
            .parse()
            .is_ok_and(|day: u32| day > second.start.day)
            && !NOT_A_BARE_DAY.is_match(&joined[day.end..])
    });
    let goes_on = joined.len() < after.len()
        && (end_day.is_some()
            || MONTH_FIRST
                .find(joined)
                .is_some_and(|date| date.start() == 0));
    let is_row = opens_line && small && (goes_on || !after.starts_with([':', '–', '—', '-']));
    if is_row || NUMBERING_WORD.is_match(before) && !NO_CLASS.is_match(before) {
        return NumberBefore::Counts;
    }
    match opens_line || !small || BEFORE_DAYS.is_match(before) || NO_CLASS.is_match(before) {
        true => NumberBefore::Day,
        false => NumberBefore::Open,
    }
}

/// The dates in a run of matches that overlap one another, each a month name with the number
/// before or after it. One within a line and a table cell wins over one that isn't ("Jan 11",
/// "Jan 12" in two cells hold no "11 Jan"). Of two, `number_before` tells the day; a number
/// after it is its year ("28 Sep 26") or nothing of the date's ("on 13 October 10–12"). Else the
/// month comes first ("Lecture 3 Sept 10"), unless the run both starts and ends with a number
/// before its month ("8 Sept 10 Sept").
fn month_name_readings(text: &str, run: Vec<DateMention>) -> Vec<DateMention> {
    static GAP: LazyLock<Regex> = LazyLock::new(|| regex(r"[\n\t|]| {2}"));
    if run.len() < 2 {
        return run;
    }
    let crosses = |m: &DateMention| GAP.is_match(&text[m.range.clone()]);
    let crossing: Vec<bool> = run.iter().map(crosses).collect();
    let beside_whole = |at: usize| {
        let before = at > 0 && !crossing[at - 1];
        before || crossing.get(at + 1).is_some_and(|crosses| !crosses)
    };
    let left: Vec<DateMention> = run
        .into_iter()
        .enumerate()
        .filter(|(at, _)| !(crossing[*at] && beside_whole(*at)))
        .map(|(_, mention)| mention)
        .collect();
    let day_first = |m: &DateMention| day_comes_first(&text[m.range.clone()]);
    let mut out = Vec::new();
    let mut rest = &left[..];
    while !rest.is_empty() {
        let overlap = |pair: &[DateMention]| pair[1].range.start < pair[0].range.end;
        let length = 1 + rest.windows(2).take_while(|pair| overlap(pair)).count();
        let (chain, next) = rest.split_at(length);
        if let [first, second] = chain
            && day_first(first)
            && second.start.weekday.is_none()
        {
            let number = second.start.day;
            // "14. November 20–22 Uhr" is in the evening.
            let is_hour = is_german_form(&text[first.range.clone()])
                && hours_follow(&text[first.range.end..]);
            let is_year = SHORT_YEARS.contains(&number) && second.start.year.is_none() && !is_hour;
            // "On 14 November 30 minutes of …"
            let counts = counts_right_after(&text[second.range.end..]);
            let mut date = first.clone();
            match number_before(text, first, second) {
                NumberBefore::Day => {
                    if is_year && !counts && date.start.year.is_none() {
                        date.start.year = i32::try_from(2000 + number).ok();
                        date.range.end = second.range.end;
                    }
                    out.push(date);
                }
                NumberBefore::Counts => out.push(second.clone()),
                // "Sorting 2 Oct 26": October 2 or October 26.
                NumberBefore::Open if is_year => {}
                NumberBefore::Unread => {}
                NumberBefore::Open => out.push(second.clone()),
            }
            rest = next;
            continue;
        }
        let days_first = day_first(&chain[0]) && day_first(&chain[length - 1]);
        let same_way = chain
            .iter()
            .filter(|m| length == 1 || day_first(m) == days_first);
        out.extend(same_way.cloned());
        rest = next;
    }
    out
}

/// Joins "A – B", "A – 30" and "26 – 30 October" into ranges.
fn join_ranges(text: &str, mentions: Vec<DateMention>) -> Vec<DateMention> {
    let mut out: Vec<DateMention> = Vec::new();
    let mut iter = mentions.into_iter().peekable();
    let mut pending: Option<DateMention> = None;
    while let Some(mut mention) = pending.take().or_else(|| iter.next()) {
        let from = out.last().map_or(0, |last| last.range.end);
        if let Some((start, at)) = first_day(text, from, &mention) {
            mention.end = Some(mention.start);
            mention.start = start;
            mention.range.start = at;
            out.push(mention);
            continue;
        }
        let in_german = is_german_form(&text[mention.range.clone()]);
        let rest = &text[mention.range.end..];
        // "September 8" / "- December 1": the items of a list, not a range.
        let list_item = |join: &str| {
            let indent = &join[..join.len() - join.trim_start().len()];
            indent.contains('\n') && join.trim_start().starts_with(['-', '–', '—'])
        };
        // "bis" joins only two whole dates.
        let until = || {
            let until = GERMAN_UNTIL.find(rest)?;
            let after = mention.range.end + until.end();
            let whole = iter.peek().is_some_and(|next| next.range.start == after);
            whole.then_some(until)
        };
        let join = RANGE_JOIN.find(rest).or_else(until);
        if let Some(join) = join.filter(|j| !list_item(j.as_str())) {
            let after = mention.range.end + join.end();
            // A full date right after the joiner (an optional weekday in between is part of it).
            if let Some(next) = iter.next_if(|next| next.range.start == after) {
                if !ends_after(&mention.start, &next.start) {
                    // Two dates, not a range: the second may start one of its own.
                    out.push(mention);
                    pending = Some(next);
                    continue;
                }
                mention.end = Some(next.start);
                mention.range.end = next.range.end;
                // "Oct 26 – Nov 1, 2026": a year at the end applies to the start too, or the
                // year before it ("December 23 to January 8, 2027").
                if mention.start.year.is_none() {
                    let (from, to) = (mention.start, next.start);
                    let turns = (to.month, to.day) < (from.month, from.day);
                    mention.start.year = to.year.map(|year| year - i32::from(turns));
                }
                out.push(mention);
                continue;
            }
            // A bare day: "Oct 26–30".
            let tail = &text[after..];
            if let Some(captures) = END_DAY.captures(tail).filter(|_| !in_german) {
                let whole = captures.get(0).expect("match");
                let digits_end = captures.name("day").map_or(0, |day| day.end());
                // "October 13 – 14 pages of reading" either; "to 14 marks …" is a day.
                let dash = !join.as_str().contains(char::is_alphabetic);
                let not_bare = NOT_A_BARE_DAY.is_match(&tail[digits_end..])
                    || dash && COUNTED.is_match(&tail[whole.end()..]);
                let weekday = captures.name("wd").and_then(|m| weekday_of(m.as_str()));
                let day: Option<u32> = captures["day"].parse().ok();
                let ends_at = after + whole.end();
                let into_next = iter.peek().is_some_and(|next| next.range.start < ends_at);
                if !(not_bare || into_next)
                    && let Some(day) = day
                    && day > mention.start.day
                    && let Some(end) =
                        PartialDate::new(mention.start.year, mention.start.month, day, weekday)
                {
                    let year = captures
                        .name("year")
                        .and_then(|m| m.as_str().parse::<i32>().ok());
                    mention.end = Some(PartialDate {
                        year: year.or(end.year),
                        ..end
                    });
                    if mention.start.year.is_none() {
                        mention.start.year = year;
                    }
                    mention.range.end = ends_at;
                }
            }
        }
        out.push(mention);
    }
    out
}

/// "Between October 12 and October 16" is a range.
fn join_between(text: &str, mentions: Vec<DateMention>) -> Vec<DateMention> {
    static BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(?:between|entre|zwischen)\s+(?:(?:the|le|dem)\s+)?$")
    });
    static AND: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^(?:st|nd|rd|th|er)?\s*(?:and|&|et|und)\s*(?:(?:the|le|dem)\s+)?$")
    });
    let mut out: Vec<DateMention> = Vec::new();
    for date in mentions {
        // "zwischen dem 26. und dem 30. Oktober"
        let in_german = is_german_form(&text[date.range.clone()]);
        let between = |first: &DateMention| {
            let between = text.get(first.range.end..date.range.start)?;
            let after_dot = between.strip_prefix('.').filter(|_| in_german);
            Some(after_dot.unwrap_or(between))
        };
        let opens = |first: &&mut DateMention| {
            (first.end.is_none() && date.end.is_none())
                && between(first).is_some_and(|between| AND.is_match(between))
                && BETWEEN.is_match(&text[..first.range.start])
        };
        match out.last_mut().filter(opens) {
            Some(first) => {
                first.end = Some(date.start);
                first.range.end = date.range.end;
            }
            None => out.push(date),
        }
    }
    out
}

/// With the days that name their month once: "October 13 and 15", "Nov 24, 26 and 30", "13 and
/// 15 October". Days in a row are a range ("October 26 and 27").
fn with_listed_days(text: &str, mentions: Vec<DateMention>) -> Vec<DateMention> {
    let mut out: Vec<DateMention> = Vec::new();
    let mut mentions = mentions.into_iter().peekable();
    while let Some(mention) = mentions.next() {
        let from = out.last().map_or(0, |last| last.range.end);
        let to = mentions.peek().map_or(text.len(), |next| next.range.start);
        let day_first = day_comes_first(&text[mention.range.clone()]);
        let listed = match mention.form {
            _ if is_german_form(&text[mention.range.clone()]) => {
                german_days_before(text, from, &mention)
            }
            DateForm::MonthName if day_first => listed_before(text, from, &mention),
            DateForm::MonthName | DateForm::Chinese => listed_after(text, &mention, to),
            _ => Vec::new(),
        };
        let mut dates = vec![mention];
        dates.extend(listed);
        dates.sort_by_key(|date| date.range.start);
        let first = out.len();
        for date in dates {
            let follows = |last: &&mut DateMention| {
                let end = last.end.unwrap_or(last.start);
                (end.month, end.day + 1) == (date.start.month, date.start.day)
            };
            match out[first..].last_mut().filter(follows) {
                Some(last) => {
                    last.end = Some(date.end.unwrap_or(date.start));
                    last.range.end = date.range.end;
                }
                None => out.push(date),
            }
        }
    }
    out
}

/// "and 15" after "October 13", ", 26 and 30" after "Nov 24", "/15", "and Thu 15"; ", 15" where
/// nothing comes after it that the number may count. None from `to`, where the next date
/// starts: "Feb 11 and Mar 25" has no mardi 25 February.
fn listed_after(text: &str, first: &DateMention, to: usize) -> Vec<DateMention> {
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        let weekday = format!(r"(?:(?:{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+)?");
        let nth = "(?:st|nd|rd|th|[日号號])?";
        regex(&format!(
            r"(?i)^(?:\s*[,、/]\s*{weekday}\d{{1,2}}{nth})*(?:(?P<and>\s*,?\s*(?:and|or|&|et|ou|und|oder)\s*(?:the\s+)?|\s*[和及或、]\s*)|\s*[,/]\s*){weekday}(?P<last>\d{{1,2}}){nth}(?P<year>\s*,\s*\d{{4}})?"
        ))
    });
    static ENDS: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:$|[^\w\s–—-]|\n)"));
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"\d+"));
    let end = first.end.unwrap_or(first.start);
    let rest = &text[first.range.end..];
    let Some(list) = LIST.captures(rest) else {
        return Vec::new();
    };
    let (Some(last), whole) = (list.name("last"), list[0].len()) else {
        return Vec::new();
    };
    if first.range.end + last.end() > to {
        return Vec::new();
    }
    if NOT_A_BARE_DAY.is_match(&rest[last.end()..]) || COUNTED.is_match(&rest[whole..]) {
        return Vec::new();
    }
    if list.name("and").is_none() && !ENDS.is_match(&rest[whole..]) {
        return Vec::new();
    }
    let year = list.name("year");
    let year = year.and_then(|year| year.as_str().trim_start_matches([',', ' ']).parse().ok());
    let mut days = vec![end.day];
    let mut out = Vec::new();
    for found in NUMBER.find_iter(&rest[..last.end()]) {
        let day: u32 = found.as_str().parse().unwrap_or(0);
        days.push(day);
        let at = first.range.end + found.start()..first.range.end + found.end();
        let date = PartialDate::new(year.or(end.year), end.month, day, None);
        out.extend(date.map(|date| DateMention {
            start: date,
            end: None,
            range: at,
            form: first.form,
        }));
    }
    match days.is_sorted_by(|a, b| a < b) && out.len() + 1 == days.len() {
        true => out,
        false => Vec::new(),
    }
}

/// "on 13 and " before "15 October", "24th, 26th and " before "30 November", "on 13/" and "Tue 13
/// and " before "Thu 15 October"; not a number that may count something else ("Cases 3 and 15
/// October").
fn listed_before(text: &str, from: usize, last: &DateMention) -> Vec<DateMention> {
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        let weekday = format!(r"(?:{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+");
        regex(&format!(
            r"(?i)(?:^|[^\w/.,:$-])(?P<wd>{weekday})?(?P<days>\d{{1,2}}(?P<ordinal>st|nd|rd|th|er)?(?:\s*[,/]\s*(?:{weekday})?\d{{1,2}}(?:st|nd|rd|th)?)*)(?:\s*,?\s*(?:and|or|&|et|ou|und|oder)\s+|\s*[,/]\s*)(?:(?:the|le)\s+)?$"
        ))
    });
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"\d+"));
    let mut near = from.max(last.range.start.saturating_sub(FIRST_DAY_REACH));
    while !text.is_char_boundary(near) {
        near += 1;
    }
    let Some(list) = text
        .get(near..last.range.start)
        .and_then(|before| LIST.captures(before))
    else {
        return Vec::new();
    };
    let Some(listed) = list.name("days") else {
        return Vec::new();
    };
    let before = &text[..near + listed.start()];
    let sure = ["ordinal", "wd"]
        .iter()
        .any(|name| list.name(name).is_some())
        || BEFORE_DAYS.is_match(before);
    if !sure {
        return Vec::new();
    }
    let mut days = Vec::new();
    let mut out = Vec::new();
    for found in NUMBER.find_iter(listed.as_str()) {
        let day: u32 = found.as_str().parse().unwrap_or(0);
        days.push(day);
        let at = near + listed.start() + found.start();
        let date = PartialDate::new(last.start.year, last.start.month, day, None);
        out.extend(date.map(|date| DateMention {
            start: date,
            end: None,
            range: at..at + found.as_str().len(),
            form: last.form,
        }));
    }
    days.push(last.start.day);
    match days.is_sorted_by(|a, b| a < b) && out.len() + 1 == days.len() {
        true => out,
        false => Vec::new(),
    }
}

/// The first day of a range that names its month once, at its end, and where it starts:
/// "26–30 October", "the 26th to the 30th of October". `from`: where the date before ends.
/// A number that may count weeks, lectures or cases is no day: one right after a word that isn't
/// about days off or a period ("Case 3–14 October"; but "21–25 October" is a week wherever it
/// stands), or before a spaced dash one that opens the line (a table row: "3 – 14 September").
fn first_day(text: &str, from: usize, last: &DateMention) -> Option<(PartialDate, usize)> {
    if is_german_form(&text[last.range.clone()]) {
        return german_first_day(text, from, last);
    }
    if last.form != DateForm::MonthName || !day_comes_first(&text[last.range.clone()]) {
        return None;
    }
    if from >= last.range.start {
        return None;
    }
    let mut near = from.max(last.range.start.saturating_sub(FIRST_DAY_REACH));
    while !text.is_char_boundary(near) {
        near += 1;
    }
    let captures = FIRST_DAY.captures(&text[near..last.range.start])?;
    let day = captures.name("day")?;
    let number: u32 = day.as_str().parse().ok()?;
    if number >= last.start.day {
        return None;
    }
    let weekday = captures.name("wd");
    let at = near + weekday.map_or(day.start(), |m| m.start());
    let before = &text[..at];
    // "Monday 26", "26th": a day whatever comes before.
    if weekday.is_none() && captures.name("ordinal").is_none() {
        let named_week = NAMED_WEEK.is_match(before);
        if NUMBERING_WORD.is_match(before) && !named_week {
            return None;
        }
        let spaced_dash = captures
            .name("dash")
            .is_some_and(|m| m.as_str().chars().any(char::is_whitespace));
        let opens_the_row = before
            .chars()
            .rev()
            .take_while(|c| *c != '\n')
            .all(|c| !c.is_alphanumeric());
        let dash = captures.name("dash").is_some();
        let about_days = named_week || BEFORE_DAYS.is_match(before);
        let is_week = WEEKS_SPAN.contains(&(last.start.day - number));
        if spaced_dash && (opens_the_row || !about_days)
            || dash && !(opens_the_row || about_days || is_week)
        {
            return None;
        }
    }
    let weekday = weekday.filter(|_| !ends_with_weekday(before));
    let weekday = weekday.and_then(|m| weekday_of(m.as_str()));
    let start = PartialDate::new(last.start.year, last.start.month, number, weekday)?;
    Some((start, at))
}

/// "30 October" rather than "October 30".
fn day_comes_first(date: &str) -> bool {
    [&*DAY_FIRST, &*FRENCH, &*GERMAN, &*DASHED_DAY_FIRST]
        .iter()
        .any(|pattern| {
            pattern
                .find(date)
                .is_some_and(|m| m.start() == 0 && m.end() == date.len())
        })
}

/// True when `end` can close a range starting at `start` (ignoring missing years).
fn ends_after(start: &PartialDate, end: &PartialDate) -> bool {
    match (start.year, end.year) {
        (Some(a), Some(b)) if a != b => b > a,
        _ => (end.month, end.day) >= (start.month, start.day) || end.month < start.month,
    }
}

fn number(captures: &Captures<'_>, name: &str) -> Option<u32> {
    captures.name(name)?.as_str().parse().ok()
}

fn month_name_date(text: &str, captures: &Captures<'_>) -> Option<DateMention> {
    let name = captures.name("mon")?;
    let month = month_number(name.as_str())?;
    let (day_at, day) = (captures.name("day")?, number(captures, "day")?);
    let day_first = day_at.start() < name.start();
    if day_first && is_minutes(text, day_at.start()) {
        return None;
    }
    let full_name = !is_short_month(name.as_str().trim_end_matches('.'));
    // "… in December. 8 labs count": the next sentence's number.
    if !day_first && full_name && name.as_str().ends_with('.') {
        return None;
    }
    if !day_first && is_french_tuesday(text, name.range(), day_at.start())
        || day_first && is_verb_may(text, day_at.start(), name.range())
    {
        return None;
    }
    let whole = captures.get(0)?;
    // "8 Sept. 2026" names a year; after "8 September. 2026 …" a new sentence starts.
    let ends_sentence = captures.name("dot").is_some() && full_name;
    let year = captures
        .name("year")
        .filter(|_| !ends_sentence && !counts_on(&text[whole.end()..]))
        .and_then(|m| m.as_str().parse().ok())
        .map(|year: i32| if year < 100 { 2000 + year } else { year })
        .filter(|year| YEARS.contains(year));
    let weekday = captures
        .name("wd")
        .or_else(|| captures.name("wd2"))
        .and_then(|m| weekday_of(m.as_str()));
    let end = match captures.name("year") {
        // The digits are something else's.
        Some(_) if year.is_none() => {
            let weekday = captures.name("wd2").map_or(0, |m| m.end());
            name.end().max(day_at.end()).max(weekday)
        }
        _ => whole.end(),
    };
    Some(DateMention {
        start: PartialDate::new(year, month, day, weekday)?,
        end: None,
        range: whole.start()..end,
        form: DateForm::MonthName,
    })
}

/// Years a course's dates may have.
const YEARS: std::ops::RangeInclusive<i32> = 2000..=2100;

/// Whether four digits go on as something else than a year: "2000-word response", "1300–1500".
fn counts_on(after: &str) -> bool {
    static GOES_ON: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^(?:-\p{L}|\s*[-–—]\s*\d{4}(?:\D|$))"));
    GOES_ON.is_match(after) || counts_right_after(after)
}

/// Whether a number that may be a year counts something: "30 minutes of quiz". Not across a cell
/// or a line, and not when what follows has a number of its own: "8 Sep 26 pp. 3–12", "8 Sep 26
/// Week 1".
fn counts_right_after(after: &str) -> bool {
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| regex(r"^\.?[^\S\n]*\d"));
    COUNTED.find(after).is_some_and(|found| {
        let gap = found
            .as_str()
            .find(|c: char| !c.is_whitespace() && c != '-');
        let gap = &after[..gap.unwrap_or(0)];
        matches!(gap, "" | " " | "\u{a0}" | "-") && !NUMBERED.is_match(&after[found.end()..])
    })
}

/// "10:30 October 27", "10.30 October 27": the minutes are no day.
fn is_minutes(text: &str, at: usize) -> bool {
    let mut before = text[..at].chars().rev();
    matches!(before.next(), Some(':' | '.')) && before.next().is_some_and(|c| c.is_ascii_digit())
}

/// "mar. 13/10", "les mar. 13 et jeu. 15 octobre": mardi, and no March.
fn is_french_tuesday(text: &str, name: Range<usize>, day: usize) -> bool {
    static NUMERIC_DATE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^\d{1,2}\s?[/.]\s?\d{1,2}(?:\D|$)"));
    static FRENCH_WORD: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche|(?:lun|mer|jeu|ven|sam|dim)\.|janvier|f[ée]vrier|avril|mai|juin|juillet|septembre|octobre|novembre|d[ée]cembre|cours|s[ée]ances?)(?:\W|$)",
        )
    });
    static ARTICLE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:le|les|du|au|et)\s+$"));
    if !text[name.clone()]
        .trim_end_matches('.')
        .eq_ignore_ascii_case("mar")
    {
        return false;
    }
    let start = text[..name.start].rfind('\n').map_or(0, |at| at + 1);
    let end = text[day..].find('\n').map_or(text.len(), |at| day + at);
    NUMERIC_DATE.is_match(&text[day..])
        || ARTICLE.is_match(&text[start..name.start])
        || FRENCH_WORD.is_match(&text[start..end])
}

/// "Week 12 may be cancelled", "the 12 may not all come".
fn is_verb_may(text: &str, day: usize, name: Range<usize>) -> bool {
    static VERB: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s+(?:be|not|have|need|also|take|change|include|differ|vary|get|go|come|still|only|well|use|contain|move|run|start|end|fall)(?-u:\b)",
        )
    });
    &text[name.clone()] == "may"
        && (NUMBERING_WORD.is_match(&text[..day]) || VERB.is_match(&text[name.end..]))
}

fn simple_date(
    captures: &Captures<'_>,
    form: DateForm,
    weekday: Option<Weekday>,
) -> Option<DateMention> {
    let year: Option<i32> = captures.name("year").and_then(|m| m.as_str().parse().ok());
    if year.is_some_and(|year| !YEARS.contains(&year)) {
        return None;
    }
    let whole = captures.get(0)?;
    Some(DateMention {
        start: PartialDate::new(
            year,
            number(captures, "mon")?,
            number(captures, "day")?,
            weekday,
        )?,
        end: None,
        range: whole.range(),
        form,
    })
}

fn numeric_date(captures: &Captures<'_>, month_first: Option<bool>) -> Option<DateMention> {
    let (a, b) = (number(captures, "a")?, number(captures, "b")?);
    let (month, day) = match (a, b) {
        (1..=12, 13..=31) => (a, b),
        (13..=31, 1..=12) => (b, a),
        (1..=12, 1..=12) if month_first? => (a, b),
        (1..=12, 1..=12) => (b, a),
        _ => return None,
    };
    let year = captures.name("year").and_then(|m| {
        let text = m.as_str();
        let value: i32 = text.parse().ok()?;
        Some(if text.len() == 2 { 2000 + value } else { value })
    });
    let weekday = captures
        .name("wd")
        .or_else(|| captures.name("wd2"))
        .and_then(|m| weekday_of(m.as_str()));
    Some(DateMention {
        start: PartialDate::new(year, month, day, weekday)?,
        end: None,
        range: captures.get(0)?.range(),
        form: DateForm::Numeric,
    })
}

// ---------------------------------------------------------------------------------------------
// German dates
// ---------------------------------------------------------------------------------------------

/// "14. Oktober 2026", "Mi, 14. Okt.", "Mittwoch, den 14. Oktober".
static GERMAN: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{GERMAN_WEEKDAY})(?:\s*,\s*|\s+)(?:de[nmr]\s+)?)?(?P<day>\d{{1,2}})\.\s*(?P<mon>(?P<own>{GERMAN_ONLY_MONTH})|{SHARED_MONTH})(?-u:\b)(?:(?P<dot>\.)?\s*(?P<year>\d{{4}})(?-u:\b))?"
    ))
});

/// "14.10.2026", "14.10.26", "Mi, 14.10.", "14.10.".
static DOTTED: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?P<wd>{GERMAN_WEEKDAY})(?:\s*,\s*|\s+)(?:de[nmr]\s+)?)?(?P<day>\d{{1,2}})\.\s?(?P<mon>\d{{1,2}})\.(?:\s?(?P<year>\d{{4}})(?-u:\b)|(?P<short>\d{{2}})(?-u:\b))?"
    ))
});

/// Days and what joins them before a German date: "am 3., 10. und ", "vom 26. bis ".
const GERMAN_DAYS_BEFORE: &str =
    r"(?:\d{1,2}\.\s*(?:[-–—/,&+]|bis(?:\s+\w+\.?){0,2}|und|oder|sowie)\s*(?:(?:de[nm]|am)\s+)?)*";

/// Hours after a German date: "10–12 Uhr", "20–22", "um 16:15 Uhr".
static HOURS_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*,?\s*(?:(?:um|von|ab)\s+)?\d{1,2}(?:[:.]\d{2})?(?:\s*(?:-|–|—|bis)\s*\d{1,2}(?:[:.]\d{2})?|\s*Uhr)",
    )
});

/// Whether hours come after a German date, not the year of a range's first day ("26.10.26–30.10.26",
/// "20.10.20–22.10.20").
fn hours_follow(after: &str) -> bool {
    static UNTIL_DATE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^\s*\d{{2}}\s*(?:-|–|—|{GERMAN_BIS}\s)\s*(?:den\s+)?(?:{GERMAN_WEEKDAY}(?:\s*,\s*|\s+))?\d{{1,2}}\.\s?(?:\d{{1,2}}\.|{GERMAN_ONLY_MONTH}|{SHARED_MONTH})"
        ))
    });
    HOURS_AFTER.is_match(after) && !UNTIL_DATE.is_match(after)
}

/// Whether a date's words start with a day and its dot.
fn is_german_form(date: &str) -> bool {
    static FORM: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^(?:{GERMAN_WEEKDAY}(?:\s*,\s*|\s+)(?:de[nmr]\s+)?)?\d{{1,2}}\."
        ))
    });
    FORM.is_match(date)
}

/// Whether the words around a date are German: "am", "vom 26. bis" before it, "Uhr" after it.
/// ("at 10 am" and "I am" are English; "ab 3.10." may be a version, "ab 1.3." a mark.)
fn stands_in_german(text: &str, date: &DateMention) -> bool {
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?:^|[^\w])(?:(?P<am>[Aa]m)|(?P<ab>[Aa]b)|[Vv]om|[Zz]um|de[nmr])\s+{GERMAN_DAYS_BEFORE}$"
        ))
    });
    static ENGLISH_AM: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:\d|(?-u:\b)I)\s*$"));
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*,?\s*(?:(?:um|von|ab)\s+)?\d{1,2}(?:[:.]\d{2})?(?:\s*(?:-|–|—|bis)\s*\d{1,2}(?:[:.]\d{2})?)?\s*Uhr(?-u:\b)",
        )
    });
    let before = &text[..date.range.start];
    let said = BEFORE.captures(before).is_some_and(|found| {
        let english = |am: regex::Match<'_>| ENGLISH_AM.is_match(&before[..am.start()]);
        let a_day = || date.form == DateForm::MonthName || is_clearly_a_day(text, date);
        !found.name("am").is_some_and(english) && (found.name("ab").is_none() || a_day())
    });
    said || CLOCK.is_match(&text[date.range.end..])
}

/// The German dates of `text`. "25. September" is also the end of one English sentence and the
/// start of the next, "do 3.4." an exercise and "2.1.–2.4." sections, so a date counts only where
/// - its month has a German name ("14. Oktober"), or its weekday ("Mi, 14.10.");
/// - the words around it are German (`stands_in_german`);
/// - the text is (`is_german`), or its material (`NumericOrder::German`); or
/// - it is joined to such a date ("am 3.11. und 10.11.").
///
/// No number that an English date goes on with is one ("October 26–30. November 9 is …");
/// `others`: the dates with a month's name in the other languages.
fn german_dates(
    text: &str,
    order: Option<NumericOrder>,
    others: &[DateMention],
) -> Vec<DateMention> {
    static JOINED: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^\s*(?:[-–—/,&+]|,?\s*{GERMAN_BIS}|und|oder|sowie)\s*(?:(?:de[nm]|am)\s+)?$"
        ))
    });
    // "1. Juli Zeh", "2. Dez Bryant": a list of people.
    static NAME_AFTER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s+\p{Lu}\p{Ll}"));
    let mut german = None;
    let mut is_german_text = || {
        *german.get_or_insert_with(|| order.is_some_and(NumericOrder::is_german) || is_german(text))
    };
    let german_days = order.is_some_and(NumericOrder::has_german_days);
    let mut ends: Vec<usize> = others.iter().map(|date| date.range.end).collect();
    ends.sort_unstable();
    // Each with whether it counts by itself.
    let mut found: Vec<(DateMention, bool)> = Vec::new();
    for captures in GERMAN.captures_iter(text) {
        let Some(mut date) = month_name_date(text, &captures) else {
            continue;
        };
        let mut are_german = || german_days || is_german_text();
        without_false_weekday(text, &mut date, &captures, &mut are_german);
        if goes_on_from(text, &ends, &captures) {
            continue;
        }
        let is_own = |name: regex::Match<'_>| {
            let first_name = matches!(&*name.as_str().to_lowercase(), "juni" | "juli" | "dez");
            !(first_name && NAME_AFTER.is_match(&text[name.end()..]))
        };
        let counts = captures.name("own").is_some_and(is_own)
            || date.start.weekday.is_some()
            || stands_in_german(text, &date)
            || is_german_text();
        found.push((date, counts));
    }
    for captures in DOTTED.captures_iter(text) {
        let Some(mut date) = dotted_date(text, &captures) else {
            continue;
        };
        let mut are_german = || german_days || is_german_text();
        without_false_weekday(text, &mut date, &captures, &mut are_german);
        if goes_on_from(text, &ends, &captures) {
            continue;
        }
        let shown = date.start.weekday.is_some()
            || stands_in_german(text, &date) && !is_numbered(text, &date);
        let counts = shown || is_dotted_date(text, &date, &captures) && is_german_text();
        found.push((date, counts));
    }
    for (date, _) in &mut found {
        if is_second_weekday(text, date) {
            date.start.weekday = None;
        }
    }
    found.sort_by_key(|(date, _)| date.range.start);
    let joined = |pair: &[(DateMention, bool)]| {
        let (from, to) = (pair[0].0.range.end, pair[1].0.range.start);
        from <= to && JOINED.is_match(&text[from..to])
    };
    for at in 1..found.len() {
        found[at].1 |= found[at - 1].1 && joined(&found[at - 1..=at]);
    }
    for at in (1..found.len()).rev() {
        found[at - 1].1 |= found[at].1 && joined(&found[at - 1..=at]);
    }
    let counts = found.into_iter().filter(|(_, counts)| *counts);
    counts.map(|(date, _)| date).collect()
}

/// Whether the day goes on from an English date: the end of its range or the next of its days
/// ("October 13, 15 and 20. November …"). `ends`: where those dates end, in order.
fn goes_on_from(text: &str, ends: &[usize], captures: &Captures<'_>) -> bool {
    static GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
        let join = r"\s*(?:(?:[,、/&~]|-+|–+|—+)\s*(?:(?:and|or)\s+)?|(?:and|or|to|through|thru|until|till|et|ou|au|und|oder|bis)\s+)(?:(?:the|le)\s+)?";
        let weekday = format!(r"(?:(?:{WEEKDAY}|{FRENCH_WEEKDAY})\s*,?\s+)?");
        let nth = "(?:st|nd|rd|th)?";
        regex(&format!(
            r"(?i)^{nth}(?:{join}{weekday}\d{{1,2}}{nth})*{join}{weekday}$"
        ))
    });
    let at = captures.name("day").map_or(0, |day| day.start());
    let before = ends.partition_point(|end| *end <= at);
    let last = before.checked_sub(1).map(|last| ends[last]);
    last.is_some_and(|end| at - end <= FIRST_DAY_REACH && GOES_ON.is_match(&text[end..at]))
}

/// Takes away what looks like a weekday and is none. Of two letters it is one with a capital
/// ("to do 14. November"). Where the weekdays aren't German (`has_german_days`), much else looks
/// like that too, so there
/// - two capitals are a code ("SA 2.1. Sentences", "FR 2.3.");
/// - "Do", "So" and "Mo" need a comma, or a dot where a line or a cell starts ("Things To Do. 3.
///   Nov 5: quiz");
/// - before numbers it must be clear that they are a day (`is_clearly_a_day`): "Read Di 3.4.".
fn without_false_weekday(
    text: &str,
    date: &mut DateMention,
    captures: &Captures<'_>,
    are_german: &mut impl FnMut() -> bool,
) {
    static STARTS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|[\n\t|(:]| {2})\s*$"));
    let (Some(weekday), Some(day)) = (captures.name("wd"), captures.name("day")) else {
        return;
    };
    let name = weekday.as_str().trim_end_matches('.');
    let has_dot = name.len() < weekday.len();
    let after = &text[weekday.end()..];
    let mut is_name = || {
        if name.len() > 2 || !name.starts_with(char::is_uppercase) || are_german() {
            return name.len() > 2 || name.starts_with(char::is_uppercase);
        }
        let set_off = after.trim_start().starts_with(',')
            || has_dot && STARTS.is_match(&text[..weekday.start()]);
        let is_word = matches!(name, "Do" | "So" | "Mo") && !set_off;
        let in_capitals = name.chars().all(char::is_uppercase);
        let is_day = date.form == DateForm::MonthName || is_clearly_a_day(text, date);
        !in_capitals && !is_word && is_day
    };
    if !is_name() {
        date.start.weekday = None;
        date.range.start = day.start();
    }
}

/// Whether numbers with dots can hardly be a section, an exercise or a version: the day is
/// above 12, both have two digits, or a year or a time goes with them ("4.2.2027", "02.11.",
/// "4.2., 10:15", "4.2. 14 Uhr").
fn is_clearly_a_day(text: &str, date: &DateMention) -> bool {
    static ONE_DIGIT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|\D)\d\."));
    static CLOCK_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*,?\s*(?:(?:um|von|ab)\s+)?\d{1,2}(?::\d{2}|(?:\.\d{2})?(?:\s*(?:-|–|—|bis)\s*\d{1,2}(?:[:.]\d{2})?)?\s*Uhr(?-u:\b))",
        )
    });
    date.start.day > 12
        || date.start.year.is_some()
        || !ONE_DIGIT.is_match(&text[date.range.clone()])
        || CLOCK_AFTER.is_match(&text[date.range.end..])
}

/// "14.10.2026", "14.10.26", "14.10."; two digits right after the dot are a year only where no
/// time follows ("14.10. 10–12 Uhr" has none). None for the middle of a longer number.
fn dotted_date(text: &str, captures: &Captures<'_>) -> Option<DateMention> {
    // "26.10.2026-" before the last day of a range.
    static WHOLE_BEFORE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:^|[^\w/.,:$-])\d{1,2}\.\s?\d{1,2}\.(?:\s?\d{4}|\d{2})-$"));
    let whole = captures.get(0)?;
    let before = &text[..captures.name("day")?.start()];
    let mut chars = before.chars().rev();
    let last = chars.next();
    let goes_on = matches!(last, Some('/' | '-'))
        && chars.next().is_some_and(|c| c.is_ascii_digit())
        && !WHOLE_BEFORE.is_match(before);
    if last == Some('.') || goes_on || text[whole.end()..].starts_with(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    let (day, month) = (number(captures, "day")?, number(captures, "mon")?);
    let year = match (number(captures, "year"), captures.name("short")) {
        (Some(year), _) => Some(i32::try_from(year).ok()?).filter(|year| YEARS.contains(year)),
        (None, Some(short)) => {
            let year: u32 = short.as_str().parse().ok()?;
            let is_hour = year <= 24 && hours_follow(&text[short.start()..]);
            // "1.10.15" may be a version, "14.10.10–12 Uhr" misses a space.
            if !SHORT_YEARS.contains(&year) || is_hour {
                return None;
            }
            i32::try_from(2000 + year).ok()
        }
        (None, None) => None,
    };
    let weekday = captures.name("wd").and_then(|m| weekday_of(m.as_str()));
    Some(DateMention {
        start: PartialDate::new(year, month, day, weekday)?,
        end: None,
        range: whole.range(),
        form: DateForm::Numeric,
    })
}

/// Whether numbers with dots are a date in a German text, and no section ("siehe 3.10.") or
/// version: they have a year, are one end of a range, fill a table cell or a line, or start one with
/// the week's number right after them.
fn is_dotted_date(text: &str, date: &DateMention, captures: &Captures<'_>) -> bool {
    static CELL_BEFORE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:^|[\n\t|(]| {2})\s*$"));
    static CELL_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"^(?:\s*,?\s*\d{1,2}(?:[:.]\d{2})?\s*[-–—]\s*\d{1,2}(?:[:.]\d{2})?)?\s*(?:$|[\n\t|):]| {2}| [–-] )",
        )
    });
    // The other end: "26.10. bis Fr, 30.10.", "26.–30.10."
    static RANGE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^\s*(?:-|–|—|,?\s*{GERMAN_BIS}\s)\s*(?:den\s+)?(?:{GERMAN_WEEKDAY}(?:\s*,\s*|\s+))?\d{{1,2}}\.\s?\d{{1,2}}\."
        ))
    });
    static RANGE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)\d{{1,2}}\.(?:\s?\d{{1,2}}\.(?:\s?\d{{4}}|\d{{2}})?)?\s*(?:-|–|—|,?\s*{GERMAN_BIS}\s)\s*(?:den\s+)?$"
        ))
    });
    // "9.9. (Woche 1): …" starts a row of a schedule.
    static LINE_BEFORE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:^|\n)\s*(?:[-*+•·]\s+)?(?:\*\*|__)?$"));
    static WEEK_AFTER: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)^(?:\*\*|__)?[\s,(|:–—-]{1,3}woche\s*\d{1,2}(?-u:\b)"));
    let (before, after) = (&text[..date.range.start], &text[date.range.end..]);
    let two_digits = captures["day"].len() == 2 && captures["mon"].len() == 2;
    match date.start.year {
        Some(_) => captures.name("year").is_some() || two_digits,
        None => {
            let in_range = RANGE_AFTER.is_match(after) || RANGE_BEFORE.is_match(before);
            in_range && !is_numbered(text, date) && !are_sections(text, date)
                || two_digits && CELL_BEFORE.is_match(before) && CELL_AFTER.is_match(after)
                || LINE_BEFORE.is_match(before) && WEEK_AFTER.is_match(after)
        }
    }
}

/// "2.1.–2.4.": the first number stays and the second one rises, with nothing that says it is a
/// date. (Those with "vom", a weekday or a year count without this.)
fn are_sections(text: &str, date: &DateMention) -> bool {
    static NEXT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:-|–|—|bis)\s*(?P<a>\d{1,2})\.\s?(?P<b>\d{1,2})\.(?:$|[^\d\s]|\s(?:\D|$))",
        )
    });
    static LAST: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?:^|[^\w/.,:$-])(?P<a>\d{1,2})\.\s?(?P<b>\d{1,2})\.\s*(?:-|–|—|bis)\s*$")
    });
    let (day, month) = (Some(date.start.day), date.start.month);
    let next = NEXT.captures(&text[date.range.end..]);
    let last = LAST.captures(&text[..date.range.start]);
    next.is_some_and(|next| number(&next, "a") == day && number(&next, "b") > Some(month))
        || last.is_some_and(|last| number(&last, "a") == day && number(&last, "b") < Some(month))
}

/// A word that numbers what has sections, or a room: "2.1" after it is no day.
static SECTION_WORD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?:(?-u:\b)(?:kapiteln?|kap|abschnitte?n?|abs|teile?n?|r[aä]ume?n?|bl[aä]tte?r?n?|nr|nummern?|aufgaben?|seiten?|s|tabellen?|tab|abbildung(?:en)?|abb|version|note|satz|lektion(?:en)?|siehe|folien?|punkte?|paragra(?:ph|f)(?:en)?|chapters?|sections?|exercises?)\.?|übung(?:en)?|§)\s*:?\s*$",
    )
});

/// Whether "2.12" after `before` is a section, a room or a topic.
fn is_section_or_room(before: &str) -> bool {
    static ROOM: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:h[oö]rs[aä]a?le?|hs|them(?:a|en))\.?\s*:?\s*$"));
    SECTION_WORD.is_match(before) || ROOM.is_match(before)
}

/// "Kapitel 2.1.", "Aufgaben 2.1. bis 2.4.", "§ 3.4."; a week or a session has a date ("2. Woche:
/// 12.10.–16.10.").
fn is_numbered(text: &str, date: &DateMention) -> bool {
    static FIRST_OF_TWO: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)\d{{1,2}}\.(?:\s?\d{{1,2}}\.)?\s*(?:[-–—/,&+]|{GERMAN_BIS}|und|oder)\s*$"
        ))
    });
    let before = &text[..date.range.start];
    let before = &before[..FIRST_OF_TWO
        .find(before)
        .map_or(before.len(), |m| m.start())];
    SECTION_WORD.is_match(before)
}

/// Whether the number after `before` counts something: "Sitzung 10", "Lektion 10", "KW 2"; not
/// in "No class: 16. und 23. November".
fn is_counted(before: &str) -> bool {
    static GERMAN_WORD: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:lektion(?:en)?|einheit(?:en)?|bl[oö]ck(?:e|en)?|gruppen?|them(?:a|en)|stunden?|kw|h[oö]rs[aä]a?le?|seminartermine?|sitzungen|seiten?|folien?|aufgaben?)\.?|übung(?:en)?)\s*[-–—:]?\s*$",
        )
    });
    (NUMBERING_WORD.is_match(before) || GERMAN_WORD.is_match(before)) && !NO_CLASS.is_match(before)
}

/// The days that name their month once, at the end: "am 3., 10. und 17. November", "am
/// 13./14.10."; none after a word that numbers things ("Kapitel 3. und 10. November").
fn german_days_before(text: &str, from: usize, last: &DateMention) -> Vec<DateMention> {
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        let weekday = format!(r"(?:{GERMAN_WEEKDAY}(?:\s*,\s*|\s+)(?:de[nmr]\s+)?)?");
        regex(&format!(
            r"(?i)(?:^|[^\w/.,:$-]){weekday}(?P<days>\d{{1,2}}\.(?:\s*[,/]\s*{weekday}\d{{1,2}}\.)*)(?:\s*,?\s*(?:und|oder|[&+]|sowie)\s+|\s*[,/]\s*)(?:(?:de[nm]|am)\s+)?$"
        ))
    });
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"\d+"));
    let near = near_before(text, from, last);
    let listed = text
        .get(near..last.range.start)
        .and_then(|before| LIST.captures(before))
        .and_then(|list| list.name("days"));
    let Some(listed) = listed else {
        return Vec::new();
    };
    if is_counted(&text[..near + listed.start()]) {
        return Vec::new();
    }
    let mut days = Vec::new();
    let mut out = Vec::new();
    for found in NUMBER.find_iter(listed.as_str()) {
        let day: u32 = found.as_str().parse().unwrap_or(0);
        days.push(day);
        let at = near + listed.start() + found.start();
        let date = PartialDate::new(last.start.year, last.start.month, day, None);
        out.extend(date.map(|date| DateMention {
            start: date,
            end: None,
            range: at..at + found.as_str().len(),
            form: last.form,
        }));
    }
    days.push(last.start.day);
    match days.is_sorted_by(|a, b| a < b) && out.len() + 1 == days.len() {
        true => out,
        false => Vec::new(),
    }
}

/// The first day of a German range that names its month once: "26.–30. Oktober", "vom 26. bis
/// 30.10.2026", "21–31.12."; not the number of a row or of something counted ("3. – 14.
/// Oktober", "Sitzung 3 – 14. Oktober").
fn german_first_day(text: &str, from: usize, last: &DateMention) -> Option<(PartialDate, usize)> {
    static FIRST: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?:^|[^\w/.,:$-])(?:(?P<wd>{GERMAN_WEEKDAY})(?:\s*,\s*|\s+)(?:de[nmr]\s+)?)?(?P<day>\d{{1,2}})(?P<dot>\.)?(?:(?P<dash>\s*(?:-|–|—)\s*)|\s*,?\s*{GERMAN_BIS}\s+(?:den\s+)?)$"
        ))
    });
    let near = near_before(text, from, last);
    let captures = FIRST.captures(text.get(near..last.range.start)?)?;
    let day = captures.name("day")?;
    let number: u32 = day.as_str().parse().ok()?;
    if number >= last.start.day {
        return None;
    }
    let weekday = captures.name("wd");
    let at = near + weekday.map_or(day.start(), |m| m.start());
    let before = &text[..at];
    if weekday.is_none() {
        let line = before
            .lines()
            .next_back()
            .filter(|_| !before.ends_with('\n'));
        let opens_line = line.is_none_or(|line| !line.chars().any(char::is_alphanumeric));
        let spaced = captures
            .name("dash")
            .is_some_and(|dash| dash.as_str().contains(char::is_whitespace));
        let is_week = WEEKS_SPAN.contains(&(last.start.day - number));
        let no_dot = captures.name("dot").is_none() && !is_week;
        if is_counted(before)
            || opens_line && number <= LAST_ROW_NUMBER && (spaced || no_dot)
            || spaced && no_dot
        {
            return None;
        }
    }
    let weekday = weekday.filter(|_| !ends_with_weekday(before));
    let weekday = weekday.and_then(|m| weekday_of(m.as_str()));
    let start = PartialDate::new(last.start.year, last.start.month, number, weekday)?;
    Some((start, at))
}

/// Where to look for the days before `last`: not before `from`, where the date before it ends.
fn near_before(text: &str, from: usize, last: &DateMention) -> usize {
    let mut near = from.max(last.range.start.saturating_sub(FIRST_DAY_REACH));
    while !text.is_char_boundary(near) {
        near += 1;
    }
    near
}

/// Whether a text is German: it has several common German words, one of them in no language
/// beside it, and hardly any English, French or Chinese ones. (Words that English or French has
/// too, like "die" and "am", count for none.)
fn is_german(text: &str) -> bool {
    let (mut german, mut own, mut other) = (0_usize, false, 0_usize);
    for word in text.split(|c: char| !c.is_alphabetic()) {
        if word.is_empty() || word.len() > 24 {
            continue;
        }
        let is_chinese = word.starts_with(|c: char| matches!(c, '\u{4e00}'..='\u{9fff}'));
        let word = word.to_lowercase();
        let in_german = is_german_word(&word);
        german += usize::from(in_german);
        own |= in_german && !is_shared_word(&word);
        other += usize::from(is_chinese || is_other_word(&word));
    }
    own && german >= 2 && german > 3 * other
}

/// Whether the weekdays in a material have German names, whatever its language is: "Di 08.09." and
/// "Do 10.09." in a course taught in English. Nearly all days with such a name fit one calendar, as
/// "Do 3.4." and "Do 3.5.", two exercises, don't.
fn has_german_days(text: &str) -> bool {
    /// (Three exercises fit one by chance in 5 of 100 texts, four in 1.)
    const DAYS: usize = 4;
    let mut days: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
    let found = GERMAN.captures_iter(text).chain(DOTTED.captures_iter(text));
    for captures in found {
        let Some(name) = captures.name("wd").map(|name| name.as_str()) else {
            continue;
        };
        let month = &captures["mon"];
        let month = month.parse().ok().or_else(|| month_number(month));
        let (Some(day), Some(month), Some(weekday)) =
            (number(&captures, "day"), month, weekday_of(name))
        else {
            continue;
        };
        if name.starts_with(char::is_uppercase) {
            days.insert((month, day, weekday.num_days_from_monday()));
        }
    }
    // A calendar year, or one that goes on in the next year; the years from 2001 to 2028 have every
    // calendar.
    let fit = |year: i32, next_until: u32| {
        let fits = |(month, day, weekday): &&(u32, u32, u32)| {
            let year = year + i32::from(*month <= next_until);
            NaiveDate::from_ymd_opt(year, *month, *day)
                .is_some_and(|on| on.weekday().num_days_from_monday() == *weekday)
        };
        days.iter().filter(fits).count()
    };
    let most = (2001..=2028)
        .flat_map(|year| [fit(year, 0), fit(year, 7)])
        .max();
    days.len() >= DAYS && most.is_some_and(|most| most * 5 > days.len() * 4)
}

/// German words that Danish, Swedish, Norwegian, Dutch or Portuguese has too.
fn is_shared_word(word: &str) -> bool {
    matches!(
        word,
        "der"
            | "das"
            | "dem"
            | "ein"
            | "mit"
            | "bis"
            | "als"
            | "werden"
            | "januar"
            | "februar"
            | "juni"
            | "juli"
            | "oktober"
            | "termin"
            | "ende"
            | "ferien"
            | "thema"
            | "kapitel"
            | "wintersemester"
            | "sommersemester"
    )
}

fn is_german_word(word: &str) -> bool {
    matches!(
        word,
        "und"
            | "der"
            | "das"
            | "dem"
            | "ein"
            | "eine"
            | "einer"
            | "einem"
            | "einen"
            | "eines"
            | "ist"
            | "sind"
            | "wird"
            | "werden"
            | "nicht"
            | "kein"
            | "keine"
            | "keinen"
            | "für"
            | "fuer"
            | "mit"
            | "von"
            | "vom"
            | "zum"
            | "zur"
            | "auf"
            | "bis"
            | "nach"
            | "bei"
            | "über"
            | "oder"
            | "uhr"
            | "sie"
            | "wir"
            | "sich"
            | "auch"
            | "als"
            | "aus"
            | "durch"
            | "jede"
            | "jeden"
            | "jeweils"
            | "statt"
            | "montag"
            | "montags"
            | "dienstag"
            | "dienstags"
            | "mittwoch"
            | "mittwochs"
            | "donnerstag"
            | "donnerstags"
            | "freitag"
            | "freitags"
            | "samstag"
            | "sonnabend"
            | "sonntag"
            | "januar"
            | "februar"
            | "märz"
            | "juni"
            | "juli"
            | "oktober"
            | "dezember"
            | "woche"
            | "wochen"
            | "sitzung"
            | "sitzungen"
            | "vorlesung"
            | "vorlesungen"
            | "vorlesungsfrei"
            | "vorlesungsplan"
            | "vorlesungszeit"
            | "vorlesungstermine"
            | "seminarplan"
            | "seminartermine"
            | "semesterplan"
            | "modulhandbuch"
            | "veranstaltung"
            | "veranstaltungen"
            | "lehrveranstaltung"
            | "termin"
            | "termine"
            | "raum"
            | "beginn"
            | "ende"
            | "erste"
            | "ersten"
            | "erster"
            | "letzte"
            | "letzten"
            | "letzter"
            | "klausur"
            | "prüfung"
            | "ferien"
            | "herbstferien"
            | "weihnachtsferien"
            | "weihnachtspause"
            | "feiertag"
            | "abgabe"
            | "einführung"
            | "übung"
            | "übungen"
            | "thema"
            | "themen"
            | "wintersemester"
            | "sommersemester"
            | "kapitel"
            | "dozent"
            | "dozentin"
            | "frei"
            | "entfällt"
            | "fällt"
            | "findet"
    )
}

fn is_other_word(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "of"
            | "and"
            | "to"
            | "is"
            | "are"
            | "be"
            | "will"
            | "for"
            | "with"
            | "on"
            | "at"
            | "by"
            | "from"
            | "this"
            | "that"
            | "you"
            | "your"
            | "we"
            | "our"
            | "or"
            | "not"
            | "no"
            | "it"
            | "as"
            | "have"
            | "has"
            | "class"
            | "classes"
            | "week"
            | "weeks"
            | "first"
            | "last"
            | "read"
            | "reading"
            | "readings"
            | "page"
            | "pages"
            | "pp"
            | "chapter"
            | "chapters"
            | "lecture"
            | "lectures"
            | "quiz"
            | "exam"
            | "midterm"
            | "essay"
            | "assignment"
            | "homework"
            | "discussion"
            | "notes"
            | "introduction"
            | "part"
            | "review"
            | "section"
            | "sections"
            | "paper"
            | "project"
            | "office"
            | "hours"
            | "room"
            | "due"
            | "see"
            | "course"
            | "le"
            | "la"
            | "les"
            | "et"
            | "une"
            | "est"
            | "pour"
            | "avec"
            | "dans"
            | "cours"
            | "semaine"
            | "semaines"
            | "sur"
            | "aux"
            | "sont"
            | "pas"
            | "séance"
            | "séances"
            | "examen"
    )
}

/// An abbreviated month name, whose dot doesn't end the sentence.
fn is_short_month(name: &str) -> bool {
    let name = name.to_lowercase();
    !FULL_NAME.is_match(&name)
        && !matches!(
            name.as_str(),
            "may" | "mars" | "mai" | "juin" | "août" | "aout" | "juni" | "juli" | "märz" | "maerz"
        )
}

/// The month of an English, French or German name or abbreviation ("Sept.", "août", "fevr",
/// "Okt").
fn month_number(text: &str) -> Option<u32> {
    let name: String = text
        .trim_end_matches('.')
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'é' => 'e',
            'û' => 'u',
            'ä' => 'a',
            other => other,
        })
        .collect();
    let month = match name.get(..3)? {
        "jan" => 1,
        "feb" | "fev" => 2,
        "mar" | "mrz" | "mae" => 3,
        "apr" | "avr" => 4,
        "may" | "mai" => 5,
        "jun" => 6,
        "jul" => 7,
        "jui" if name.starts_with("juin") => 6,
        "jui" => 7,
        "aug" | "aou" => 8,
        "sep" => 9,
        "oct" | "okt" => 10,
        "nov" => 11,
        "dec" | "dez" => 12,
        _ => return None,
    };
    Some(month)
}

/// English, French or German (no abbreviation means two days: "mar." is only read as a weekday
/// where the French pattern found one).
fn weekday_of(text: &str) -> Option<Weekday> {
    let name = text.trim_end_matches('.').to_ascii_lowercase();
    let german = match name.as_str() {
        "mo" => Some(Weekday::Mon),
        "di" => Some(Weekday::Tue),
        "mi" => Some(Weekday::Wed),
        "do" => Some(Weekday::Thu),
        "fr" => Some(Weekday::Fri),
        "sa" | "sonnabend" | "sonnabends" => Some(Weekday::Sat),
        "so" => Some(Weekday::Sun),
        _ => None,
    };
    if german.is_some() {
        return german;
    }
    Some(match name.get(..3)? {
        "die" => Weekday::Tue,
        "mit" => Weekday::Wed,
        "don" => Weekday::Thu,
        "fre" => Weekday::Fri,
        "son" => Weekday::Sun,
        "mon" | "lun" => Weekday::Mon,
        "tue" | "mar" => Weekday::Tue,
        "wed" | "mer" => Weekday::Wed,
        "thu" | "jeu" => Weekday::Thu,
        "fri" | "ven" => Weekday::Fri,
        "sat" | "sam" => Weekday::Sat,
        "sun" | "dim" => Weekday::Sun,
        _ => return None,
    })
}

fn chinese_weekday(text: &str) -> Option<Weekday> {
    Some(match text {
        "一" => Weekday::Mon,
        "二" => Weekday::Tue,
        "三" => Weekday::Wed,
        "四" => Weekday::Thu,
        "五" => Weekday::Fri,
        "六" => Weekday::Sat,
        "日" | "天" => Weekday::Sun,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// Week tokens in schedule tables
// ---------------------------------------------------------------------------------------------

/// "Week 0", "week 3", "Wk 12", "第3周", "Woche 3": a schedule's week number (0 allowed). "KW
/// 42" is a week of the year, no week of a course, and "1. Woche: 12.10." has a date.
static WEEK_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?:(?-u:\b)(?:(?:week|wk|semaine|sem\.)\s*[-–—.:#]?|(?:semester|vorlesungs)?woche)\s*(?P<n>\d{1,2})(?-u:\b)|第\s*(?P<zh>\d{1,2})\s*[周週])",
    )
});

/// A header cell that names the week column.
static WEEK_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)(?:(?-u:\b)(?:week|wk|semaines?|sem|(?:semester|vorlesungs)?woche)(?-u:\b)|[周週])")
});

/// A row that starts with a bare number ("1  Demo basics"), also in a Markdown table, whose
/// rows may start with a bar ("| 1 | Demo basics |", "| **1** | …").
static LEADING_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^\s*(?:\|\s*)?(?:\*\*|__)?(?P<n>\d{1,2})(?:\*\*|__)?(?:\s|$|[.)|:\t])")
});

/// Largest week number a schedule may have (a full-year course has ~26).
const MAX_SCHEDULE_WEEK: u32 = 40;

/// The first week token in `text` (Week 0 allowed).
pub fn week_number(text: &str) -> Option<u32> {
    let text = normalise(text);
    WEEK_TOKEN.captures_iter(&text).find_map(|captures| {
        let n: u32 = captures
            .name("n")
            .or_else(|| captures.name("zh"))?
            .as_str()
            .parse()
            .ok()?;
        (n <= MAX_SCHEDULE_WEEK).then_some(n)
    })
}

/// A table row's week: its own week token, or a leading bare number when the column's
/// `header` names the week (V4, review finding 4).
pub fn leading_week_number(row: &str, header: Option<&str>) -> Option<u32> {
    if let Some(week) = week_number(row) {
        return Some(week);
    }
    let header = header?;
    if !WEEK_HEADER.is_match(header) {
        return None;
    }
    let row = normalise(row);
    let n: u32 = LEADING_NUMBER.captures(&row)?["n"].parse().ok()?;
    (n <= MAX_SCHEDULE_WEEK).then_some(n)
}

// ---------------------------------------------------------------------------------------------
// Years (V5)
// ---------------------------------------------------------------------------------------------

/// Where a date without (or with) a year lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Date(NaiveDate),
    /// Two candidate years fit the weekday.
    AmbiguousYear,
    /// The weekday fits no candidate year (or the written year): the text is probably from
    /// another year's syllabus.
    WeekdayMismatch,
    /// No such date (e.g. February 30, or February 29 in a common year).
    Invalid,
}

/// A weekday picks among candidate years within this many days of the anchor.
const WEEKDAY_WINDOW_DAYS: i64 = 183;
/// Other dates take the smallest year from the first class minus this many days…
const BEFORE_FIRST_CLASS_DAYS: i64 = 7;
/// …up to this many days after it (13 months).
const AFTER_FIRST_CLASS_DAYS: i64 = 396;

/// The first class's date: the candidate year nearest to `around` (a date with a year from the
/// syllabus, the session, the resolved week 1, the LMS term, or today — V5), within 6 months.
pub fn place_first(date: PartialDate, around: NaiveDate) -> Placement {
    if let Some(year) = date.year {
        return with_year(date, year);
    }
    let candidates = candidates(date, around);
    if candidates.is_empty() {
        return Placement::Invalid;
    }
    if date.weekday.is_some() {
        return by_weekday(date, &candidates, around);
    }
    let nearest = candidates
        .into_iter()
        .min_by_key(|candidate| days_between(around, *candidate).abs())
        .expect("not empty");
    Placement::Date(nearest)
}

/// Any other date of the course: the smallest year that puts it on or after `first_class`
/// minus 7 days and within 13 months of it; a weekday in the text must fit (else the weekday
/// picks among candidates within 6 months of the first class).
pub fn place_after(date: PartialDate, first_class: NaiveDate) -> Placement {
    if let Some(year) = date.year {
        return with_year(date, year);
    }
    let candidates = candidates(date, first_class);
    if candidates.is_empty() {
        return Placement::Invalid;
    }
    let from = add_days(first_class, -BEFORE_FIRST_CLASS_DAYS);
    let smallest = candidates.iter().copied().find(|candidate| {
        *candidate >= from && days_between(first_class, *candidate) <= AFTER_FIRST_CLASS_DAYS
    });
    match (smallest, date.weekday) {
        (Some(found), None) => Placement::Date(found),
        (Some(found), Some(weekday)) if found.weekday() == weekday => Placement::Date(found),
        (_, Some(_)) => by_weekday(date, &candidates, first_class),
        (None, None) => Placement::Invalid,
    }
}

/// The end of a range: the smallest year that puts it on or after its start.
pub fn place_end(end: PartialDate, start: NaiveDate) -> Placement {
    if let Some(year) = end.year {
        return with_year(end, year);
    }
    let found = [start.year(), start.year() + 1]
        .into_iter()
        .filter_map(|year| NaiveDate::from_ymd_opt(year, end.month, end.day))
        .find(|candidate| *candidate >= start);
    match found {
        Some(found) if end.weekday.is_none_or(|w| found.weekday() == w) => Placement::Date(found),
        Some(_) => Placement::WeekdayMismatch,
        None => Placement::Invalid,
    }
}

fn with_year(date: PartialDate, year: i32) -> Placement {
    match NaiveDate::from_ymd_opt(year, date.month, date.day) {
        Some(found) if date.weekday.is_none_or(|w| found.weekday() == w) => Placement::Date(found),
        Some(_) => Placement::WeekdayMismatch,
        None => Placement::Invalid,
    }
}

/// The date in the years around `anchor`, ascending.
fn candidates(date: PartialDate, anchor: NaiveDate) -> Vec<NaiveDate> {
    (anchor.year() - 1..=anchor.year() + 1)
        .filter_map(|year| NaiveDate::from_ymd_opt(year, date.month, date.day))
        .collect()
}

fn by_weekday(date: PartialDate, candidates: &[NaiveDate], anchor: NaiveDate) -> Placement {
    let fitting: Vec<NaiveDate> = candidates
        .iter()
        .copied()
        .filter(|c| days_between(anchor, *c).abs() <= WEEKDAY_WINDOW_DAYS)
        .filter(|c| Some(c.weekday()) == date.weekday)
        .collect();
    match fitting[..] {
        [only] => Placement::Date(only),
        [] => Placement::WeekdayMismatch,
        _ => Placement::AmbiguousYear,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn partial(month: u32, day: u32) -> PartialDate {
        PartialDate {
            year: None,
            month,
            day,
            weekday: None,
        }
    }

    /// (month, day) of a range's start, and of its end if any.
    type Found = ((u32, u32), Option<(u32, u32)>);

    /// (month, day) pairs of the starts and ends found in `text`.
    fn found(text: &str, order: Option<NumericOrder>) -> Vec<Found> {
        find_dates(text, order)
            .iter()
            .map(|m| {
                (
                    (m.start.month, m.start.day),
                    m.end.map(|e| (e.month, e.day)),
                )
            })
            .collect()
    }

    #[test]
    fn month_names_abbreviations_ordinals_and_weekdays() {
        for (text, month, day) in [
            ("Classes begin September 8", 9, 8),
            ("classes begin Sept. 8th", 9, 8),
            ("first lecture: Sep 8", 9, 8),
            ("Tuesday, September 8, 2026", 9, 8),
            ("Tues., Sept. 8", 9, 8),
            ("Sept 8 (Tue)", 9, 8),
            ("8 September 2026", 9, 8),
            ("the 8th of September", 9, 8),
            ("Dec. 10", 12, 10),
            ("MAY 5", 5, 5),
        ] {
            let dates = find_dates(text, None);
            assert_eq!(dates.len(), 1, "{text}: {dates:?}");
            assert_eq!(
                (dates[0].start.month, dates[0].start.day),
                (month, day),
                "{text}"
            );
            assert_eq!(dates[0].form, DateForm::MonthName, "{text}");
        }
        for (text, year) in [
            ("8 September 2026", Some(2026)),
            ("8 Sept. 2026", Some(2026)),
            ("8 Sept., 2026", Some(2026)),
            ("It ends on 8 September. 2026 students are welcome.", None),
        ] {
            let dates = find_dates(text, None);
            assert_eq!(dates[0].start.year, year, "{text}");
        }
        let with_weekday = &find_dates("Tuesday, September 8, 2026", None)[0];
        assert_eq!(with_weekday.start.weekday, Some(Weekday::Tue));
        assert_eq!(with_weekday.start.year, Some(2026));
        assert_eq!(
            find_dates("Sept 8 (Tue)", None)[0].start.weekday,
            Some(Weekday::Tue)
        );
    }

    #[test]
    fn a_time_after_a_date_is_no_day() {
        for (text, month, day) in [
            ("Monday 28 September 10:00", 9, 28),
            ("28 September 10.30 Hall B", 9, 28),
            ("8 December 2 pm", 12, 8),
            ("le 8 décembre 14 h", 12, 8),
            ("Monday 28 September 10 students", 9, 28),
            ("Lecture 3 Sept 10", 9, 10),
            ("3 Sept 10 Topic", 9, 10),
        ] {
            assert_eq!(found(text, None), [((month, day), None)], "{text}");
        }
        assert_eq!(found("September 10:00", None), []);
    }

    #[test]
    fn a_year_of_two_digits_after_a_day_first_date() {
        for (text, month, day) in [
            ("First class: 28 Sep 26", 9, 28),
            ("Tue 8 Sep 26, first class", 9, 8),
            ("8 Sep 26: first class", 9, 8),
            ("First class: 8 Sep 26", 9, 8),
            ("28 Sep 26 first class", 9, 28),
        ] {
            let dates = find_dates(text, None);
            assert_eq!(dates.len(), 1, "{text}");
            assert_eq!(dates[0].start.year, Some(2026), "{text}");
            assert_eq!(
                (dates[0].start.month, dates[0].start.day),
                (month, day),
                "{text}"
            );
        }
        // A lecture's or a schedule row's number.
        for text in ["Lecture 3 Sept 26", "3 Sept 26 Topic"] {
            assert_eq!(found(text, None), [((9, 26), None)], "{text}");
            assert_eq!(find_dates(text, None)[0].start.year, None, "{text}");
        }
    }

    #[test]
    fn dates_as_spreadsheets_write_them() {
        for (text, year) in [
            ("1 | 14-Sep | Intro", None),
            ("14-Sep-2026", Some(2026)),
            ("14-Sep-26", Some(2026)),
            ("Sep-14", None),
            ("Mon 14-Sep", None),
        ] {
            assert_eq!(found(text, None), [((9, 14), None)], "{text}");
            assert_eq!(find_dates(text, None)[0].start.year, year, "{text}");
        }
        // A dash between two dates is a range's.
        assert_eq!(found("Oct 26-Nov 1", None), [((10, 26), Some((11, 1)))]);
        assert_eq!(found("8 Sep-10 Oct", None), [((9, 8), Some((10, 10)))]);
        assert_eq!(found("Week 3-Sept 14", None), [((9, 14), None)]);
    }

    #[test]
    fn around_the_clock_is_no_date() {
        assert_eq!(numeric_order("Help 24/7. First class 9/1."), None);
        let order = numeric_order("Help 24/7. First class 9/1, break 10/13, last class 12/15.");
        assert_eq!(order, Some(NumericOrder::MonthFirst));
        let dates = found("Help 24/7. First class 9/1.", order);
        assert_eq!(dates, [((9, 1), None)]);
        // 24 July, where the day comes first.
        let order = numeric_order("Week 1: 24/7. Week 2: 31/7.");
        assert_eq!(order, Some(NumericOrder::DayFirst));
        assert_eq!(found("Week 1: 24/7", order), [((7, 24), None)]);
    }

    #[test]
    fn iso_and_chinese_dates() {
        assert_eq!(found("Exam: 2026-12-15", None), [((12, 15), None)]);
        assert_eq!(found("2026/09/08", None), [((9, 8), None)]);
        assert_eq!(found("开学：9月8日", None), [((9, 8), None)]);
        let full = &find_dates("2026年9月8日（周二）", None)[0];
        assert_eq!(full.start.year, Some(2026));
        assert_eq!(full.start.weekday, Some(Weekday::Tue));
        assert_eq!(full.form, DateForm::Chinese);
        assert_eq!(found("１０月２６日", None), [((10, 26), None)]);
    }

    /// A tab is the border between two cells: a month and a number in two of them are no date. A
    /// weekday may have a cell of its own.
    #[test]
    fn no_date_is_made_of_two_cells() {
        for text in [
            "Final exam\tDecember\t30%",
            "Final exam\t30\tDecember",
            "Final exam\t35%\tDecember\t18 DH",
            "Essay 2\tOctober",
            "May\t10%",
            "Final exam: December\t30%",
            "Final exam: December\t30 marks",
        ] {
            assert!(found(text, None).is_empty(), "{text}");
        }
        for (text, expected) in [
            ("Final exam\t40%\tDec 14", ((12, 14), None)),
            ("Reading week\tOct 26-30", ((10, 26), Some((10, 30)))),
            ("3\tTue\tSept 22\tSlips", ((9, 22), None)),
            ("Sept 8\t2026 edition", ((9, 8), None)),
            ("Sept 22\t24 pages", ((9, 22), None)),
        ] {
            assert_eq!(found(text, None), [expected], "{text}");
        }
        for text in [
            "3\tWed\tSept 22\tSlips",
            "3\tMi.\t22. September\tTon",
            "3\tmer.\t22 sept.\tArgile",
            "3\tmercredi\t22 septembre\tArgile",
        ] {
            let dates = find_dates(text, None);
            assert_eq!(dates[0].start.weekday, Some(Weekday::Wed), "{text}");
        }
    }

    /// A tab inside a date is no border between two cells.
    #[test]
    fn a_tab_in_a_date_is_a_space() {
        for (text, expected) in [
            ("Last class: December\t8, 2026.", ((12, 8), None)),
            ("Last class\tDecember\t8, 2026", ((12, 8), None)),
            ("Final exam: December\t14", ((12, 14), None)),
            (
                "Derni\u{e8}re s\u{e9}ance : 8\td\u{e9}cembre",
                ((12, 8), None),
            ),
            (
                "Exam period: December 10\t\u{2013}\t22, 2026.",
                ((12, 10), Some((12, 22))),
            ),
            (
                "Exams\tDecember 10\t-\tDecember 22, 2026",
                ((12, 10), Some((12, 22))),
            ),
            ("Week\t1 Sept 8\tClay", ((9, 8), None)),
        ] {
            assert_eq!(found(text, None), [expected], "{text}");
        }
    }

    /// A number joined to a date is read as a day of it, or the date isn't read at all.
    #[test]
    fn no_day_joined_to_a_date_is_lost() {
        let one = |day: u32| vec![((10, day), None)];
        let two = vec![((10, 13), None), ((10, 15), None)];
        for (text, expected) in [
            ("No class October 13, 15.", two.clone()),
            ("No class on October 13/15 (retreat)", two.clone()),
            ("No class on 13, 15 October", two.clone()),
            ("No class on 13/15 October", two.clone()),
            ("No class October 13 and Thursday 15", two.clone()),
            ("No class Tue 13 and Thu 15 October", two.clone()),
            ("No class October 13--15", vec![((10, 13), Some((10, 15)))]),
            (
                "No class Tue October 13 – Thu 15",
                vec![((10, 13), Some((10, 15)))],
            ),
            (
                "Fall break from October 12 to 13 marks the middle of term",
                vec![((10, 12), Some((10, 13)))],
            ),
            // Nothing tells what the other number is.
            ("No class October 13 and 15–17", vec![]),
            ("13/15 October: no class", vec![]),
            ("September 8, 2026 – 18, 2026-12-01", vec![((12, 1), None)]),
            // It is something else.
            ("October 13 – 15 pages of reading", one(13)),
            ("October 13, 14 short stories", one(13)),
            ("October 13, 15-20", one(13)),
            ("October 13, 2 chapters", one(13)),
            ("October 13, 14:30", one(13)),
        ] {
            assert_eq!(found(text, None), expected, "{text}");
        }
        let range = &find_dates("Wed Nov 25 – Fri 27", None)[0];
        assert_eq!(range.end.unwrap().weekday, Some(Weekday::Fri));
    }

    /// Of a number before the month and one after it, only one is the day.
    #[test]
    fn hours_and_minutes_are_no_days() {
        for (text, expected) in [
            ("No lecture on 13 October 10–12", Some((10, 13))),
            ("No lecture 13 October 10–12", Some((10, 13))),
            ("No class: 13 October 10 to 12", Some((10, 13))),
            ("No class at 10:30 October 27", Some((10, 27))),
            ("No class at 10:30 October 26", Some((10, 26))),
            ("Cours à 10.30 octobre", None),
            ("Lecture 3 Sept 10", Some((9, 10))),
            ("3 Sept 10 Topic", Some((9, 10))),
            ("5 Sept 26 – 3 films", Some((9, 5))),
            ("Case 3 October 14", Some((10, 14))),
            // October 2 or October 26.
            ("Sorting 2 Oct 26", None),
        ] {
            let expected: Vec<_> = expected.into_iter().map(|day| (day, None)).collect();
            assert_eq!(found(text, None), expected, "{text}");
        }
        // A schedule's rows, whose week number stands right before the month.
        for (row, expected) in [
            ("2 Sep 7–11 Maps", ((9, 7), Some((9, 11)))),
            ("2 Sep 7 - 11 Maps", ((9, 7), Some((9, 11)))),
            ("5 Sep 28 – Oct 2 Names", ((9, 28), Some((10, 2)))),
        ] {
            assert_eq!(found(row, None), [expected], "{row}");
        }
        assert_eq!(
            find_dates("Submission on 28 Sep 26", None)[0].start.year,
            Some(2026)
        );
    }

    #[test]
    fn a_mark_or_a_longer_number_fixes_no_order() {
        for (material, order) in [
            ("You need 10/20 to pass. No class on 6/10.", None),
            ("Updated 2026/08/25. No class on 6/10.", None),
            ("Version 2.1/13. No class on 6/10.", None),
            ("Versions 2.1/13 and 2.1/14. No class on 6/10.", None),
            ("9/8, 9/8 and 9/22, then 9/22", None),
            (
                "Cours : 8/9, 15/9, 22/9. Il faut 10/20.",
                Some(NumericOrder::DayFirst),
            ),
            ("Week 3 (9/22): maps", Some(NumericOrder::MonthFirst)),
            ("第3周（9/22）", Some(NumericOrder::MonthFirst)),
            ("Midterm Tue 9/22", Some(NumericOrder::MonthFirst)),
            ("Midterm 9/22/2026", Some(NumericOrder::MonthFirst)),
            ("Examen le mar. 13/10", Some(NumericOrder::DayFirst)),
            ("Tue 9/22 and 22/9/2026", None),
        ] {
            assert_eq!(numeric_order(material), order, "{material}");
        }
    }

    #[test]
    fn mar_before_a_day_may_be_mardi() {
        for (text, expected) in [
            ("mar. 13/10 : pas de cours", vec![((10, 13), None)]),
            (
                "Pas de cours les mar. 13 et jeu. 15 octobre",
                vec![((10, 13), None), ((10, 15), None)],
            ),
            (
                "Relâche du mar. 13 au ven. 16 octobre",
                vec![((10, 13), Some((10, 16)))],
            ),
            // Tuesday the 13th of what?
            ("Cours annulé mar. 13", vec![]),
            ("Quiz on Mar. 13", vec![((3, 13), None)]),
            ("Mar 13 | Novels", vec![((3, 13), None)]),
        ] {
            assert_eq!(found(text, None), expected, "{text}");
        }
    }

    #[test]
    fn a_year_is_one_that_a_course_can_have() {
        for (text, year) in [
            ("No class October 13, 1000-word reflection due", None),
            ("No class October 13, 2000-word response due", None),
            ("No class October 13 1300–1500", None),
            ("No class October 13, 2030–2200", None),
            ("No class 13 October 1300", None),
            ("No class October 13, 2026 (holiday)", Some(2026)),
            ("No class October 13, 2025", Some(2025)),
        ] {
            let dates = find_dates(text, None);
            assert_eq!(dates.len(), 1, "{text}");
            let start = dates[0].start;
            assert_eq!(
                (start.month, start.day, start.year),
                (10, 13, year),
                "{text}"
            );
        }
        assert!(find_dates("1000-10-13", None).is_empty());
    }

    #[test]
    fn markdown_underscores_hide_nothing() {
        for (text, plain) in [
            ("_No class on October 13._", "No class on October 13."),
            ("__No class__ on October 13", "No class on October 13"),
            ("No class on __October 13__", "No class on October 13"),
            ("week_3_slides_v2.pdf", "week_3_slides_v2.pdf"),
            ("a_ _b __c__", "a b c"),
            // An accent is next to its letter once the underscore is away.
            ("e_\u{0301}Sep-1", "\u{e9}Sep-1"),
        ] {
            assert_eq!(normalise(text), plain);
            assert_eq!(normalise(plain), plain);
        }
        assert_eq!(
            found("No class on __October 13__", None),
            [((10, 13), None)]
        );
    }

    #[test]
    fn a_month_takes_no_number_of_another_sentence() {
        for (text, expected) in [
            ("The last class is in December. 8 labs count.", None),
            ("The last class is on Dec. 8", Some((12, 8))),
            ("Week 12 may be cancelled", None),
            ("Only 12 may not be enough", None),
            ("The last class is on 12 may", Some((5, 12))),
            ("Last class: 12 May", Some((5, 12))),
        ] {
            let expected: Vec<_> = expected.into_iter().map(|day| (day, None)).collect();
            assert_eq!(found(text, None), expected, "{text}");
        }
    }

    #[test]
    fn days_listed_with_their_month_once() {
        for (text, expected) in [
            (
                "No class on October 13 and 15.",
                vec![(13, None), (15, None)],
            ),
            (
                "No class October 13th & 15th (holiday)",
                vec![(13, None), (15, None)],
            ),
            ("Fall break is October 26 and 27", vec![(26, Some(27))]),
            (
                "Oct 13, 15 and 20",
                vec![(13, None), (15, None), (20, None)],
            ),
            ("October 26, 27, and 28, 2026", vec![(26, Some(28))]),
            ("October 12–13 and 15", vec![(12, Some(13)), (15, None)]),
            (
                "no classes on 13 or 15 October",
                vec![(13, None), (15, None)],
            ),
            ("the 26th and 27th of October", vec![(26, Some(27))]),
            ("les 13 et 15 octobre", vec![(13, None), (15, None)]),
            ("between October 12 and October 16", vec![(12, Some(16))]),
            ("between October 12 and 16", vec![(12, Some(16))]),
            (
                "between the 12th and the 16th of October",
                vec![(12, Some(16))],
            ),
            ("entre le 12 et le 16 octobre", vec![(12, Some(16))]),
            (
                "between October 12, 14 and October 16",
                vec![(12, None), (16, None)],
            ),
            ("10月12日和14日停课", vec![(12, None), (14, None)]),
            // Something else that is counted.
            ("due October 13 and 15 points", vec![(13, None)]),
            ("October 13 and 15% of the grade", vec![(13, None)]),
            ("October 13 and 2 pm", vec![(13, None)]),
            ("October 13 and 15:30", vec![(13, None)]),
            ("October 13 and 5", vec![(13, None)]),
            ("Cases 3 and 15 October", vec![(15, None)]),
            ("Weeks 3 and 4 October", vec![(4, None)]),
            ("October 13, 15 people", vec![(13, None)]),
        ] {
            let found = found(text, None);
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(day, end): (u32, Option<u32>)| ((10, day), end.map(|end| (10, end))))
                .collect();
            assert_eq!(found, expected, "{text}");
        }
        let year = find_dates("October 13 and 15, 2026", None)[1].start.year;
        assert_eq!(year, Some(2026));
    }

    #[test]
    fn ranges() {
        assert_eq!(
            found("Reading week: Oct 26–30", None),
            [((10, 26), Some((10, 30)))]
        );
        assert_eq!(found("Oct 26 - 30", None), [((10, 26), Some((10, 30)))]);
        assert_eq!(
            found("October 26 to November 1", None),
            [((10, 26), Some((11, 1)))]
        );
        assert_eq!(
            found("Mon Oct 26 – Fri Oct 30", None),
            [((10, 26), Some((10, 30)))]
        );
        assert_eq!(
            found("阅读周：10月26日至30日", None),
            [((10, 26), Some((10, 30)))]
        );
        assert_eq!(found("10月26日-11月1日", None), [((10, 26), Some((11, 1)))]);
        let exams = &find_dates("Final exam period: Dec. 10-22, 2026", None)[0];
        assert_eq!(exams.start.year, Some(2026));
        assert_eq!(exams.end.map(|e| (e.day, e.year)), Some((22, Some(2026))));
        // "Dec 22 – Jan 8" crosses the year.
        assert_eq!(found("Dec 22 – Jan 8", None), [((12, 22), Some((1, 8)))]);
        // A year only at its end is the year before for a start in the old year.
        for text in [
            "Winter break: December 23 to January 8, 2027",
            "from the 23rd of December to the 8th of January 2027",
            "du 23 décembre au 8 janvier 2027",
        ] {
            let mention = &find_dates(text, None)[0];
            let end = mention.end.expect("a range");
            assert_eq!(
                (mention.start.year, end.year),
                (Some(2026), Some(2027)),
                "{text}"
            );
        }
        // Not ranges: a time after a date, and a backwards day.
        assert_eq!(found("Sept 8 - 10:30am", None), [((9, 8), None)]);
        assert_eq!(found("Oct 26 - 3 readings", None), [((10, 26), None)]);
    }

    /// CAL-39 (the grammar part): unambiguous numeric dates only, unless the material fixes
    /// the order.
    #[test]
    fn numeric_dates_need_an_unambiguous_order() {
        assert_eq!(found("Midterm 9/22", None), [((9, 22), None)]);
        assert_eq!(found("Midterm 22/9", None), [((9, 22), None)]);
        assert!(found("Quiz 9/8", None).is_empty());
        let material = "Midterm 9/22. Final 12/15. Quiz 9/8.";
        let order = numeric_order(material);
        assert_eq!(order, Some(NumericOrder::MonthFirst));
        assert_eq!(found("Quiz 9/8", order), [((9, 8), None)]);
        assert_eq!(
            numeric_order("Test 22/9, quiz 8/9 and exam 15/12"),
            Some(NumericOrder::DayFirst)
        );
        assert_eq!(
            found("quiz 8/9", Some(NumericOrder::DayFirst)),
            [((9, 8), None)]
        );
        assert_eq!(numeric_order("9/22 and 22/9"), None);
        assert_eq!(numeric_order("nothing"), None);
        let with_year = &find_dates("Due Tue 9/22/26", None)[0];
        assert_eq!(with_year.start.year, Some(2026));
        assert_eq!(with_year.start.weekday, Some(Weekday::Tue));
        assert!(found("13/13", None).is_empty());
        assert!(found("page 3/12", None).is_empty());
    }

    #[test]
    fn plain_text_is_not_a_date() {
        for text in [
            "May the course go well",
            "March forward with Assignment 1",
            "Lecture 3 at 10:30",
            "Dec 2026 exam period",
            "Room 2026 in building 9",
            "Week 3 slides",
        ] {
            assert!(find_dates(text, None).is_empty(), "{text}");
        }
    }

    #[test]
    fn syllabus_noise_is_not_a_date() {
        for text in [
            "Office hours: Tue 2-4pm, DH 2060",
            "Prerequisite: CSC148/108",
            "ISBN 978-0-13-468599-1",
            "Worth 25% of the grade; chapters 3-5",
            "Version 2.3 of the notes",
            "Sep 2026 intake",
        ] {
            assert!(find_dates(text, None).is_empty(), "{text}");
        }
        // Dates among the noise are still found.
        assert_eq!(
            found("Assignment 2 (10%) due Oct 9 at 11:59pm", None),
            [((10, 9), None)]
        );
        assert_eq!(
            found("Tests: 10/15-10/19", None),
            [((10, 15), Some((10, 19)))]
        );
        assert_eq!(found("May 5-6", None), [((5, 5), Some((5, 6)))]);
    }

    #[test]
    fn several_dates_in_one_line() {
        assert_eq!(
            found("Week 1 (Sept 8) … Week 2 (Sept 15)", None),
            [((9, 8), None), ((9, 15), None)]
        );
        // "3 Sept 10": the month-name reading that ends later wins.
        assert_eq!(found("Lecture 3 Sept 10", None), [((9, 10), None)]);
    }

    /// A range may name its month once, at its end.
    /// Of two weekdays before two days, the first one is the first day's.
    #[test]
    fn weekdays_named_before_their_days() {
        use Weekday::{Mon, Thu, Tue};
        for (text, day, weekday) in [
            ("No class Thursday and Friday, October 15–16", (10, 15), Thu),
            ("No class Thursday-Friday, October 15-16", (10, 15), Thu),
            ("Monday to Friday, October 26 to 30", (10, 26), Mon),
            ("Tuesday, October 27", (10, 27), Tue),
        ] {
            let start = find_dates(text, None)[0].start;
            assert_eq!((start.month, start.day), day, "{text}");
            assert_eq!(start.weekday, Some(weekday), "{text}");
        }
    }

    #[test]
    fn ranges_that_name_the_month_last() {
        let reading_week = [((10, 26), Some((10, 30)))];
        for text in [
            "Reading week runs from the 26th to the 30th of October.",
            "Reading week: 26–30 October",
            "Reading week 26-30 October 2026",
            "Reading week (26 – 30 October)",
            "No class from 26 – 30 October",
            "Monday 26 to Friday 30 October",
            "26th – 30th October: reading week",
            "Week 8: 26–30 October",
            "la semaine de lecture, du 26 au 30 octobre 2026",
            "du lundi 26 au vendredi 30 octobre",
            "October 26 to the 30th",
        ] {
            assert_eq!(found(text, None), reading_week, "{text}");
        }
        let with_year = &find_dates("du 26 au 30 octobre 2026", None)[0];
        assert_eq!(with_year.start.year, Some(2026));
        assert_eq!(with_year.end.and_then(|e| e.year), Some(2026));
        let text = "Reading week: the 26th to the 30th of October.";
        let mention = &find_dates(text, None)[0];
        assert_eq!(&text[mention.range.clone()], "26th to the 30th of October");
        // A number that counts weeks, lectures or anything else is no day.
        for text in [
            "Week 3 – 14 September",
            "Week 3-14 September",
            "3 – 14 September  Demo basics",
            "| 3 – 14 September | Demo basics |",
            "Lecture 3 - 14 September",
            "Chapters 3-14 September",
            "Essay 2 – 14 September",
            "Midterm 1 – 14 September",
            "Exam 1 – 14 September",
            "Exam 1–14 September",
            "Reading 3 – 14 September",
            "Reading 3–14 September",
            "Week: 1 – 14 September",
            "Week 2: Exam 1 – 14 September",
            "Class: 1 – 14 September",
            "Lesson 1–14 September",
            "Workshop 2–14 September",
            "Presentation 2–14 September",
            "Paper 2–14 September",
            "Day 1–14 September",
            "9:00-10:00, 14 September",
            "Room 3.12 – 14 September",
            "Case 3–14 September",
            "Debate 1-14 September",
        ] {
            assert_eq!(found(text, None), [((9, 14), None)], "{text}");
        }
        // Days with a name aren't numbered by it.
        for text in [
            "Exam period 10 – 22 December",
            "Exams 10 – 22 December",
            "Exam: 10 – 22 December",
            "Examinations: 10–22 December",
        ] {
            assert_eq!(found(text, None), [((12, 10), Some((12, 22)))], "{text}");
        }
        for text in [
            "Break: 26 – 30 October",
            "Relâche 26–30 octobre",
            "Midterm vacation 26–30 October",
            "Kinship 26–30 October",
        ] {
            assert_eq!(found(text, None), reading_week, "{text}");
        }
        assert_eq!(
            found("Thanksgiving 25–27 November", None),
            [((11, 25), Some((11, 27)))]
        );
        // The days don't go backwards, and a date before isn't taken twice.
        assert_eq!(
            found("the 30th to the 2nd of November", None),
            [((11, 2), None)]
        );
        assert_eq!(
            found("26 October to 30 October", None),
            [((10, 26), Some((10, 30)))]
        );
    }

    #[test]
    fn a_colon_ends_a_range_but_a_time_is_no_day() {
        assert_eq!(
            found(
                "Reading week is October 26 to 30: there are no classes.",
                None
            ),
            [((10, 26), Some((10, 30)))]
        );
        for text in [
            "Sept 8 - 10:30am",
            "Sept 8 - 10 am",
            "Sept 8 – 10am",
            "Sept 8 to 10 p.m.",
            "8 septembre - 10 h 30",
            "8 septembre - 10h",
            "Sept 8 – 2026 edition",
        ] {
            assert_eq!(found(text, None), [((9, 8), None)], "{text}");
        }
    }

    #[test]
    fn french_dates_are_read_day_first() {
        for (text, month, day) in [
            ("Le cours commence le mardi 8 septembre 2026.", 9, 8),
            ("le 1er décembre", 12, 1),
            ("le 1er DÉCEMBRE", 12, 1),
            ("2 dec. 2026", 12, 2),
            ("12 janv.", 1, 12),
            ("3 fevrier", 2, 3),
            ("3 févr. 2027", 2, 3),
            ("9 mars", 3, 9),
            ("7 avr.", 4, 7),
            ("5 mai", 5, 5),
            ("15 juin", 6, 15),
            ("15 juillet", 7, 15),
            ("15 juil.", 7, 15),
            ("30 aout", 8, 30),
            ("30 août", 8, 30),
            ("26 oct. 2026", 10, 26),
            ("mar. 8 sept.", 9, 8),
            // The accent as a mark of its own, as some files store it.
            ("2 de\u{301}cembre", 12, 2),
        ] {
            let dates = find_dates(text, None);
            assert_eq!(dates.len(), 1, "{text}: {dates:?}");
            let start = dates[0].start;
            assert_eq!((start.month, start.day), (month, day), "{text}");
            assert_eq!(dates[0].form, DateForm::MonthName, "{text}");
        }
        let full = &find_dates("mardi 8 sept. 2026", None)[0];
        assert_eq!(full.start.year, Some(2026));
        assert_eq!(full.start.weekday, Some(Weekday::Tue));
        assert_eq!(
            found("du 8 septembre au 4 décembre", None),
            [((9, 8), Some((12, 4)))]
        );
        // English text about the planet, and French words that only start like a month.
        for text in ["Lecture 4 Mars rovers", "les 4 maisons", "6 octets"] {
            assert!(find_dates(text, None).is_empty(), "{text}");
        }
    }

    const GERMAN_MATERIAL: &str =
        "Erste Sitzung am Montag, letzte Sitzung im Februar. Die Vorlesung ist im Raum 5.";

    /// German forms where nothing but the date or its own line shows the language.
    #[test]
    fn german_dates_have_a_dot_after_the_day() {
        for (text, month, day) in [
            ("Die Vorlesung beginnt am 14. Oktober 2026.", 10, 14),
            ("Mittwoch, den 14. Oktober", 10, 14),
            ("Mi, 14. Okt.", 10, 14),
            ("am Donnerstag, dem 4. Februar 2027", 2, 4),
            ("1. Dezember", 12, 1),
            ("3. März", 3, 3),
            ("3. Ma\u{308}rz", 3, 3),
            ("3. Mrz.", 3, 3),
            ("3. Maerz", 3, 3),
            ("9. Juni", 6, 9),
            ("am 14. November", 11, 14),
            ("Mi 14. November", 11, 14),
            ("14. November 20–22 Uhr", 11, 14),
            ("Beginn am 2. September 8 Uhr", 9, 2),
            ("2. September 10–12 Uhr: Karten", 9, 2),
            ("Do, 4.2.2027", 2, 4),
            ("Mo. 02.11.", 11, 2),
            ("Mi 14.10.", 10, 14),
            ("1 | 14.10. 10-12 Uhr | Karten", 10, 14),
            ("Die Klausur ist am 2.2.2027 um 10 Uhr", 2, 2),
            ("am 14.10.26", 10, 14),
            ("Abgabe bis zum 30. November 2026", 11, 30),
        ] {
            assert_eq!(found(text, None), [((month, day), None)], "{text}");
        }
        for (text, from, to) in [
            ("26.–30. Oktober 2026", (10, 26), (10, 30)),
            ("26. – 30. Oktober", (10, 26), (10, 30)),
            ("vom 26. bis zum 30. Oktober", (10, 26), (10, 30)),
            ("vom 21. Dezember bis 8. Januar", (12, 21), (1, 8)),
            ("zwischen dem 26. und dem 30. Oktober", (10, 26), (10, 30)),
            ("zwischen dem 26.10. und dem 30.10.", (10, 26), (10, 30)),
            ("vom 21.12.2026 bis 8.1.2027", (12, 21), (1, 8)),
            ("Mo, 26.10. bis Fr, 30.10.", (10, 26), (10, 30)),
            ("Vom 26.10. bis 30.10. frei", (10, 26), (10, 30)),
            ("vom 26. bis 30.10.2026", (10, 26), (10, 30)),
            ("vom 26.–30.10.", (10, 26), (10, 30)),
            ("am 13./14. November", (11, 13), (11, 14)),
            ("am 13./14.10.", (10, 13), (10, 14)),
        ] {
            assert_eq!(found(text, None), [(from, Some(to))], "{text}");
        }
        // Not the number of a session or a row. An hour is no end, and nothing says what it is.
        for (text, order, expected) in [
            ("Sitzung 10 – 14. Oktober", None, vec![(10, 14)]),
            ("Thema 3 – 14. Oktober", None, vec![(10, 14)]),
            (
                "3. – 14. Oktober: Karten",
                Some(NumericOrder::German),
                vec![],
            ),
            ("am 14. Oktober – 16 Uhr", None, vec![]),
            ("October 14 bis 16", None, vec![(10, 14)]),
        ] {
            let expected: Vec<_> = expected.into_iter().map(|day| (day, None)).collect();
            assert_eq!(found(text, order), expected, "{text}");
        }
        let full = &find_dates("Mi, 14.10.2026", None)[0].start;
        assert_eq!((full.year, full.weekday), (Some(2026), Some(Weekday::Wed)));
        let range = &find_dates("vom 21.12.–8.1.2027", None)[0];
        assert_eq!(range.start.year, Some(2026));
        assert_eq!(range.end.unwrap().year, Some(2027));
    }

    /// Nothing in these shows German: they are read in a German material only.
    #[test]
    fn german_dates_without_a_sign_need_a_german_material() {
        assert_eq!(numeric_order(GERMAN_MATERIAL), Some(NumericOrder::German));
        for (text, from, to) in [
            ("14.10.2026", (10, 14), None),
            ("14.10.26", (10, 14), None),
            ("10.11.2026", (11, 10), None),
            ("3 | 28.10. | Quellen", (10, 28), None),
            ("28.10.  Quellen", (10, 28), None),
            ("3 | 04.11. 10–12 | Karten", (11, 4), None),
            ("14. November: Karten", (11, 14), None),
            ("26.–30.10.2026", (10, 26), Some((10, 30))),
            ("3 | 26.–30.10. | Quellen", (10, 26), Some((10, 30))),
            ("26.10.–30.10.2026", (10, 26), Some((10, 30))),
            ("26.–30. November", (11, 26), Some((11, 30))),
            ("2. Woche: 12.10.–16.10.", (10, 12), Some((10, 16))),
            ("Do, 4.2.", (2, 4), None),
            ("Do. 4.2.", (2, 4), None),
            ("DO 4.2.", (2, 4), None),
            ("9.9. (Woche 1): Karten", (9, 9), None),
            ("- 09.09., Woche 1: Karten", (9, 9), None),
        ] {
            assert_eq!(found(text, None), [], "{text}");
            let order = Some(NumericOrder::German);
            assert_eq!(found(text, order), [(from, to)], "{text}");
        }
        // The line may be German enough by itself.
        let line = "Herbstferien 26.–30.10.2026, keine Sitzung und keine Vorlesung";
        assert_eq!(found(line, None), [((10, 26), Some((10, 30)))]);
    }

    #[test]
    fn a_list_of_german_dates_has_each_of_them() {
        for (text, expected) in [
            ("am 3. und 10. November", vec![(11, 3), (11, 10)]),
            ("am 3. und am 10. November", vec![(11, 3), (11, 10)]),
            (
                "am 3., 10. und 17. November",
                vec![(11, 3), (11, 10), (11, 17)],
            ),
            ("am 13. und 20.10.2026", vec![(10, 13), (10, 20)]),
            ("am 3.11. und 10.11.", vec![(11, 3), (11, 10)]),
            ("3.11. und am 10.11.", vec![(11, 3), (11, 10)]),
            // Not days of one month in their order: whose they are isn't clear.
            ("am 30. und 2. November", vec![]),
            (
                "am 3.11., 10.11. und 17.11.",
                vec![(11, 3), (11, 10), (11, 17)],
            ),
            // Not the number of a chapter: then the date isn't read either.
            ("Kapitel 3. und 10. Oktober", vec![]),
            ("Blatt 2. und 9.11.2026", vec![]),
        ] {
            let expected: Vec<_> = expected.into_iter().map(|day| (day, None)).collect();
            for order in [None, Some(NumericOrder::German)] {
                // (Nothing but the numbers in the last: no date at all without German around.)
                assert_eq!(found(text, order), expected, "{text} {order:?}");
            }
        }
        let year = find_dates("am 13. und 20.10.2026", None)[0].start.year;
        assert_eq!(year, Some(2026));
    }

    /// An hour after a dotted date is no year, and no day of a month that comes next.
    #[test]
    fn the_hour_after_a_german_date_is_no_year() {
        for (text, month, day) in [
            ("Mi, 14.10. 10–12 Uhr", 10, 14),
            ("Erste Sitzung: Mi, 14.10. 10:15 Uhr", 10, 14),
            ("1 | 14.10. 10-12 Uhr | Karten", 10, 14),
            ("am 14.10. 16 Uhr", 10, 14),
            ("am 14.10. 20–22 Uhr", 10, 14),
            ("am 14. November 20–22 Uhr", 11, 14),
        ] {
            let dates = find_dates(text, Some(NumericOrder::German));
            let days: Vec<_> = dates
                .iter()
                .map(|date| (date.start.year, date.start.month, date.start.day))
                .collect();
            assert_eq!(days, [(None, month, day)], "{text}");
        }
        // Nothing says what "10–12" is here.
        for order in [None, Some(NumericOrder::German)] {
            let text = "Beginn: 14. November 10–12, Raum 5";
            assert_eq!(found(text, order), [], "{order:?}");
        }
    }

    /// Sections, exercises, versions, times, marks, computers, and items of a list.
    #[test]
    fn numbers_with_dots_are_no_german_dates() {
        for text in [
            "see section 3.10.",
            "Kapitel 2.4. bis heute",
            "Kapitel 2.1. bis zum 2.4.",
            "Lesen Sie Kapitel 2.1. bis 2.4.",
            "Aufgaben 2.1. bis 2.4.",
            "§ 3.4. und § 3.5.",
            "siehe 3.10.",
            "version 1.10.3",
            "Version 3.1.26",
            "10.15 Uhr",
            "Note 2.3.",
            "192.10.12.2026",
            "14.10.10–12 Uhr",
            "14.10.20–22 Uhr",
            // The end of a range whose start can't be read, and no date by itself.
            "Ferien 3-14.10.2026",
            "1.10.15",
            "01.10.15",
            "am 14.10.123",
            "Karten 04.11.",
            "04.11. Karten",
            "9. Marsch",
            "1. 2. 3.",
        ] {
            for order in [
                None,
                Some(NumericOrder::DayFirst),
                Some(NumericOrder::German),
            ] {
                assert_eq!(found(text, order), [], "{text} {order:?}");
            }
        }
        // "do" and "so" are words before an exercise, not Thursday and Sunday, and say nothing
        // about the order of "9/8" either.
        for text in ["For next class, do 2.10.", "Do 3.4.", "so 3.4. is next"] {
            assert_eq!(found(text, None), [], "{text}");
            for dates in ["9/8, 9/15, 9/22, 10/6, 12/8", "9/22, 9/29"] {
                let material = format!("{dates}\n{text}");
                assert_ne!(numeric_order(&material), Some(NumericOrder::DayFirst));
                assert_eq!(numeric_order(&material), numeric_order(dates), "{material}");
                let days = found(&material, numeric_order(&material));
                assert_eq!(days, found(dates, numeric_order(dates)), "{material}");
            }
        }
        // In a German text they are.
        let line = "Do 22.10. und Fr 23.10.: keine Sitzung, keine Vorlesung";
        let days = find_dates(line, None);
        let days: Vec<_> = days.iter().map(|date| date.start.weekday).collect();
        assert_eq!(days, [Some(Weekday::Thu), Some(Weekday::Fri)]);
        // A date in slashes before it is one of its own.
        let days = find_dates("Klausuren: 26/10/2026, 2.11.2026", GERMAN);
        let days: Vec<_> = days.iter().map(|d| (d.start.day, d.start.month)).collect();
        assert_eq!(days, [(26, 10), (2, 11)]);
        // One date in dots says nothing about slashes.
        let material = "First class: Mi, 14.10.2026 or 9/8";
        assert_eq!(numeric_order(material), None);
    }

    /// "Do 10.09." in a course taught in English: its other days show what "Do" is.
    #[test]
    fn german_weekdays_in_another_language() {
        let days = |text: &str| -> Vec<(u32, u32)> {
            let found = find_dates(text, numeric_order(text)).into_iter();
            found.map(|on| (on.start.month, on.start.day)).collect()
        };
        for written in [
            ["Di 08.09.", "Do 10.09.", "Di 15.09.", "Do 17.09."],
            ["Di, 8.9.", "Do 10.9.", "Di 15.9.", "Do 17.9."],
            ["DI 08.09.", "DO 10.09.", "DI 15.09.", "DO 17.09."],
            [
                "Di 8. Sept.",
                "Do 10. Sept.",
                "Di 15. Sept.",
                "Do 17. Sept.",
            ],
            [
                "Di 08.09.2026",
                "Do 10.09.26",
                "Di 15.09.",
                "Do 17.09. 10-12",
            ],
        ] {
            let rows = ["Maps of the world", "Roads", "Rivers and the sea", "Towns"];
            let text = std::iter::zip(written, rows).map(|(on, topic)| format!("{on} {topic}\n"));
            let text = format!(
                "The class meets twice a week.\n{}",
                text.collect::<String>()
            );
            assert_eq!(days(&text), [(9, 8), (9, 10), (9, 15), (9, 17)], "{text}");
        }
        // The winter term goes on in the next year.
        let text = "Mo 07.12., So 13.12., Mo 14.12., Mo 11.01. and So 17.01.";
        assert_eq!(days(text), [(12, 7), (12, 13), (12, 14), (1, 11), (1, 17)]);
        // A spring with a 29th of February.
        let text = "Do 24.02., Mo 28.02., Do 02.03., Mo 06.03. and Do 09.03.";
        assert_eq!(days(text), [(2, 24), (2, 28), (3, 2), (3, 6), (3, 9)]);
        // Exercises and sections have no such order, and three days may be chance.
        let three = "Do 10.09., Do 17.09. and Do 24.09.";
        for text in [
            "Do 10.11.\nDo 10.12.\nDo 11.10.\nDo 11.11.\nDo 12.10.",
            "SA 14.10. Sentences\nSA 14.11. Words\nSA 14.12. Signs",
            three,
            &format!("{three} {three}"),
            &format!("{three}, Do 01.10., Do 3.4., Do 3.5. and Do 3.6."),
            "do 10.09., do 17.09., do 24.09. and do 01.10.",
        ] {
            assert_eq!(numeric_order(text), None, "{text}");
            assert_eq!(days(text), [], "{text}");
        }
        // However many they are.
        for (name, count) in [("Do", 10), ("Do", 20), ("Do", 60), ("So", 20), ("SA", 20)] {
            let exercises = (0..count).map(|at| (at / 6 + 1, at % 6 + 1));
            let exercises =
                exercises.map(|(chapter, number)| format!("{name} {chapter}.{number}."));
            let text = exercises.collect::<Vec<_>>().join("\n");
            assert_eq!(numeric_order(&text), None, "{text}");
            assert_eq!(days(&text), [], "{text}");
        }
    }

    /// German weekdays make no other number of an English text a date.
    #[test]
    fn german_weekdays_make_no_text_german() {
        let schedule = "Di 08.09. Maps\nDo 10.09. Roads\nDi 15.09. Rivers\nDo 17.09. Towns";
        for (more, order) in [
            ("", NumericOrder::GermanDays),
            ("Fri 9/25", NumericOrder::GermanDaysMonthFirst),
            ("Fri 25/9", NumericOrder::GermanDaysDayFirst),
        ] {
            assert_eq!(numeric_order(&format!("{schedule}\n{more}")), Some(order));
            for text in [
                "Lecture 2. September 8 is the day after the holiday.",
                "Problems 1.2.\u{2013}2.1. in the book",
                "See 3.10. and 3.11.",
            ] {
                let dates = |order| find_dates(text, order);
                let plain = match order {
                    NumericOrder::GermanDays => None,
                    NumericOrder::GermanDaysMonthFirst => Some(NumericOrder::MonthFirst),
                    _ => Some(NumericOrder::DayFirst),
                };
                assert_eq!(dates(Some(order)), dates(plain), "{text}");
            }
        }
    }

    const GERMAN: Option<NumericOrder> = Some(NumericOrder::German);

    /// Two digits after the month are the year where a range goes on from them, not hours.
    #[test]
    fn german_ranges_with_years_of_two_digits_are_whole() {
        let october = [(
            NaiveDate::from_ymd_opt(2026, 10, 26),
            NaiveDate::from_ymd_opt(2026, 10, 30),
        )];
        let full = |date: PartialDate| NaiveDate::from_ymd_opt(date.year?, date.month, date.day);
        for text in [
            "Herbstferien 26.10.26–30.10.26",
            "26.10.26 bis 30.10.26",
            "vom 26.10.26 bis 30.10.26",
            "26.10.26 – 30.10.26",
            "26.10.26-30.10.26",
            "26.10.2026-30.10.2026",
            "26.10.2026–30.10.2026",
            "26.10.26 bis einschließlich 30. Oktober 2026",
            "Mo, 26.10.26 – Fr, 30.10.26",
        ] {
            let dates = find_dates(text, GERMAN);
            let dates: Vec<_> = dates
                .iter()
                .map(|date| (full(date.start), date.end.and_then(full)))
                .collect();
            assert_eq!(dates, october, "{text}");
        }
        for (text, from, to) in [
            ("Weihnachtsferien 21.12.26–03.01.27", (12, 21), (1, 3)),
            ("21.12.26–3.1.27", (12, 21), (1, 3)),
            ("Vorlesungszeit: 12.10.26 – 05.02.27", (10, 12), (2, 5)),
            ("12.10.20–16.10.20", (10, 12), (10, 16)),
            ("Winter break: 21.12.2026-01.01.2027", (12, 21), (1, 1)),
        ] {
            assert_eq!(found(text, GERMAN), [(from, Some(to))], "{text}");
        }
        // No hour is above 24.
        let pages = find_dates("Abgabe 14.10.26–28 Seiten", GERMAN);
        assert_eq!(pages[0].start.year, Some(2026));
        // One end is no date: the other isn't read alone.
        for text in [
            "26.10.26–30.13.26",
            "26.10.2026-30.13.2026",
            "32.10.26 bis 30.10.26",
            "14.10.20–22 Uhr",
            "14.10.10–12 Uhr",
        ] {
            assert_eq!(found(text, GERMAN), [], "{text}");
        }
    }

    /// A range or a list that can't be read whole is unread, never its last day alone.
    #[test]
    fn a_german_range_is_whole_or_unread() {
        for (text, from, to) in [
            ("Ferien: 21–31.12.2026", (12, 21), (12, 31)),
            ("Ferien: 23–30. Oktober", (10, 23), (10, 30)),
            ("Ferien: 21 bis 31. Dezember", (12, 21), (12, 31)),
            ("vom 26. bis einschließlich 30.10.2026", (10, 26), (10, 30)),
            ("vom 26. bis einschl. 30.10.", (10, 26), (10, 30)),
            ("vom 26. bis inkl. 30. Oktober 2026", (10, 26), (10, 30)),
            ("26.10. bis einschl. 30.10.2026", (10, 26), (10, 30)),
            ("26. + 27. Oktober", (10, 26), (10, 27)),
            ("Herbstferien 26 – 30.10.2026", (10, 26), (10, 30)),
            ("Herbstferien 26 – 30. Oktober", (10, 26), (10, 30)),
        ] {
            let dates = found(text, GERMAN);
            let days: Vec<_> = match dates[..] {
                [(first, Some(last))] => vec![first, last],
                _ => dates.iter().map(|(day, _)| *day).collect(),
            };
            assert_eq!(days, [from, to], "{text}: {dates:?}");
        }
        for text in [
            "No class: 16. + 23. November",
            "No class: 16. und 23.11.2026",
        ] {
            let days = [((11, 16), None), ((11, 23), None)];
            assert_eq!(found(text, GERMAN), days, "{text}");
        }
        assert_eq!(
            found(
                "von Montag, dem 26., bis Freitag, den 30. Oktober 2026",
                GERMAN
            ),
            [((10, 26), Some((10, 30)))]
        );
        for text in [
            "Ferien: 26.10–30.10.2026",
            "21.12–31.12.2026",
            "Ferien: 30–2. November",
            "Ferien: 30 bis 2. November",
            // A row's number, or the first day.
            "3–14. Oktober: Karten",
        ] {
            assert_eq!(found(text, GERMAN), [], "{text}");
        }
        // A number of something else before the day, or of the row.
        for text in [
            "Sitzung 10 – 14. Oktober",
            "Thema 3 – 14. Oktober",
            "Karten 3 – 14. Oktober",
            "Raum 5–14. Oktober",
            "3 – 14.10.2026",
            "Raum 5, 14.10.2026",
            "Version 3, 14.10.2026",
            "Lektion 10 – 14.10.2026",
            "Lektion 10 – 14. Oktober",
            "Einheit 8 – 14.10.2026: Daten",
            "Gruppe 10 – 14.10.2026",
            "Block 10 – 14.10.2026",
            "Übung 10 – 14.10.2026",
            "Stunde 10 – 14.10.2026",
            "Hörsaal 10 – 14.10.2026",
            "Seminartermin 10 – 14.10.2026",
        ] {
            assert_eq!(found(text, GERMAN), [((10, 14), None)], "{text}");
        }
        assert_eq!(found("KW 2 – 8.1.2027", GERMAN), [((1, 8), None)]);
    }

    /// A room, hours or a section before a date are no open first day of a list, nor is a section
    /// after it a last day.
    #[test]
    fn a_number_with_a_dot_beside_a_german_date_leaves_it_whole() {
        let on = |text: &str| -> Vec<(u32, u32)> {
            let dates = find_dates(text, Some(NumericOrder::German));
            assert!(dates.iter().all(|date| date.end.is_none()), "{text}");
            let starts = dates.iter().map(|date| date.start);
            starts.map(|start| (start.month, start.day)).collect()
        };
        for (text, days) in [
            ("Letzte Sitzung: Raum 2.12, 27.01.2027", vec![(1, 27)]),
            ("Last session: 10.15–11.45, 3.2.2027", vec![(2, 3)]),
            ("Kap. 2.1, 14.10.2026", vec![(10, 14)]),
            ("Hörsaal 1.01, Mi 14.10.", vec![(10, 14)]),
            ("Version 1.2, 14.10.2026", vec![(10, 14)]),
            ("Raum 2.12 – 14.10.2026", vec![(10, 14)]),
            ("Hörsaal 1.01 – 14.10.2026", vec![(10, 14)]),
            ("HS 1.01 – 14.10.2026", vec![(10, 14)]),
            ("Thema 2.1 – 14.10.2026", vec![(10, 14)]),
            ("Raum 2.12 / 14.10.2026", vec![(10, 14)]),
            ("Raum 2.120, 14.10.2026", vec![(10, 14)]),
            // No such day, and no such month.
            ("Datei 45.10 – 14.10.2026", vec![(10, 14)]),
            ("Datei 2.13 – 14.10.2026", vec![(10, 14)]),
            ("Klausur 10.15–11.45, 17.2.2027", vec![(2, 17)]),
            (
                "Letzte Sitzung im Hörsaal 1.01, 27. Januar 2027",
                vec![(1, 27)],
            ),
            (
                "Sa 14.11.2026, 9.15–16.45, So 15.11.2026, 9.15–13.00",
                vec![(11, 14), (11, 15)],
            ),
            (
                "Termine in Raum 2.12, 14.10., 21.10., 28.10.2026",
                vec![(10, 14), (10, 21), (10, 28)],
            ),
            ("14.10.2026 – 1.3.1 Karten", vec![(10, 14)]),
            ("14.10. – 1.2.3 Karten", vec![(10, 14)]),
            ("14.10.2026 – 3.10.1 Python", vec![(10, 14)]),
            ("Mi, 14.10.2026 – 2.1.1 Karten", vec![(10, 14)]),
            ("14.10.2026 – 1.1.1–1.1.4 Karten", vec![(10, 14)]),
            ("14.10.2026 – 1.3.10 Karten", vec![(10, 14)]),
        ] {
            assert_eq!(on(text), days, "{text}");
        }
        for text in [
            "Ferien: 26.10–30.13.2026",
            "Ferien 32.10.26 bis 30.10.2026",
            "am 16. + 30.2., 17.11.",
            "Ferien: 26.10.2026–30.13.26",
            "Ferien: 26.10.2026 – 30.13.2026",
            "Ferien: 26.10.2026 – 30.13.",
            "Ferien: 26.10.2026 – 31.11.",
        ] {
            let days = on(text);
            assert!(
                !days.contains(&(10, 26)) && !days.contains(&(10, 30)),
                "{text}"
            );
        }
        for text in ["Ferien 26.10 – 30.10.2026", "Ferien 26.10 bis 30.10.2026"] {
            let dates = find_dates(text, Some(NumericOrder::German));
            let alone = dates.iter().any(|date| date.end.is_none());
            assert!(!alone, "{text}: {dates:?}");
        }
    }

    /// "2.1.–2.4." are sections wherever they stand; a date among them says so itself.
    #[test]
    fn ranges_of_sections_are_no_dates() {
        for text in [
            "Siehe 2.1.–2.4.",
            "Lektion 1.1.–1.4.",
            "Folien 2.1.–2.4.",
            "Punkte 2.1. bis 2.4.",
            "Paragraphen 2.1.–3.4.",
            "51 | Regression | 3.1.–3.4.",
            "Das Kapital und der Markt, 2.1.–2.4.",
            "1 | Das Haus und der Garten | 1.1.–1.4.",
            "Noten ab 1.3. werden aufgehoben",
            "Python ab 3.10. nötig",
            "Aufgabe 3.10. (Woche 5)",
            "3.10. (siehe Woche 5)",
        ] {
            for order in [None, GERMAN] {
                assert_eq!(found(text, order), [], "{text} {order:?}");
            }
        }
        for (text, from, to) in [
            ("vom 1.10.–1.12.", (10, 1), (12, 1)),
            ("zwischen dem 1.10. und dem 1.12.", (10, 1), (12, 1)),
            ("1.10.–1.12.2026", (10, 1), (12, 1)),
            ("Do, 1.10. – Di, 1.12.", (10, 1), (12, 1)),
            ("1.10.–2.12.", (10, 1), (12, 2)),
        ] {
            assert_eq!(found(text, GERMAN), [(from, Some(to))], "{text}");
        }
        assert_eq!(found("ab 14.10. im Raum 5", GERMAN), [((10, 14), None)]);
        assert_eq!(found("ab 1.10.2026", GERMAN), [((10, 1), None)]);
    }

    /// Outside a German text two letters before a number are mostly something else.
    #[test]
    fn codes_and_names_are_no_german_dates() {
        for text in [
            "Complete SA 1.2. before class.",
            "SA 2.1. Sentences",
            "FR 2.3. is a free response question.",
            "See FR 2.1. for the rule",
            "Solution: So, 3.4. is right.",
            "Read Di 3.4. before class.",
            "Read Fr. 3.4. in the reader.",
            "MI 4.5. shows it",
            "First class: SA 9.1. and course policies.",
            "SA 14.10. Sentences",
            "1. Juli Zeh",
            "2. Juni Tanizaki",
            "1. Dez Bryant is the TA",
        ] {
            assert_eq!(found(text, None), [], "{text}");
        }
        assert_eq!(
            found("Things To Do. 3. Nov 5 quiz", None),
            [((11, 5), None)]
        );
        for (text, day, weekday) in [
            ("Mi 14.10. Einführung", (10, 14), Some(Weekday::Wed)),
            ("Mi 14.1. Karten", (1, 14), Some(Weekday::Wed)),
            ("Mo. 02.11.", (11, 2), Some(Weekday::Mon)),
            ("Di, 3.11.2026", (11, 3), Some(Weekday::Tue)),
            ("Do, 5.11., 10:15", (11, 5), Some(Weekday::Thu)),
            ("Fr 6.11. 14 Uhr", (11, 6), Some(Weekday::Fri)),
            ("8. Juli 2027 Klausur", (7, 8), None),
            ("am 8. Juli Klausur", (7, 8), None),
            ("8. Juli: Klausur", (7, 8), None),
        ] {
            let dates = find_dates(text, None);
            let starts: Vec<_> = dates.iter().map(|date| date.start).collect();
            assert_eq!(starts.len(), 1, "{text}: {dates:?}");
            let read = ((starts[0].month, starts[0].day), starts[0].weekday);
            assert_eq!(read, (day, weekday), "{text}");
        }
        assert_eq!(found("8. Juli Klausur", GERMAN), [((7, 8), None)]);
        assert_eq!(found("SA 2.1. Klausur", GERMAN), [((1, 2), None)]);
    }

    /// Two weekdays before a date: nothing says which day is whose.
    #[test]
    fn two_weekdays_before_a_date_give_none() {
        for (text, from, to) in [
            ("Mo–Fr, 16.11.–20.11.2026", (11, 16), (11, 20)),
            ("Mo–Fr, 16.–20.11.2026", (11, 16), (11, 20)),
            (
                "Montag bis Freitag, 26. bis 30. Oktober",
                (10, 26),
                (10, 30),
            ),
            ("Monday to Friday, 26 to 30 October", (10, 26), (10, 30)),
            ("Mon–Fri, 26–30 October", (10, 26), (10, 30)),
            ("Mon-Fri 26-30 October", (10, 26), (10, 30)),
        ] {
            let dates = find_dates(text, GERMAN);
            assert_eq!(found(text, GERMAN), [(from, Some(to))], "{text}");
            assert_eq!(dates[0].start.weekday, None, "{text}");
        }
        for (text, first, second) in [
            ("Sa/So, 14.11./15.11.", (11, 14), (11, 15)),
            ("Mo und Di, 16.11. und 17.11.2026", (11, 16), (11, 17)),
        ] {
            let dates = find_dates(text, GERMAN);
            let days: Vec<_> = dates
                .iter()
                .flat_map(|date| [Some(date.start), date.end])
                .flatten()
                .map(|day| ((day.month, day.day), day.weekday))
                .collect();
            assert_eq!(days, [(first, None), (second, None)], "{text}");
        }
        let both = &find_dates("Mo, 16.11. – Fr, 20.11.2026", None)[0];
        assert_eq!(both.start.weekday, Some(Weekday::Mon));
        assert_eq!(both.end.unwrap().weekday, Some(Weekday::Fri));
    }

    /// "On 14 November 30 minutes of quiz" is of no year.
    #[test]
    fn a_number_that_counts_something_is_no_year() {
        for text in [
            "On 14 November 30 minutes of quiz",
            "On 14 November 25 students present",
            "Am 14. November 30 Minuten Kurztest",
            "Am 14. November 25 Plätze frei",
            "On 14 November 30-minute quiz",
            "Am 14. November 25 Teilnehmerinnen",
            "Am 14. November 20 Prozent",
        ] {
            let dates = find_dates(text, GERMAN);
            assert_eq!(found(text, GERMAN), [((11, 14), None)], "{text}");
            assert_eq!(dates[0].start.year, None, "{text}");
        }
        for text in [
            "am 14. November 26",
            "am 14. November 26 beginnt die Vorlesung",
            "on 14 Nov 26",
        ] {
            assert_eq!(find_dates(text, GERMAN)[0].start.year, Some(2026), "{text}");
        }
        // Pages, problems and weeks that have numbers of their own count no years.
        for text in [
            "Tue 8 Sep 26 pp. 20–35",
            "Tue 8-Sep-26 Pages 3-20",
            "Week 1: 8 Sep 26 pp. 3–12",
            "Tue 8 Sep 26 Week 1",
            "Tue 8 Sep 26\tWeek 1",
            "Tue 8 Sep 26\nWeek 1",
            "Tue 8 Sep 26 Problems 3–5",
            "Tue 8 Sep 26\tProblems",
            "8 Sep 2026\nPages 3–5",
        ] {
            let start = find_dates(text, None)[0].start;
            assert_eq!((start.year, start.day), (Some(2026), 8), "{text}");
        }
        let range = &find_dates("Mon 7 Sep 26 – Fri 11 Sep 26 Week 1", None)[0];
        assert_eq!(range.end.and_then(|end| end.year), Some(2026));
        let due = &find_dates("Abgabe: 14. Oktober 2026\nAufgaben 1–3", GERMAN)[0];
        assert_eq!(due.start.year, Some(2026));
    }

    /// Whether a text is German and what order its slash dates have are two questions.
    #[test]
    fn a_german_text_keeps_the_order_of_its_slash_dates() {
        let rows = "1 | 9/8 | Der Sandmann und das Unheimliche\n2 | 9/15 | Die Stadt und der Wald\n\
                    3 | 9/22 | Das Haus und der Garten\n4 | 10/6 | Der Prozess";
        assert_eq!(numeric_order(rows), Some(NumericOrder::GermanMonthFirst));
        let days = [
            ((9, 8), None),
            ((9, 15), None),
            ((9, 22), None),
            ((10, 6), None),
        ];
        assert_eq!(found(rows, numeric_order(rows)), days);
        let line = "Fall break: 10/12–10/13";
        let order = Some(NumericOrder::GermanMonthFirst);
        assert_eq!(found(line, order), [((10, 12), Some((10, 13)))]);

        let german =
            "Termine im Seminar: 8/9, 15/9, 22/9, 6/10. Keine Vorlesung 12/10/2026–16/10/2026.";
        assert_eq!(numeric_order(german), Some(NumericOrder::GermanDayFirst));
        let last = found(german, numeric_order(german)).pop();
        assert_eq!(last, Some(((10, 12), Some((10, 16)))));
        assert_eq!(found(german, numeric_order(german)).len(), 5);

        // Dotted dates say nothing about "9/8", and the German ones are read as before.
        assert_eq!(numeric_order(GERMAN_MATERIAL), GERMAN);
        let dotted = format!("{GERMAN_MATERIAL} Termine: 14.10., 21.10., 28.10.");
        assert_eq!(numeric_order(&dotted), GERMAN);
        for order in [NumericOrder::GermanMonthFirst, NumericOrder::GermanDayFirst] {
            assert_eq!(
                found("3 | 28.10. | Quellen", Some(order)),
                [((10, 28), None)]
            );
        }
    }

    /// Languages beside German share many of its short words, and titles are no text.
    #[test]
    fn a_few_german_words_make_no_text_german() {
        for (text, order) in [
            (
                "开课：9/8。\n第1周 9/15 Die Stadt und der Wald 阅读\n第2周 9/22 Das Haus und der Garten 阅读",
                Some(NumericOrder::MonthFirst),
            ),
            (
                "开课：9/8。最后一次课：12/4。停课：10/12 - 10/16\n第1周 9/8 复习\n第2周 9/21 Der Prozess 阅读\n第3周 9/28 Das Urteil 阅读",
                Some(NumericOrder::MonthFirst),
            ),
            (
                "Programa da disciplina. O início das aulas será em 8/9 e o fim das aulas em 11/12. Semana das provas: 23/11 a 27/11. As notas das provas saem em 2/12.",
                Some(NumericOrder::DayFirst),
            ),
            (
                "Kursusplan. Kapitel 1 den 3/9, kapitel 2 den 10/9, kapitel 3 den 17/9, kapitel 4 den 24/9. Der er ingen undervisning 12/10-16/10. Termin 1 slutter med en prøve.",
                Some(NumericOrder::DayFirst),
            ),
            (
                "Schema för kursen. Läs kapitel 1 till 3/9, kapitel 2 till 10/9 och kapitel 3 till 17/9. Termin 1 slutar 15/1.",
                Some(NumericOrder::DayFirst),
            ),
            (
                "Het college begint op 8/9. Lees hoofdstuk 1 als voorbereiding, en werk met het boek. Toets als ingang op 22/9 en 29/9.",
                Some(NumericOrder::DayFirst),
            ),
        ] {
            assert_eq!(numeric_order(text), order, "{text}");
        }
        for text in [
            "Der Kurs beginnt im Oktober und endet im Februar.",
            "Klausur am Ende der Vorlesungszeit",
            "Erste Sitzung: Einführung. Letzte Sitzung: Klausur.",
            // A bare table, whose other German words its neighbours have too.
            "DEMO101 Seminarplan, Wintersemester 2026/27\nWeek | Termin | Thema\n\
             1 | 14.10.2026 | Kapitel 1\n2 | 21.10.2026 | Kapitel 2",
        ] {
            assert_eq!(numeric_order(text), GERMAN, "{text}");
        }
        for plan in [
            "Seminarplan",
            "Vorlesungsplan",
            "Semesterplan",
            "Vorlesungszeit",
            "Modulhandbuch",
            "Seminartermine",
            "Vorlesungstermine",
        ] {
            let text = format!("{plan}, Wintersemester 2026/27");
            assert_eq!(numeric_order(&text), GERMAN, "{text}");
        }
        assert_eq!(numeric_order("Kapitel 1, Wintersemester 2026/27"), None);
    }

    /// The number before a month and its day: a German day only with German around, else as if
    /// there were no German dates at all; in a German text without another sign, neither.
    #[test]
    fn a_number_that_ends_a_sentence_is_no_german_day() {
        for text in [
            "We meet Tuesdays 10-12. September 8 is the first class.",
            "Enrolment is limited to 25. September 8 is the first class.",
            "Read chapters 1 and 2. September 8: Quiz 1.",
            "2. September 8: maps",
            "Lecture 2. September 8",
            "I am 25. September 8 I turn 26.",
            "At 10 am 25. September 8 comes up.",
        ] {
            assert_eq!(found(text, None), [((9, 8), None)], "{text}");
        }
        let unread = "Die Gruppe hat 25. September 8 ist der erste Termin.";
        assert_eq!(found(unread, None), []);
        let day = "Beginn und Ende am 25. September 8 Uhr";
        assert_eq!(found(day, None), [((9, 25), None)]);
        assert_eq!(found("September 8 2. September 15", None).len(), 2);
        // Also in a German material, a range that begins month first ends so.
        let range = "Reading week: October 26–30. November 9 is the last day to drop.";
        let expected = [((10, 26), Some((10, 30))), ((11, 9), None)];
        assert_eq!(found(range, Some(NumericOrder::German)), expected);
        // (Day-first dates are found after the others.)
        let earlier = format!("Quizzes: 8 September; 15 September; 22 September. {range}");
        let found = found(&earlier, Some(NumericOrder::German));
        assert_eq!(found[0], ((9, 8), None));
        assert_eq!(found[3..], expected);
    }

    /// English, French and Chinese sentences keep the readings they had before German dates.
    #[test]
    fn other_languages_read_as_before_german_dates() {
        // (Windows checks the file out with "\r\n".)
        let table = include_str!("testdata/readings.txt").replace("\r\n", "\n");
        let mut sentences = 0;
        for line in table.lines().filter(|line| !line.starts_with('#')) {
            let (text, expected) = line.split_once('\t').expect("a sentence and its dates");
            let day = |date: &PartialDate| {
                let year = date.year.map_or(String::new(), |year| format!("{year}-"));
                let weekday = date.weekday.map_or(String::new(), |day| format!("/{day}"));
                format!("{year}{:02}-{:02}{weekday}", date.month, date.day)
            };
            let dates: Vec<String> = find_dates(text, numeric_order(text))
                .iter()
                .map(|found| {
                    let end = found.end.as_ref();
                    let end = end.map_or(String::new(), |end| format!("..{}", day(end)));
                    format!("{}{end}", day(&found.start))
                })
                .collect();
            assert_eq!(dates.join(", "), expected, "{text}");
            sentences += 1;
        }
        assert!(sentences > 250, "{sentences}");
    }

    #[test]
    fn a_name_broken_at_a_line_end_is_one_word() {
        for text in [
            "The last class is on Decem-\nber 2.",
            "The last class is on Decem- ber 2.",
            "The last class is on Decem-ber 2.",
            "The last class is on Wednes-\n  day, December 2.",
            "le 2 décem-\nbre",
            "am 2. Dezem-\nber",
        ] {
            assert_eq!(found(text, None), [((12, 2), None)], "{text}");
        }
        assert_eq!(normalise("mid-\nterm, Decem-\nber"), "mid-\nterm, December");
        // Normalised text doesn't change again: positions in it stay right.
        assert_eq!(normalise("Janu-ary-a-Octo-ber"), "January-a-October");
        // Not names: left as they are.
        for text in [
            "Mon-Fri",
            "Sat-Sun",
            "up-to-date",
            "Oct 26-Nov 1",
            "May-June",
        ] {
            assert_eq!(normalise(text), text);
        }
    }

    /// Two dates that a range's word joins but that run backwards, and dates in a list: each
    /// is its own, and no reading of one reaches into the next.
    #[test]
    fn dates_that_make_no_range_stay_apart() {
        for (text, dates) in [
            (
                "8 September 2026 to 18th December 2025",
                [(2026, 9, 8), (2025, 12, 18)],
            ),
            (
                "8 September 2026 to the 18th of December 2025",
                [(2026, 9, 8), (2025, 12, 18)],
            ),
            (
                "January 5, 2027 to 9th April 2026",
                [(2027, 1, 5), (2026, 4, 9)],
            ),
            (
                "- 4th May 2026\n- 18th December 2025",
                [(2026, 5, 4), (2025, 12, 18)],
            ),
            (
                "- 4 May 2026\n- 18 December 2026",
                [(2026, 5, 4), (2026, 12, 18)],
            ),
        ] {
            let found: Vec<_> = find_dates(text, None)
                .iter()
                .map(|m| {
                    assert_eq!(m.end, None, "{text}");
                    (m.start.year.unwrap(), m.start.month, m.start.day)
                })
                .collect();
            assert_eq!(found, dates, "{text}");
        }
    }

    /// "Mar" before a day is March, unless the date before it has taken it.
    #[test]
    fn a_list_of_days_ends_where_the_next_date_starts() {
        for (text, expected) in [
            ("Feb 11 and Mar 25", vec![(2, 11), (3, 25)]),
            (
                "Midterms: Feb. 11 and Mar. 25, 2027",
                vec![(2, 11), (3, 25)],
            ),
            (
                "Midterms: Feb 11, Mar 25, in class.",
                vec![(2, 11), (3, 25)],
            ),
            ("Feb 11/Mar 25", vec![(2, 11), (3, 25)]),
            ("Feb 11, Mar 18, Apr 22", vec![(2, 11), (3, 18), (4, 22)]),
            (
                "Quizzes: Jan 28, Feb 11, Mar 25, Apr 8",
                vec![(1, 28), (2, 11), (3, 25), (4, 8)],
            ),
            ("Essay 1: Oct 9 and Mar 12", vec![(10, 9), (3, 12)]),
            ("9月11日 and Mar 25", vec![(9, 11), (3, 25)]),
            ("2 Mar 29 Nov", vec![(3, 2), (11, 29)]),
            ("Mar 23, Mar 25", vec![(3, 23), (3, 25)]),
            ("Quizzes: Mar 23, Mar 25.", vec![(3, 23), (3, 25)]),
            ("Mar 2, Mar 16 and Mar 30", vec![(3, 2), (3, 16), (3, 30)]),
            ("Mar 2 & Mar 23", vec![(3, 2), (3, 23)]),
            ("Mar. 2 and Mar. 23, 2027", vec![(3, 2), (3, 23)]),
            ("Mar 2/Mar 23", vec![(3, 2), (3, 23)]),
        ] {
            let expected: Vec<_> = expected.into_iter().map(|day| (day, None)).collect();
            assert_eq!(found(text, None), expected, "{text}");
        }
        let weekdays = |text| {
            let dates = find_dates(text, None).into_iter();
            dates.map(|date| date.start.weekday).collect::<Vec<_>>()
        };
        assert_eq!(weekdays("2 Mar 29 Nov"), [None, None]);
        assert_eq!(weekdays("Mar 2 & Mar 23"), [None, None]);
        // With French around, it is mardi.
        assert_eq!(weekdays("les mar. 13 et mar. 20 octobre").len(), 2);
        // (These gave a February 13 too, and an April 6.)
        let range = [((2, 11), None), ((3, 13), Some((3, 15)))];
        assert_eq!(found("Feb 11 and Mar 13-15", None), range);
        let next = [((7, 31), Some((4, 1))), ((6, 23), None)];
        assert_eq!(found("31 July - 1 April 2026, 6/23", None), next);
        // A list that stops before the next date stays one.
        let listed = [((2, 11), None), ((2, 25), None), ((3, 18), None)];
        assert_eq!(found("Feb 11 and 25, Mar 18", None), listed);
    }

    /// Any dates side by side, in any form, joined by anything: none reaches into another, and
    /// each is a piece of the text.
    #[test]
    fn dates_in_any_mix_stay_apart() {
        const PIECES: [&str; 64] = [
            "Feb 11",
            "Mar 25",
            "Mar. 25, 2027",
            "September 8",
            "Sept. 8, 2026",
            "Tue, Oct 13",
            "Oct 13 (Tue)",
            "Oct 26–30",
            "Oct 26 - Nov 1",
            "Sep-14",
            "14-Sep-2026",
            "8 September 2026",
            "2 Mar",
            "29 Nov",
            "31 July",
            "1 April 2026",
            "8th of October",
            "the 26th to the 30th of October",
            "13 and 15 October",
            "3 Sept 26",
            "May 4",
            "8 septembre",
            "mardi 13 octobre",
            "mar. 13/10",
            "1er déc.",
            "du 26 au 30 octobre",
            "14. Oktober 2026",
            "Mi, 14.10.",
            "Mar 25.",
            "26.–30.10.2026",
            "26.10.26–30.10.26",
            "am 3., 10. und 17. November",
            "vom 21. Dezember bis 8. Januar",
            "Mo–Fr, 16.11.–20.11.2026",
            "SA 2.1.",
            "25.",
            "12. Nov",
            "3.4.",
            "9月8日",
            "2026年9月8日（周二）",
            "10月26日至30日",
            "9/22",
            "22/9/2026",
            "9/8",
            "Tue 10/6",
            "2026-09-08",
            "2026/09/08",
            "13",
            "15",
            "30",
            "26",
            "2026",
            "15–17",
            "10:30",
            "10 am",
            "14 h",
            "16 Uhr",
            "Week 3",
            "第3周",
            "Mon",
            "mar",
            "Do",
            "Friday",
            "dernière séance",
        ];
        const JOINS: [&str; 24] = [
            " ", ", ", " and ", " et ", " und ", " or ", " & ", "/", " / ", "-", " - ", "–", " – ",
            " to ", " au ", " bis ", "至", "和", "、", ". ", ": ", " | ", "\n", "",
        ];
        const BEFORE: [&str; 6] = ["", "between ", "zwischen ", "Reading week: ", "am ", "1 | "];
        let check = |line: &str| {
            let text = normalise(line);
            for order in [
                None,
                Some(NumericOrder::MonthFirst),
                Some(NumericOrder::DayFirst),
                Some(NumericOrder::German),
            ] {
                let mut from = 0;
                for date in find_dates(line, order) {
                    assert!(date.range.start >= from, "{line:?} {order:?}: {date:?}");
                    let piece = text.get(date.range.clone());
                    let piece = piece.unwrap_or_else(|| panic!("{line:?} {order:?}: {date:?}"));
                    assert!(
                        piece.contains(char::is_numeric),
                        "{line:?} {order:?}: {date:?}"
                    );
                    from = date.range.end;
                }
            }
        };
        // Every two pieces side by side in some way, then three of them, all spread evenly.
        let mut lines = 0;
        for (a, first) in PIECES.iter().enumerate() {
            for (b, second) in PIECES.iter().enumerate() {
                let pair = a * PIECES.len() + b;
                let join = |nth: usize| JOINS[(pair + nth * 7) % JOINS.len()];
                check(&format!("{first}{}{second}", join(0)));
                let third = PIECES[(pair * 11 + 5) % PIECES.len()];
                let before = BEFORE[pair % BEFORE.len()];
                check(&format!(
                    "{before}{first}{}{second}{}{third}",
                    join(1),
                    join(2)
                ));
                lines += 2;
            }
        }
        assert!(lines > 8000, "{lines}");
    }

    #[test]
    fn ranges_point_into_the_normalised_text() {
        let text = "Reading week: Oct 26–30.";
        let mention = &find_dates(text, None)[0];
        assert_eq!(&normalise(text)[mention.range.clone()], "Oct 26–30");
    }

    #[test]
    fn week_tokens_allow_week_zero() {
        assert_eq!(week_number("Week 0: welcome"), Some(0));
        assert_eq!(week_number("wk.12"), Some(12));
        assert_eq!(week_number("第3周 复习"), Some(3));
        assert_eq!(week_number("Woche 3: Karten"), Some(3));
        assert_eq!(week_number("Vorlesungswoche 12"), Some(12));
        // A week of the year.
        assert_eq!(week_number("KW 42"), None);
        assert_eq!(week_number("Weekly quiz"), None);
        assert_eq!(week_number("Week 99"), None);
        // A table row with a bare leading number under a "Week" header.
        assert_eq!(
            leading_week_number("1  Demo basics", Some("Week | Topic")),
            Some(1)
        );
        assert_eq!(
            leading_week_number("0 Orientation", Some("Wk  Topic")),
            Some(0)
        );
        assert_eq!(
            leading_week_number("1  Demo basics", Some("Topic | Reading")),
            None
        );
        assert_eq!(leading_week_number("1  Demo basics", None), None);
        // Markdown rows may start with a bar, and the number may be bold.
        for row in [
            "| 1 | Demo basics |",
            "|1| Demo basics",
            "| **1** | Demo basics |",
        ] {
            assert_eq!(
                leading_week_number(row, Some("| Week | Topic |")),
                Some(1),
                "{row}"
            );
            assert_eq!(leading_week_number(row, Some("| Topic |")), None, "{row}");
        }
        assert_eq!(leading_week_number("Week 4 — Methods", None), Some(4));
    }

    /// CAL-36 (the year part): years follow the course, not the calendar.
    #[test]
    fn year_inference_is_relative_to_the_syllabus() {
        // A Fall syllabus read in October: the first class is this September…
        let first = place_first(partial(9, 8), date(2026, 10, 15));
        assert_eq!(first, Placement::Date(date(2026, 9, 8)));
        // …and the December exams follow it.
        assert_eq!(
            place_after(partial(12, 10), date(2026, 9, 8)),
            Placement::Date(date(2026, 12, 10))
        );
        // A full-year course's "April 9" is in the next year.
        assert_eq!(
            place_after(partial(4, 9), date(2026, 9, 8)),
            Placement::Date(date(2027, 4, 9))
        );
        // A date a few days before the first class stays in its year.
        assert_eq!(
            place_after(partial(9, 3), date(2026, 9, 8)),
            Placement::Date(date(2026, 9, 3))
        );
        // Read in December for a January course.
        assert_eq!(
            place_first(partial(1, 11), date(2026, 12, 1)),
            Placement::Date(date(2027, 1, 11))
        );
        // A range's end after its start.
        assert_eq!(
            place_end(partial(1, 8), date(2026, 12, 22)),
            Placement::Date(date(2027, 1, 8))
        );
    }

    /// CAL-42 (the year part): "Tuesday, September 9" doesn't fit 2026.
    #[test]
    fn last_years_weekday_is_a_mismatch() {
        let tuesday_sept_9 = PartialDate {
            weekday: Some(Weekday::Tue),
            ..partial(9, 9)
        };
        assert_eq!(
            place_first(tuesday_sept_9, date(2026, 9, 1)),
            Placement::WeekdayMismatch
        );
        // The right weekday fits.
        let wednesday = PartialDate {
            weekday: Some(Weekday::Wed),
            ..partial(9, 9)
        };
        assert_eq!(
            place_first(wednesday, date(2026, 9, 1)),
            Placement::Date(date(2026, 9, 9))
        );
        // A written year that disagrees with the weekday.
        let written = PartialDate {
            year: Some(2026),
            ..tuesday_sept_9
        };
        assert_eq!(
            place_first(written, date(2026, 9, 1)),
            Placement::WeekdayMismatch
        );
        // A weekday that fixes a later date's year.
        let friday_april_9 = PartialDate {
            weekday: Some(Weekday::Fri),
            ..partial(4, 9)
        };
        assert_eq!(
            place_after(friday_april_9, date(2026, 9, 8)),
            Placement::Date(date(2027, 4, 9))
        );
        // February 29 exists only in leap years.
        assert_eq!(
            place_first(partial(2, 29), date(2026, 9, 1)),
            Placement::Invalid
        );
        assert_eq!(
            place_first(partial(2, 29), date(2027, 9, 1)),
            Placement::Date(date(2028, 2, 29))
        );
    }

    /// Every day of a year, in every written form, parses back to itself, and with its weekday
    /// it lands in the right year; ranges of every length up to five weeks join.
    #[test]
    fn every_day_in_every_form_round_trips() {
        let mut day = date(2026, 1, 1);
        while day.year() == 2026 {
            let (m, d) = (day.month(), day.day());
            let mut forms = vec![
                day.format("%B %-d").to_string(),
                day.format("%b %-d").to_string(),
                day.format("%A, %B %-d, %Y").to_string(),
                day.format("%a %b %-d").to_string(),
                day.format("%-d %B %Y").to_string(),
                day.format("%Y-%m-%d").to_string(),
                format!("{m}月{d}日"),
                format!("{}年{m}月{d}日", day.year()),
            ];
            // (May has no shorter name that a dot could follow.)
            if m != 5 {
                forms.push(day.format("%b. %-d").to_string());
            }
            if m == 9 {
                forms.push(format!("Sept. {d}"));
            }
            for form in &forms {
                let text = format!("Class — {form} — room 101");
                let dates = find_dates(&text, None);
                assert_eq!(dates.len(), 1, "{form}: {dates:?}");
                let start = dates[0].start;
                assert_eq!((start.month, start.day), (m, d), "{form}");
                // Anchored a month earlier (the resolver's week 1, say).
                let placed = place_first(start, add_days(day, -30));
                assert_eq!(placed, Placement::Date(day), "{form}");
                assert_eq!(
                    place_after(start, add_days(day, -30)),
                    Placement::Date(day),
                    "{form}"
                );
            }
            // Numeric: month first when unambiguous or when the order is known.
            let numeric = format!("{m}/{d}");
            let order = Some(NumericOrder::MonthFirst);
            let parsed = find_dates(&numeric, order);
            assert_eq!(parsed.len(), 1, "{numeric}");
            assert_eq!((parsed[0].start.month, parsed[0].start.day), (m, d));
            let unordered = find_dates(&numeric, None);
            assert_eq!(unordered.is_empty(), d <= 12, "{numeric}");
            let day_first = find_dates(&format!("{d}/{m}"), Some(NumericOrder::DayFirst));
            assert_eq!((day_first[0].start.month, day_first[0].start.day), (m, d));
            // With dots the day comes first, in a German material or beside a German word.
            let dotted = day.format("%d.%m.%Y").to_string();
            let weekday = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"]
                [day.weekday().num_days_from_monday() as usize];
            let month = [
                "Januar",
                "Februar",
                "März",
                "April",
                "Mai",
                "Juni",
                "Juli",
                "August",
                "September",
                "Oktober",
                "November",
                "Dezember",
            ][m as usize - 1];
            for (form, order) in [
                (dotted.clone(), Some(NumericOrder::German)),
                (format!("am {dotted}"), None),
                (format!("{weekday}, {dotted}"), None),
                (format!("am {d}. {month} {}", day.year()), None),
                (format!("{weekday}, {d}. {month} {}", day.year()), None),
            ] {
                let parsed = find_dates(&form, order);
                assert_eq!(parsed.len(), 1, "{form}");
                let start = parsed[0].start;
                let written = (start.year, start.month, start.day);
                assert_eq!(written, (Some(day.year()), m, d), "{form}");
            }
            for order in [
                None,
                Some(NumericOrder::DayFirst),
                Some(NumericOrder::MonthFirst),
            ] {
                assert!(find_dates(&dotted, order).is_empty(), "{dotted} {order:?}");
            }
            // Ranges from this day.
            for length in [1, 4, 6, 13, 34] {
                let end = add_days(day, length);
                let text = if end.month() == m {
                    format!("{} {}–{}", day.format("%b"), d, end.day())
                } else {
                    format!("{} – {}", day.format("%B %-d"), end.format("%B %-d"))
                };
                let found = find_dates(&text, None);
                assert_eq!(found.len(), 1, "{text}: {found:?}");
                let end_date = found[0].end.expect("a range");
                let start_date = match place_first(found[0].start, day) {
                    Placement::Date(start) => start,
                    other => panic!("{text}: {other:?}"),
                };
                assert_eq!(
                    place_end(end_date, start_date),
                    Placement::Date(end),
                    "{text}"
                );
            }
            day = add_days(day, 1);
        }
    }
}
