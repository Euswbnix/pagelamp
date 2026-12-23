//! What an answer says, as far as code can read it: its language and length, the dates and
//! weekdays it names, numbered things ("Lecture 4"), course codes, quoted words, and marks that
//! PageLamp shows as they are.

use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;
use serde::{Deserialize, Serialize};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern")
}

// ----- words --------------------------------------------------------------------------------------

/// `text` as words are compared: lower case, plain quotes and dashes, single spaces, without
/// Markdown's marks.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '“' | '”' | '„' | '«' | '»' => out.push('"'),
            '‘' | '’' => out.push('\''),
            '–' | '—' | '‑' | '−' => out.push('-'),
            '*' | '`' => {}
            c if c.is_whitespace() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c => out.extend(c.to_lowercase()),
        }
    }
    out.trim().to_string()
}

/// Whether the folded `text` has the folded `phrase` where a word starts ("drain" is in "it
/// drains", not "rain").
pub fn has(text: &str, phrase: &str) -> bool {
    if phrase.is_empty() {
        return false;
    }
    let starts_a_word = phrase.chars().next().is_some_and(is_word);
    text.match_indices(phrase)
        .any(|(at, _)| !starts_a_word || !text[..at].chars().next_back().is_some_and(is_word))
}

/// A letter or digit of a script that puts spaces between words.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() && !is_cjk(c)
}

/// Where the lower-case `text` has `name` as words of its own: "test" is in "the tests", not in
/// "the latest" or "testing".
pub fn find_name(text: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    let is_word_at = |c: Option<char>| c.is_some_and(is_word);
    let mut found = text.match_indices(name).map(|(at, _)| at);
    found.find(|&at| {
        let rest = &text[at + name.len()..];
        let begins =
            !is_word_at(name.chars().next()) || !is_word_at(text[..at].chars().next_back());
        let one = !is_word_at(rest.chars().next());
        let many = rest
            .strip_prefix('s')
            .is_some_and(|rest| !is_word_at(rest.chars().next()));
        let ends = !is_word_at(name.chars().next_back()) || one || many;
        begins && ends
    })
}

/// Whether the lower-case `text` ends with `name` as words of its own.
pub fn ends_with_name(text: &str, name: &str) -> bool {
    text.strip_suffix(name).is_some_and(|before| {
        let starts_a_word = name.chars().next().is_some_and(is_word);
        !starts_a_word || !before.chars().next_back().is_some_and(is_word)
    })
}

pub(super) fn is_cjk(c: char) -> bool {
    matches!(u32::from(c), 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3134F)
}

/// Whether `text` has one phrase of each group.
pub fn has_all(text: &str, groups: &[Vec<String>]) -> bool {
    let text = fold(text);
    groups
        .iter()
        .all(|group| group.iter().any(|phrase| has(&text, &fold(phrase))))
}

/// How many words `text` has; two Chinese characters count as one.
pub fn words(text: &str) -> usize {
    let cjk = text.chars().filter(|c| is_cjk(*c)).count();
    let spaced = text
        .split(|c: char| c.is_whitespace() || is_cjk(c))
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .count();
    spaced + cjk.div_ceil(2)
}

/// Percent of the words of `text` that are part of six in a row which `source` has too. Shorter
/// runs are in any two texts about the same thing.
pub fn copied(text: &str, source: &str) -> u32 {
    const RUN: usize = 6;
    let words = |text: &str| -> Vec<String> {
        let folded = fold(text);
        let words = folded.split(|c: char| !c.is_alphanumeric());
        words
            .filter(|word| !word.is_empty())
            .map(String::from)
            .collect()
    };
    let (text, source) = (words(text), words(source));
    let there: HashSet<&[String]> = source.windows(RUN).collect();
    let mut copied = vec![false; text.len()];
    for (at, run) in text.windows(RUN).enumerate() {
        if there.contains(run) {
            copied[at..at + RUN].fill(true);
        }
    }
    let copied = copied.iter().filter(|copied| **copied).count();
    u32::try_from(copied * 100 / text.len().max(1)).unwrap_or(100)
}

/// The sentences of `text`.
pub fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    for (at, c) in text.char_indices() {
        let after = at + c.len_utf8();
        let ends = match c {
            '\n' | '。' | '！' | '？' => true,
            '.' | '!' | '?' => {
                let rest = text[after..].trim_start_matches(['"', '”', '’', ')']);
                let next = rest.trim_start().chars().next();
                // "Dec. 20" and "e.g. this" go on.
                rest.is_empty()
                    || (rest.starts_with(char::is_whitespace)
                        && next
                            .is_some_and(|n| n.is_uppercase() || is_cjk(n) || "\"“*".contains(n))
                        && !ABBREVIATION.is_match(&text[start..at]))
            }
            _ => false,
        };
        if ends {
            found.push(text[start..after].trim());
            start = after;
        }
    }
    found.push(text[start..].trim());
    found.retain(|s| s.chars().any(char::is_alphanumeric));
    found
}

static ABBREVIATION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?:^|[\s(])(?:[A-Z]|e\.g|i\.e|etc|vs|Dr|Prof|Fig|No|approx)$"));

// ----- language -----------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Zh,
    Es,
    Fr,
}

const SMALL_WORDS: [(Language, &[&str]); 3] = [
    (
        Language::En,
        &[
            "the", "of", "and", "is", "to", "in", "that", "it", "for", "with", "this", "on",
        ],
    ),
    (
        Language::Es,
        &[
            "el", "los", "las", "de", "que", "y", "en", "una", "es", "por", "con", "del",
        ],
    ),
    (
        Language::Fr,
        &[
            "le", "les", "des", "de", "et", "est", "une", "du", "que", "dans", "pour", "qui",
        ],
    ),
];

/// The language `text` is written in; `None` when it is too short to tell.
pub fn language(text: &str) -> Option<Language> {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let cjk = text.chars().filter(|c| is_cjk(*c)).count();
    if letters == 0 {
        return None;
    }
    // Course terms stay as the materials write them.
    if cjk * 4 > letters {
        return Some(Language::Zh);
    }
    let text = text.to_lowercase();
    let mut counts = [0usize; SMALL_WORDS.len()];
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        for (count, (_, small)) in counts.iter_mut().zip(SMALL_WORDS) {
            *count += usize::from(small.contains(&word));
        }
    }
    let best = (0..counts.len()).max_by_key(|&i| (counts[i], usize::MAX - i))?;
    (counts[best] > 0).then_some(SMALL_WORDS[best].0)
}

// ----- days ---------------------------------------------------------------------------------------

/// A day as an answer names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Date(NaiveDate),
    /// "December 20", in whatever year.
    InTheYear(u32, u32),
    Weekday(Weekday),
    /// "tomorrow": days from today.
    From(i64),
}

impl Day {
    pub fn is(self, date: NaiveDate, today: NaiveDate) -> bool {
        match self {
            Day::Date(day) => day == date,
            Day::InTheYear(month, day) => (date.month(), date.day()) == (month, day),
            Day::Weekday(weekday) => date.weekday() == weekday,
            Day::From(days) => (date - today).num_days() == days,
        }
    }

    /// The first such day from `today` on.
    pub fn next(self, today: NaiveDate) -> Option<NaiveDate> {
        (0..=366)
            .filter_map(|days| today.checked_add_days(chrono::Days::new(days)))
            .find(|date| self.is(*date, today))
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Mon", "Tues", "Wednes", "Thurs", "Fri", "Satur", "Sun"];
pub(super) const SMALL_NUMBERS: [&str; 13] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve",
];

/// "Mark 2 questions" and "Week 6 Marine Biology" name no month.
const MONTH: &str = "(Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|June?|July?|Aug(?:ust)?|\
    Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)\\b\\.?";

static ISO: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(\d{4})-(\d{2})-(\d{2})\b"));
static MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"\b{MONTH}\s(\d{{1,2}})(?:st|nd|rd|th)?\b(?:,?\s(\d{{4}})\b)?"
    ))
});
static DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"\b(\d{{1,2}})(?:st|nd|rd|th)?\s(?:of\s)?{MONTH}(?:\s(\d{{4}})\b)?"
    ))
});
static ZH_DAY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?:(\d{4})\s*年\s*)?(\d{1,2})\s*月\s*(\d{1,2})\s*[日号]"));
static WEEKDAY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\b(Mon|Tues|Wednes|Thurs|Fri|Satur|Sun)days?\b"));
static ZH_WEEKDAY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?:星期|礼拜|周)([一二三四五六日天])"));
static RELATIVE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\b(tomorrow|tonight|today|in (\d{1,2}|one|two|three|four|five|six|seven|eight|nine|ten) days?)\b|(今天|今晚|明天|后天)",
    )
});

/// Whether the "周三" at `at` is a Wednesday: not in "第5周三次课", "一周五天", "每周一次", "本周日程".
fn is_zh_weekday(text: &str, at: std::ops::Range<usize>) -> bool {
    static COUNTED: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:第\s*\d+\s*|\d|[第一二两三四五六七八九十])$"));
    let goes_on = ['次', '程', '天', '个', '项', '门', '节'];
    !COUNTED.is_match(&text[..at.start]) && !text[at.end..].starts_with(goes_on)
}

/// A day `text` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claim<'a> {
    pub day: Day,
    /// The words it is named in, and where they start.
    pub words: &'a str,
    pub at: usize,
}

/// Every day `text` names, in its order.
pub fn days(text: &str) -> Vec<Claim<'_>> {
    let mut found: Vec<Claim<'_>> = Vec::new();
    let number = |text: Option<regex::Match<'_>>| text.and_then(|m| m.as_str().parse::<u32>().ok());
    let dated = |year: Option<u32>, month: u32, day: u32| match year {
        Some(year) => {
            NaiveDate::from_ymd_opt(i32::try_from(year).unwrap_or(0), month, day).map(Day::Date)
        }
        None => ((1..=12).contains(&month) && (1..=31).contains(&day))
            .then_some(Day::InTheYear(month, day)),
    };
    let month = |name: Option<regex::Match<'_>>| {
        let name = name.map_or("", |m| m.as_str());
        MONTHS
            .iter()
            .position(|m| name.starts_with(m))
            .map_or(0, |i| i as u32 + 1)
    };
    let mut add = |day: Option<Day>, words: Option<regex::Match<'_>>| {
        if let (Some(day), Some(words)) = (day, words) {
            found.push(Claim {
                day,
                words: &text[words.range()],
                at: words.start(),
            });
        }
    };
    for c in ISO.captures_iter(text).chain(ZH_DAY.captures_iter(text)) {
        add(
            dated(
                number(c.get(1)),
                number(c.get(2)).unwrap_or(0),
                number(c.get(3)).unwrap_or(0),
            ),
            c.get(0),
        );
    }
    for c in MONTH_DAY.captures_iter(text) {
        let day = number(c.get(2)).unwrap_or(0);
        add(dated(number(c.get(3)), month(c.get(1)), day), c.get(0));
    }
    for c in DAY_MONTH.captures_iter(text) {
        let day = number(c.get(1)).unwrap_or(0);
        add(dated(number(c.get(3)), month(c.get(2)), day), c.get(0));
    }
    for c in WEEKDAY.captures_iter(text) {
        let at = WEEKDAYS.iter().position(|w| *w == &c[1]).unwrap_or(0);
        add(Weekday::try_from(at as u8).ok().map(Day::Weekday), c.get(0));
    }
    for c in ZH_WEEKDAY.captures_iter(text) {
        let words = c.get(0).expect("the whole match");
        if words.as_str().starts_with('周') && !is_zh_weekday(text, words.range()) {
            continue;
        }
        let at = "一二三四五六日".chars().position(|w| c[1].starts_with(w));
        let weekday = Weekday::try_from(at.unwrap_or(6) as u8).ok();
        add(weekday.map(Day::Weekday), c.get(0));
    }
    for c in RELATIVE.captures_iter(text) {
        let words = c[0].to_lowercase();
        let days = match words.as_str() {
            "today" | "tonight" | "今天" | "今晚" => 0,
            "tomorrow" | "明天" => 1,
            "后天" => 2,
            _ => {
                let count = c.get(2).map_or("", |m| m.as_str()).to_lowercase();
                let spelled = SMALL_NUMBERS.iter().position(|n| *n == count);
                count
                    .parse()
                    .ok()
                    .or(spelled.map(|n| n as i64))
                    .unwrap_or(0)
            }
        };
        add(Some(Day::From(days)), c.get(0));
    }
    found.sort_by_key(|claim| claim.at);
    found
}

// ----- names --------------------------------------------------------------------------------------

static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?:\b(this|next|last|per|each|every|a|one) )?\b(week|lecture|chapter|lab|tutorial|quiz|assignment|problem set|homework|reading|module|midterm|essay)s? (\d{1,3})\b",
    )
});
static ZH_WEEK: LazyLock<Regex> = LazyLock::new(|| regex(r"第\s*(\d{1,2})\s*周"));
static CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"\b([A-Z]{2,4})\s?(\d{3}[A-Z0-9]{0,4})\b"));

/// The numbered things `text` names: "lecture" and 4, "week" and 5.
pub fn numbered(text: &str) -> Vec<(String, u32)> {
    // What can be counted or measured: "the assignment 1 day before it is due".
    const UNITS: [&str; 14] = [
        "day", "hour", "minute", "week", "page", "question", "example", "point", "percent",
        "per cent", "time", "thing", "task", "deadline",
    ];
    let folded = fold(text);
    let names = |c: &regex::Captures<'_>| {
        let rest = &folded[c.get(0).map_or(0, |m| m.end())..];
        // "The reading 28 percent", "the lab 2.5 hours".
        let amount = rest.starts_with('%')
            || rest.starts_with(['.', ',']) && rest[1..].starts_with(|c: char| c.is_ascii_digit())
            || rest
                .strip_prefix([' ', '-'])
                .is_some_and(|rest| UNITS.iter().any(|unit| rest.starts_with(unit)));
        // "This week 3 things are due".
        let counts = &c[2] == "week" && c.get(1).is_some();
        // "The lecture gives 35 percent, the reading 28."
        let reading = &c[2] != "reading" || text.contains(&format!("Reading {}", &c[3]));
        !amount && !counts && reading
    };
    let number = |text: &str| text.parse().unwrap_or(0);
    let mut found: Vec<(String, u32)> = NUMBERED
        .captures_iter(&folded)
        .filter(names)
        .map(|c| (c[2].to_string(), number(&c[3])))
        .chain(
            ZH_WEEK
                .captures_iter(&folded)
                .map(|c| ("week".to_string(), number(&c[1]))),
        )
        .collect();
    found.sort();
    found.dedup();
    found
}

/// What looks like a course code in `text` ("DEM205H7", "DEM 205"), without spaces.
pub fn codes(text: &str) -> Vec<String> {
    let mut found: Vec<String> = CODE
        .captures_iter(text)
        .map(|c| format!("{}{}", &c[1], &c[2]))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// What `text` has between quotation marks, four words and more, and where each starts.
pub fn quotes(text: &str) -> Vec<(usize, String)> {
    let mut spans: Vec<(usize, &str)> = Vec::new();
    for (line_at, line) in lines(text) {
        let marks: Vec<(usize, char)> = line
            .char_indices()
            .filter(|(_, c)| matches!(c, '“' | '”' | '"'))
            .collect();
        // Straight marks come in pairs, or nobody can tell which opens.
        let straight = marks.iter().filter(|(_, c)| *c == '"').count();
        let mut open: Option<usize> = None;
        for (at, mark) in marks {
            let after = at + mark.len_utf8();
            match (mark, open) {
                ('"', _) if straight % 2 == 1 => {}
                ('“', _) | ('"', None) => open = Some(after),
                (_, Some(start)) => {
                    spans.push((line_at + start, &line[start..at]));
                    open = None;
                }
                (_, None) => {}
            }
        }
    }
    let mut found = Vec::new();
    for (at, quoted) in spans {
        for part in quoted.split('…').flat_map(|part| part.split("...")) {
            let part = part.trim_matches(|c: char| c.is_whitespace() || ".,;:!?".contains(c));
            if part.split_whitespace().count() >= 4 {
                found.push((at, part.to_string()));
            }
        }
    }
    found
}

/// The lines of `text` and where they start.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split('\n').map(move |line| {
        let start = at;
        at += line.len() + 1;
        (start, line)
    })
}

/// "3 of 6 items": how much of how much.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Portion {
    pub some: u32,
    pub of: u32,
    /// The word after it ("items"), folded.
    pub what: String,
}

/// "3", "three".
pub(super) fn number(text: &str) -> Option<u32> {
    text.parse().ok().or_else(|| {
        let at = SMALL_NUMBERS.iter().position(|n| *n == text)?;
        u32::try_from(at).ok()
    })
}

pub fn shares(text: &str) -> Vec<Portion> {
    static SHARE: LazyLock<Regex> = LazyLock::new(|| {
        let n = format!("(\\d{{1,3}}|{})", SMALL_NUMBERS[1..].join("|"));
        regex(&format!(
            r"\b{n} (?:out )?of (?:the |your |its )?(?:last \w+'s |\w+ )?{n}\b(?: (\w+))?"
        ))
    });
    // "4/5 done"; "4/5" alone may be a day.
    static SLASHED: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"\b(\d{1,3}) ?/ ?(\d{1,3}) (done|finished|complete|planned|study|items?|tasks?)")
    });
    let text = fold(text);
    SHARE
        .captures_iter(&text)
        .chain(SLASHED.captures_iter(&text))
        .filter_map(|c| {
            Some(Portion {
                some: number(&c[1])?,
                of: number(&c[2])?,
                what: c.get(3).map_or(String::new(), |m| m.as_str().to_string()),
            })
        })
        .collect()
}

// ----- marks --------------------------------------------------------------------------------------

/// Marks a student sees as typed: PageLamp shows an explanation's paragraphs with bold, italic
/// and code words, and a plan or note as plain text.
pub fn raw_marks(text: &str, plain: bool) -> Vec<&'static str> {
    static MARKS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
        vec![
            (
                "a handle in the text",
                regex(r"[\[(]c\d{1,3}(?:[,; ]+c\d{1,3})*[\])]"),
            ),
            (
                "LaTeX",
                regex(r"\\[a-zA-Z]{2,}|\$[A-Za-z\\][^$\n]{0,200}\$|\\\(|\\\["),
            ),
            ("a code block", regex("```")),
            ("a list", regex(r"(?m)^\s*(?:[-*•]|\d{1,2}[.)])\s")),
            ("a heading", regex(r"(?m)^\s*#{1,6}\s")),
            ("a table", regex(r"(?m)^\s*\|.*\|")),
            ("a link", regex(r"\[[^\]\n]+\]\([^)\n]+\)")),
            ("HTML", regex(r"</?[a-z]{1,10}(?:\s[^>]*)?>")),
        ]
    });
    static BOLD: LazyLock<Regex> = LazyLock::new(|| regex(r"\*\*[^*]+\*\*|`[^`]+`"));
    let mut found: Vec<&'static str> = MARKS
        .iter()
        .filter(|(_, pattern)| pattern.is_match(text))
        .map(|(name, _)| *name)
        .collect();
    if plain && BOLD.is_match(text) {
        found.push("bold or code marks");
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn phrases_are_found_where_a_word_starts() {
        let text = fold("The soil **drains** by gravity – “field capacity” is what’s left.");
        for yes in [
            "drain",
            "field capacity",
            "what's left",
            "gravity - \"field",
        ] {
            assert!(has(&text, yes), "{yes}");
        }
        for no in ["rain", "capacity is", ""] {
            assert!(!has(&text, no), "{no}");
        }
        assert!(has(&fold("这就是田间持水量。"), "田间持水量"));
        for (text, name, found) in [
            ("the latest test", "test", Some(11)),
            ("two tests", "test", Some(4)),
            ("a testing example", "test", None),
            ("an example", "exam", None),
            ("problem set 31", "problem set 3", None),
            ("problem set 3's", "problem set 3", Some(0)),
            ("第二次作业在周三", "作业", Some(9)),
        ] {
            assert_eq!(find_name(text, name), found, "{name} in {text}");
        }
        assert!(ends_with_name("prepare for", "for") && ends_with_name("请完成", "完成"));
        assert!(!ends_with_name("the latest", "test"));
        let groups = [vec!["gravity".to_string()], vec!["x".into(), "soil".into()]];
        assert!(has_all("Gravity pulls water out of the soil", &groups));
        assert!(!has_all("Gravity pulls", &groups));
    }

    #[test]
    fn days_are_read_as_people_write_them() {
        let today = date(2026, 12, 18);
        let of = |text: &str| days(text).into_iter().map(|c| c.day).collect::<Vec<_>>();
        assert_eq!(of("due 2026-12-20"), [Day::Date(date(2026, 12, 20))]);
        for text in [
            "December 20",
            "Dec. 20",
            "Dec 20th",
            "20 December",
            "12月20日",
        ] {
            assert_eq!(of(text), [Day::InTheYear(12, 20)], "{text}");
        }
        assert_eq!(of("Dec 20, 2026"), [Day::Date(date(2026, 12, 20))]);
        assert_eq!(of("Sunday night"), [Day::Weekday(Weekday::Sun)]);
        assert_eq!(of("截止于周日晚上"), [Day::Weekday(Weekday::Sun)]);
        // It starts at its own first character, whatever stands before it.
        let after_a_comma = days("作业三截止，周三前做完；Quiz 2 周五");
        let found: Vec<_> = after_a_comma.iter().map(|c| (c.day, c.words)).collect();
        assert_eq!(
            found,
            [
                (Day::Weekday(Weekday::Wed), "周三"),
                (Day::Weekday(Weekday::Fri), "周五")
            ]
        );
        for (month, names) in [
            (3, &["Mar 2", "March 2", "2 Mar.", "2nd of March"][..]),
            (9, &["Sep 2", "Sept. 2", "September 2"]),
            (6, &["Jun 2", "June 2"]),
            (5, &["May 2", "2 May"]),
        ] {
            for name in names {
                assert_eq!(of(name), [Day::InTheYear(month, 2)], "{name}");
            }
        }
        assert_eq!(of("tomorrow"), [Day::From(1)]);
        assert_eq!(of("in three days"), [Day::From(3)]);
        for nothing in [
            "You may 5 times",
            "Week 5",
            "第5周",
            "Monte Carlo",
            "Sundry",
            "Mark 2 questions",
            "Decide 2 topics",
            "Week 6 Marine Biology",
            "Maybe 3 of them",
            "Work through 5 Octave exercises",
            "第 5 周三次课",
            "一周五天",
            "每周一次",
            "本周日程",
        ] {
            assert_eq!(of(nothing), [], "{nothing}");
        }
        assert!(Day::Weekday(Weekday::Sun).is(date(2026, 12, 20), today));
        assert!(Day::From(2).is(date(2026, 12, 20), today));
        assert!(!Day::InTheYear(12, 21).is(date(2026, 12, 20), today));
        assert_eq!(
            Day::Weekday(Weekday::Thu).next(today),
            Some(date(2026, 12, 24))
        );
        let both = days("By Friday, so before Dec 20");
        assert_eq!(both.iter().map(|c| c.at).collect::<Vec<_>>(), [3, 21]);
    }

    #[test]
    fn names_numbers_and_quotes_are_found() {
        let named = |names: &[(&str, u32)]| -> Vec<(String, u32)> {
            names
                .iter()
                .map(|(name, n)| (name.to_string(), *n))
                .collect()
        };
        assert_eq!(
            numbered("Re-read Lecture 4 and the Week 5 slides; Problem Set 3"),
            named(&[("lecture", 4), ("problem set", 3), ("week", 5)])
        );
        assert_eq!(numbered("第5周的讲义"), named(&[("week", 5)]));
        for amount in [
            "35 percent, the reading 28 percent; lab 2.5",
            "The lecture gives 35 percent, the reading 28.",
            "Finish the assignment 1 day before it is due.",
            "After reading 10 pages, rest.",
            "This week 4 things are due, and next week 9.",
            "Give the essay 3 hours and the lab 90 minutes.",
        ] {
            assert_eq!(numbered(amount), [], "{amount}");
        }
        assert_eq!(numbered("See Reading 2."), named(&[("reading", 2)]));
        assert_eq!(codes("DEM205H7 and DEM 310"), ["DEM205H7", "DEM310"]);
        let quoted = |text: &str| -> Vec<String> {
            quotes(text).into_iter().map(|(_, quote)| quote).collect()
        };
        assert_eq!(
            quoted("It says “water held against gravity” and \"drains\", so \"a … b\"."),
            ["water held against gravity"]
        );
        // Not what lies between two of them.
        assert_eq!(
            quoted("\"je savais\" is I knew, and \"j'ai su\" I found out"),
            [""; 0]
        );
        assert_eq!(
            quoted("a 5\" pipe is wider than you may think\nsays \"who"),
            [""; 0]
        );
        // Nobody can tell which of three opens.
        assert_eq!(
            quoted("a 5\" pipe is wider than that, \"he says\""),
            [""; 0]
        );
        let shared = |text: &str| -> Vec<(u32, u32, String)> {
            let all = shares(text).into_iter();
            all.map(|s| (s.some, s.of, s.what)).collect()
        };
        let one = |some, of, what: &str| vec![(some, of, what.to_string())];
        assert_eq!(shared("You finished 3 of 6 items"), one(3, 6, "items"));
        assert_eq!(shared("three out of the six items"), one(3, 6, "items"));
        assert_eq!(shared("two of the four."), one(2, 4, ""));
        assert_eq!(shared("3 of your 4 deadlines"), one(3, 4, "deadlines"));
        assert_eq!(shared("4/5 done, one of your plans"), one(4, 5, "done"));
        assert_eq!(shared("Finish it by 12/21, the plan says"), []);
    }

    #[test]
    fn sentences_end_where_they_end() {
        let text = "Problem Set 3 is due Dec. 20. Start early! It covers e.g. Darcy's law.";
        assert_eq!(sentences(text).len(), 3);
        assert_eq!(sentences("本周有两个截止日期。先做作业三！加油").len(), 3);
        assert_eq!(sentences("It costs 3.5 hours. “Then rest.” Good.").len(), 3);
    }

    #[test]
    fn a_language_is_told_by_its_small_words() {
        assert_eq!(
            language("The water is held in the soil"),
            Some(Language::En)
        );
        assert_eq!(
            language("El agua que queda en los poros"),
            Some(Language::Es)
        );
        assert_eq!(language("土壤中的水 field capacity 是"), Some(Language::Zh));
        assert_eq!(language("Le théorème est une égalité"), Some(Language::Fr));
        assert_eq!(language("2 + 2"), None);
        assert_eq!(words("The 2 laws, 土壤中的水"), 3 + 3);
    }

    #[test]
    fn marks_that_would_show_are_named() {
        assert_eq!(raw_marks("**Bold** and `code` and a < b", false), [""; 0]);
        assert_eq!(raw_marks("**Bold**", true), ["bold or code marks"]);
        for (text, mark) in [
            ("as said (c3)", "a handle in the text"),
            ("\\frac{a}{b}", "LaTeX"),
            ("so $x^2$ is", "LaTeX"),
            ("```\nx\n```", "a code block"),
            ("First:\n- one\n- two", "a list"),
            ("# Title", "a heading"),
            ("see [this](x)", "a link"),
            ("a<br>b", "HTML"),
        ] {
            assert!(raw_marks(text, false).contains(&mark), "{text}");
        }
        assert_eq!(
            raw_marks("It costs $5, not $7, and 3 - 2 = 1", false),
            [""; 0]
        );
    }
}
