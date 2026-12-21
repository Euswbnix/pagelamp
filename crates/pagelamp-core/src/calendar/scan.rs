//! The deterministic syllabus scan (docs/design/v0.3-course-calendar.md §7.2): no model, the
//! same output shape as a reader, checked by the same validator. It works for every course,
//! including `prohibited` ones (rule 8 is about AI reading text; this is local).
//!
//! - A line (or a table row) with a keyword class and a date gives one claim per keyword:
//!   first class ("classes begin", "first lecture", "开课"), last class ("last day of classes",
//!   "classes end"), break ("reading week", "study break", "no class", "holiday", "阅读周"),
//!   exam period ("final exam period", "exam period", "考试周"; needs a range) and final exam
//!   ("final exam" with one date), in English, French, German and Chinese. A keyword takes the
//!   first date after it, else the nearest before it, and never one beside a deadline
//!   (`wording`); words that say other things too ("we begin") only a date right after them.
//!   Running text that a page wraps into lines is read sentence by sentence. The quote is the
//!   sentence (or the part of it around the keyword and the date, up to 300 characters).
//! - Schedule rows give week/date pairs: a line starting with a week token ("Week 3 (Sept
//!   21)"), as a heading or a list item too, or with a date and then the token; or a bare number
//!   in the Week column of a table, whose cells may stand between bars or tabs. A table may have
//!   one cell per line ("Week", "Topic", "Date", "1", "Demo basics", "Sept 8"), as those of web
//!   pages did before alpha.3; its cells are joined back into rows by the header's column count
//!   and the next week number, since a row may have fewer cells (quote matching treats line breaks
//!   as spaces). Week 0 is accepted; a break's row needs no number, and may have the break's name
//!   in its place.
//! - The stated term: the first "Fall 2026"-style phrase.
//! - Left out: the school's dates where the course states its own, the dates of one part of the
//!   course, and an earlier year's outline beside this year's.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;

use super::MAX_BREAK_DAYS;
use super::exam_days;
use super::extraction::{
    CalendarExtraction, ClaimKind, ExtractedClaim, ExtractedWeek, NotFound, StatedTerm, WeekKind,
};
use super::forms::{self, ExamDate};
use super::text::TextPart;
use super::validate::{
    MAX_QUOTE_CHARS, MIN_QUOTE_CHARS, SourceMaterial, ValidationContext, days_to,
    is_earlier_outline, parse_claimed,
};
use super::wording;
use crate::dates::parse::{
    DateMention, NumericOrder, PartialDate, dates_in, normalise, numeric_order, week_number,
};

/// How far (in bytes of the line) a keyword looks for its date.
const KEYWORD_REACH: usize = 80;
/// Context kept on each side when a long line is cut to a quote.
const QUOTE_CONTEXT: usize = 40;
/// Header cells of a one-cell-per-line table: at most this many, each this short.
const MAX_HEADER_CELLS: usize = 6;
const MAX_HEADER_CELL_CHARS: usize = 40;
/// A label on a line of its own is no longer than this.
const MAX_LABEL_LINE_CHARS: usize = 60;
/// How far before a keyword (in characters) "the university's" may stand.
const SCHOOL_REACH: usize = 40;
/// Highest week a scanned row may name.
const MAX_ROW_WEEK: u32 = 40;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid scan regex")
}

/// Words for a kind of date, tried on every line.
struct Keyword {
    kind: ClaimKind,
    words: Regex,
    /// The words say something else as well ("We begin with Homer"): only a date right after
    /// them counts, with small words at most in between.
    near: bool,
}

/// Word boundaries are ASCII-only so Chinese text next to a keyword doesn't hide it.
static KEYWORDS: LazyLock<Vec<Keyword>> = LazyLock::new(|| {
    let keyword = |kind, near, patterns: &[&str]| Keyword {
        kind,
        words: regex(&format!("(?i)(?:{})", patterns.join("|")).replace("USUAL", forms::USUAL)),
        near,
    };
    vec![
        keyword(
            ClaimKind::FirstClass,
            false,
            &[
                r"(?-u:\b)(?:class(?:es)?\s+(?:begin|start)s?|first\s+USUAL(?:class|lecture|day\s+of\s+class(?:es)?|meet(?:s|ing)?|session|seminar)|meet\s+for\s+the\s+first\s+time|lectures?\s+(?:begin|start))(?-u:\b)",
                r"(?-u:\b)(?:premi[eè]re?\s+(?:s[ée]ance|cours|rencontre|classe)|cours\s+(?:commencent|d[ée]butent)|d[ée]but\s+des\s+cours|rentr[ée]e\s+des\s+cours)(?-u:\b)",
                r"(?-u:\b)(?:vorlesungsbeginn|seminarbeginn|kursbeginn|(?:erste[rns]?|1\.)\s+(?:regul[äa]re[rns]?\s+)?(?:sitzung|vorlesung|veranstaltung|seminarsitzung|termin)|vorlesung(?:en)?\s+beginn(?:t|en)|beginn\s+der\s+(?:vorlesung|veranstaltung|lehrveranstaltung)(?:en|szeit)?)(?-u:\b)",
                r"开课|開課|(?:第一次|首次)(?:正式)?[上授]?[课課]|第一堂[课課]",
            ],
        ),
        keyword(
            ClaimKind::FirstClass,
            true,
            &[
                r"(?-u:\b)(?:we|(?:the|this|our)\s+(?:course|class|seminar|module|unit))\s+(?:(?:will\s+)?(?:begin|start)s?|(?:will\s+)?first\s+meets?|meets?\s+again|(?:come|are)\s+back|resumes?)(?-u:\b)",
                r"(?-u:\b)(?:winter|spring|second)\s+half\s+(?:begin|start)s(?-u:\b)",
                r"(?-u:\b)(?:(?:le\s+(?:cours|s[ée]minaire)|l['’]atelier)\s+(?:commence|d[ée]bute)|reprise(?:\s+des\s+cours)?)(?-u:\b)",
                r"(?-u:\b)(?:das\s+seminar|der\s+kurs)\s+beginnt(?-u:\b)",
            ],
        ),
        keyword(
            ClaimKind::LastClass,
            false,
            &[
                r"(?-u:\b)(?:last\s+day\s+of\s+class(?:es)?|(?:last|final)\s+(?:(?:fall|autumn|winter|spring|summer)\s+)?USUAL(?:class|lecture|meeting|session|seminar)|classes\s+end|lectures\s+end)(?-u:\b)",
                r"(?-u:\b)(?:derni[eè]re?\s+(?:s[ée]ance|cours|rencontre|classe)|fin\s+des\s+cours|cours\s+(?:se\s+terminent|finissent|prennent\s+fin))(?-u:\b)",
                r"(?-u:\b)(?:vorlesungsende|letzte[rns]?\s+(?:regul[äa]re[rns]?\s+)?(?:sitzung|vorlesung|veranstaltung|seminarsitzung|termin)|ende\s+der\s+(?:vorlesung|veranstaltung|lehrveranstaltung)(?:en|szeit)?|vorlesung(?:en)?\s+end(?:et|en))(?-u:\b)",
                r"最[后後]一(?:次|[节節])(?:正式)?[上授]?[课課]|[结結][课課]",
            ],
        ),
        keyword(
            ClaimKind::LastClass,
            true,
            &[
                r"(?-u:\b)(?:we|(?:the|this|our)\s+(?:course|class|seminar|module|unit))\s+(?:will\s+)?(?:finish(?:es)?|ends?)(?-u:\b)",
                r"(?-u:\b)last\s+(?:evening|morning|afternoon|day)\s+together(?-u:\b)",
                r"(?-u:\b)(?:le\s+(?:cours|s[ée]minaire)|l['’]atelier)\s+(?:se\s+termine|finit|prend\s+fin)(?-u:\b)",
                r"(?-u:\b)fin\s+(?:du\s+(?:cours|s[ée]minaire)|de\s+l['’]atelier)(?-u:\b)",
            ],
        ),
        keyword(
            ClaimKind::ExamPeriod,
            false,
            &[
                r"(?-u:\b)(?:(?:final\s+)?exam(?:ination)?\s+(?:period|weeks?)|finals?\s+week|(?:final|january|may|june|summer|autumn|winter|spring)\s+assessment\s+period)(?-u:\b)",
                r"(?-u:\b)(?:(?:p[ée]riode|session|semaines?)\s+d(?:es\s+|['’])examens?)(?-u:\b)",
                r"(?-u:\b)(?:pr[üu]fungs(?:zeitraum|phase|wochen?|periode|zeit)|klausur(?:en)?(?:zeitraum|phase|wochen?))(?-u:\b)",
                r"期末考试周|考试周|考試[周週]|期末考試[周週]",
            ],
        ),
        // A range of days, not a test's date.
        keyword(
            ClaimKind::ExamPeriod,
            true,
            &[
                r"(?-u:\b)(?:final\s+)?exams(?:\s+(?:run|(?:are|will\s+be)\s+held|take\s+place))?(?:\s+from)?(?-u:\b)",
            ],
        ),
        keyword(
            ClaimKind::FinalExam,
            false,
            &[
                r"(?-u:\b)(?:final\s+exam(?:ination)?|examen\s+final|abschlussklausur|abschlusspr[üu]fung)(?-u:\b)",
                r"期末考试|期末考試",
            ],
        ),
        keyword(
            ClaimKind::Break,
            false,
            &[
                r"(?-u:\b)(?:reading\s+(?:weeks?|break)|study\s+break|(?:fall|winter|spring|summer|mid-?(?:term|semester))\s+(?:break|recess)|break\s+week|no\s+(?:class|classes|lectures?|teaching|seminars?|meetings?)|holiday|thanksgiving|family\s+day)(?-u:\b)",
                r"(?-u:\b)(?:semaine\s+de\s+(?:lecture|cong[ée]s?|rel[âa]che)|pas\s+d(?:e\s+|['’])(?:cours|s[ée]ance|s[ée]minaire|atelier|classe|rencontre)|vacances(?:\s+(?:d(?:e\s+(?:la\s+)?|u\s+|['’])[\p{L}-]+))?|jour\s+f[ée]ri[ée])",
                r"(?-u:\b)(?:lesewoche|vorlesungsfrei(?:e\s+(?:woche|tage?)|er\s+tag)?|keine?\s+(?:vorlesung|sitzung|veranstaltung|seminar|lehrveranstaltung|unterricht)(?:en)?|feiertag|(?:weihnachts|herbst|oster|pfingst)(?:pause|ferien|woche)|entf[äa]llt)(?-u:\b)",
                r"阅读周|閱讀週|放假|停课|停課|假期",
            ],
        ),
    ]
});

/// "… and finish on December 3", "and go on until April 7", "and our last is on December 8",
/// "The last one of the fall is on December 2": the last class, right after words that say when
/// the classes begin.
static THEN_ENDS: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:and\s+(?:(?:we|it|they)\s+)?(?:will\s+)?(?:ends?|stops?|finish(?:es)?|go(?:es)?\s+on\s+until|runs?\s+until)",
        r"|(?:and\s+(?:the|our|its)|the|our)\s+last(?:\s+one)?(?:\s+of\s+the\s+(?:fall|autumn|winter|spring|summer|year|term)(?:\s+(?:half|term))?)?",
        r"|et\s+(?:se\s+terminent|finissent|se\s+termine|finit|la\s+derni[èe]re|le\s+dernier)",
        r"|und\s+(?:end(?:et|en)|die\s+letzte))(?-u:\b)",
    ))
});

/// A date's own words may stand right before them: "September 8: first class", "October 12 (a
/// holiday)", "9月14日（星期一）开课".
static BESIDE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:[（(][^()（）]{1,12}[)）]\s*)?(?:[:：–—-]\s*|[（(]\s*(?:(?:a|the|our|le|la|der|die|das)\s+)?|,?\s*(?:(?:which|that)\s+)?(?:is|are|est|ist)\s+(?:(?:a|an|the|our|le|la|der|die|das)\s+)?|[是为為]\s*)?$",
    )
});

/// "Lectures run from September 9 to December 9", "we meet every Thursday from January 14 to
/// April 8": the first and the last class.
static RUNS_FROM: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:(?-u:\b)(?:classes|lectures?|we|(?:the|this|our)\s+(?:course|class|seminar|module|unit))\s+(?:(?:will\s+)?(?:runs?|meets?)|(?:are|is)\s+held)",
        r"(?:\s+(?:every|each|on|once|twice|a|week|weekly|and|(?:mon|tues|wednes|thurs|fri|satur|sun)days?)(?-u:\b)|,)*",
        r"|(?-u:\b)(?:les\s+cours\s+ont\s+lieu|le\s+(?:cours|s[ée]minaire)\s+a\s+lieu)(?:\s+(?:le|les|tous|chaque|(?:lun|mar|mercre|jeu|vendre|same)dis?)(?-u:\b))*",
        r"|vorlesungszeit\s*:?)\s*$",
    ))
});
/// The shortest such range: shorter ones are about something else.
const MIN_TERM_DAYS: i64 = 28;

/// "本课3月1日（星期一）开始，6月18日（星期五）结束": words right after the dates, with the
/// course right before them. ("本课程选课9月1日开始" is about something else in the course.)
static STARTS_AFTER: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s*(?:开始|開始|起(?:上[课課]|[开開][课課]|\s*(?:$|[,，;；。])))"));
static ENDS_AFTER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:结束|結束)"));
static COURSE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"本(?:[课課]程?|门[课課]|門課)(?:[\s,，:：于於从從自将將在]|共\s*\d{1,2}\s*[周週]|[（(][^（）()]*[)）])*$",
    )
});
static THEN_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s*(?:起|开始|開始)(?:上[课課])?[\s,，、;；并並且至到于於]*$"));

/// "First seminar presentation", "last class quiz": something else in the course. After a wider
/// space the next column begins ("Last class  Presentations").
static GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^['’]?s?[ \u{a0}](?:presentations?|papers?|essays?|reports?|reflections?|responses?|readings?|notes|assignments?|homework|discussions?|projects?|problems?|posts?|talks?|workshops?|reviews?|quiz(?:zes)?|tests?|surveys?|exercises?|journals?)(?-u:\b)",
    )
});

/// "We meet again on January 12", "Reprise": the classes go on after a break, or begin again in
/// a second half.
static GO_ON: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)(?-u:\b)(?:again|back|resumes?|reprise|(?:winter|spring|second)\s+half)(?-u:\b)")
});
/// A second half begins at most this long after the last class of the first one.
const MAX_WINTER_DAYS: i64 = 70;

/// At most small words: what stands between "We begin" and its date.
fn only_small_words(text: &str) -> bool {
    static SMALL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s:|(（：–—-]|(?-u:\b)(?:is|are|will|be|held|on|of|the|this|our|course|term|year|class|classes|day|date|in|for|le|du|am|den|(?:mon|tues|wednes|thurs|fri|satur|sun)day|(?:lun|mar|mercre|jeu|vendre|same)di|dimanche|(?:mon|diens|donners|frei|sams|sonn)tag|mittwoch)(?-u:\b)|日期|时间|時間|是|为|為|於|于|在)*$",
        )
    });
    SMALL.is_match(text)
}

/// How many keyword-class phrases `text` has (candidate scoring counts them as calendar words).
pub(super) fn keyword_count(text: &str) -> usize {
    let sure = KEYWORDS.iter().filter(|keyword| !keyword.near);
    sure.map(|keyword| keyword.words.find_iter(text).count())
        .sum()
}

/// The words of `text` that name a break or a day without class.
pub(super) fn break_phrase(text: &str) -> Option<&str> {
    let breaks = KEYWORDS
        .iter()
        .filter(|keyword| keyword.kind == ClaimKind::Break);
    breaks
        .filter_map(|keyword| keyword.words.find(text))
        .map(|found| found.as_str())
        .next()
}

/// "Fall 2026", "Winter term 2027", "Fall/Winter 2026-27", "2026 Fall", "Automne 2026",
/// "Wintersemester 2026/27", "2026年秋季", "2026—2027学年第二学期".
static STATED_TERM: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:(?-u:\b)(?:(?:fall|autumn|automne)\s*(?:/|-|–|&|and|et)\s*)?(?:fall|autumn|winter|spring|summer|automne|hiver|printemps)|été)",
        r"(?:\s+(?:term|semester|session|trimester|quarter))?\s+(?:19|20)\d{2}(?:\s?[-–/]\s?(?:20)?\d{2})?(?-u:\b)",
        r"|(?-u:\b)(?:19|20)\d{2}(?:\s?[-–—/]\s?(?:20)?\d{2})?\s+(?:fall|autumn|winter|spring|summer)(?-u:\b)|(?:19|20)\d{2}\s*年?\s*[秋冬春夏]季?",
        r"|(?-u:\b)(?:wintersemester|wise|sommersemester|sose)\s+(?:19|20)\d{2}(?:\s*/\s*(?:20)?\d{2})?(?-u:\b)",
        r"|(?:19|20)\d{2}\s*[-–—/]\s*(?:19|20)\d{2}\s*[学學]年\s*第[一二12][学學]期",
    ))
});

/// What may stand before a row's week or date: marks of a heading, a list or bold letters.
static MARKS: &str = r"\s*(?:#{1,6}\s+|[-*+•·]\s+)?(?:\*\*|__)?\s*";

/// A row that starts with a week token ("Week 3 (Sept 21)", "### Week 3 · September 21").
static ROW_WEEK_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:#{1,6}\s+)?(?:\*\*|__)?(?:(?:week|wk|semaine|sem\.|(?:semester|vorlesungs)?woche)\s*[-–—.:#]?\s*\d{1,2}(?-u:\b)|第\s*\d{1,2}\s*[周週])",
    )
});

/// A bare leading number.
static ROW_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^[^\S\t]*(\d{1,2})(?:\s|$|[.)|:\t])"));

/// A one-line header naming the week column, with other columns after a separator.
static HEADER_LINE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^\s*(?:week|wk|semaine|sem\.?|woche|周次|周|週)(?-u:\b)?\s*(?:\||\t|\s{2,}|,)\s*\S")
});

/// The line under a Markdown table's heading.
static TABLE_RULE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s*\|?\s*:?-{2,}:?\s*(?:\|\s*:?-{2,}:?\s*)*\|?\s*$"));

/// Whether a line is a row of the schedule by its own words: it starts with the week's number,
/// in a list with its date right after, or with its date and then the number.
fn is_week_row(line: &str, listed: bool, order: Option<NumericOrder>) -> bool {
    static LISTED: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*[-*+•·]\s+"));
    if ROW_WEEK_TOKEN.is_match(line) {
        return true;
    }
    let dates = dates_in(line, order);
    let first = dates.first();
    if let Some(mark) = LISTED.find(line)
        && ROW_WEEK_TOKEN.is_match(&line[mark.end()..])
    {
        // The list's other rows may have no date.
        return listed || first.is_some_and(|date| wording::is_after_number(line, date));
    }
    first.is_some_and(|date| wording::is_before_number(line, date))
}

/// Whether nothing but marks stands before a date.
fn opens_with(line: &str, date: &DateMention) -> bool {
    static OPENING: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^{MARKS}$")));
    OPENING.is_match(&line[..date.range.start])
}

/// Whether a line names the week column and others after it.
pub(super) fn heads_columns(line: &str) -> bool {
    HEADER_LINE.is_match(line)
}

/// The terms a text states ("Fall 2026").
pub(super) fn stated_terms(text: &str) -> impl Iterator<Item = &str> {
    STATED_TERM.find_iter(text).map(|found| found.as_str())
}

/// Scan `sources` (keyed by the handle the claims will name, e.g. the material id).
pub fn scan(sources: &HashMap<String, SourceMaterial>) -> CalendarExtraction {
    let mut claims: Vec<ExtractedClaim> = Vec::new();
    let mut weeks: Vec<ExtractedWeek> = Vec::new();
    let mut stated_term = StatedTerm::default();
    let mut keys: Vec<&String> = sources.keys().collect();
    keys.sort();
    for key in keys {
        let source = &sources[key];
        let all_text = all_text(source);
        let order = numeric_order(&all_text);
        if stated_term.text.is_none()
            && let Some(found) = STATED_TERM.find(&all_text)
        {
            stated_term = StatedTerm {
                text: Some(found.as_str().to_string()),
                quote: Some(found.as_str().to_string()),
                source: Some(key.clone()),
            };
        }
        for part in &source.parts {
            // Normalised first: a month name may be broken at a line end.
            let text = normalise(&part.text);
            let lines: Vec<&str> = text.lines().collect();
            let mut index = 0;
            let mut header: Option<String> = None;
            // Within a list of weeks, each with its date: a break's item has no number.
            let mut listed = false;
            // The number of the last row below `header`.
            let mut above: Option<u32> = None;
            let starts = block_starts(&lines);
            let [tabs, bars] = ['\t', '|'].map(|border| goes_on_with(&lines, border));
            // The last block with a label, and whether its dates come first.
            let mut block = (usize::MAX, false);
            let mut rows = Rows {
                order,
                source: key,
                weeks: &mut weeks,
                claims: &mut claims,
            };
            while index < lines.len() {
                let row = wording::row_of(lines[index]);
                let line = row.trim_start();
                // A one-cell-per-line table: "Week" among its other header cells.
                if let Some((header_cells, cells)) = cell_table(&lines, index, order) {
                    index += header_cells.len();
                    for row in cells {
                        rows.push(&row.join("\n"), Some(&header_cells.join("\n")));
                        index += row.len();
                    }
                    continue;
                }
                let names_break = || wording::names_break(line) == Some(true);
                let opens_with_date = || {
                    let dates = dates_in(line, order);
                    dates.first().is_some_and(|date| opens_with(line, date))
                };
                if line.is_empty() {
                    header = None;
                    listed = false;
                } else if TABLE_RULE.is_match(line) {
                    // Still the same table.
                } else if HEADER_LINE.is_match(line)
                    || heads_rows(&lines, index, order)
                    || heads_table(&lines, index)
                {
                    (header, above) = (Some(row.to_string()), None);
                } else if is_week_row(line, listed, order) {
                    above = rows.push(row, None).or(above);
                    listed = true;
                } else if header
                    .as_deref()
                    .is_some_and(|header| row_number(row, header).is_some())
                {
                    above = rows.push(row, header.as_deref()).or(above);
                } else if (header.is_some() || listed && opens_with_date()) && names_break() {
                    rows.push_break(row, header.as_deref());
                } else {
                    // The week's second class ("", "Sept 10", "Ash") or a unit's name in a row of
                    // its own: the table goes on while rows with its heading's borders follow.
                    header = header.filter(|header| {
                        let borders = if header.contains('|') { &bars } else { &tabs };
                        borders[index] && !wording::heads_another_table(row, header)
                    });
                    // "First lecture" / "Tuesday, September 8": a label and its date.
                    if let Some(date) = lines.get(index + 1).map(|next| next.trim())
                        && is_label(line, order)
                        && wording::is_date_cell(date, order)
                        && {
                            let start = starts[index];
                            if block.0 != start {
                                block = (start, dates_first(&lines[start..], order));
                            }
                            !block.1
                        }
                    {
                        let text = format!("{line} {date}");
                        rows.claims.extend(line_claims(&text, order, key));
                        index += 2;
                        continue;
                    }
                    // Running text that the page cut into lines is one line again.
                    let starts_row = |line: &str| {
                        let first = line.chars().find(|c| c.is_alphabetic());
                        !first.is_some_and(char::is_lowercase)
                            && (HEADER_LINE.is_match(line)
                                || wording::is_week_heading(line)
                                || ROW_WEEK_TOKEN.is_match(line))
                    };
                    let count = wording::wrapped(&lines[index..], starts_row);
                    if let Some((header, week)) = header.as_deref().zip(above) {
                        for line in &lines[index..index + count] {
                            rows.push_second(wording::row_below(line), week, header);
                        }
                    }
                    let text: Vec<&str> = lines[index..index + count]
                        .iter()
                        .map(|l| l.trim())
                        .collect();
                    let (cut, text) = (text.join("\n"), text.join(" "));
                    let mut began = false;
                    for sentence in wording::sentences(&text) {
                        let at = sentence.as_ptr() as usize - text.as_ptr() as usize;
                        let claims = claims_after(
                            began,
                            (sentence, &cut[at..at + sentence.len()]),
                            order,
                            key,
                        );
                        // (And no more: "… and our first field trip is on September 19.")
                        let first = |claim: &ExtractedClaim| claim.kind == ClaimKind::FirstClass;
                        began = matches!(&claims[..], [claim] if first(claim))
                            && dates_in(sentence, order).len() == 1;
                        rows.claims.extend(claims);
                        rows.claims.extend(stated_breaks(sentence, order, key));
                    }
                    index += count;
                    continue;
                }
                index += 1;
            }
        }
    }
    leave_out_the_schools(&mut claims, sources);
    leave_out_the_parts(&mut claims, sources);
    leave_out_no_final_exam(&mut claims, sources);
    for key in sources.keys().collect::<BTreeSet<_>>() {
        claims.extend(new_exam_days(&sources[key], key));
    }
    // "No seminar on October 14" beside lectures of their own: which class is off isn't said.
    if sources
        .values()
        .map(all_text)
        .any(|text| forms::has_lectures(&text))
    {
        claims.retain(|claim| {
            claim.kind != ClaimKind::Break || !forms::is_only_no_seminar(&claim.quote)
        });
    }
    dedupe(&mut claims);
    let not_found = not_found(&claims, &weeks);
    CalendarExtraction {
        stated_term,
        claims,
        weeks,
        not_found,
    }
}

/// First and last classes of a part of the course only: "The module ends on October 9" where the
/// course has several, "we meet again on November 2" after a break in the same half.
fn leave_out_the_parts(
    claims: &mut Vec<ExtractedClaim>,
    sources: &HashMap<String, SourceMaterial>,
) {
    /// "Reprise : 20 janvier" under "Second semestre", not a concert's or an exam's.
    static SECOND_HALF: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:second|deuxi[èe]me|2e)\s+(?:semestre|session|moiti[ée])|semestre\s+d['’]hiver",
        )
    });
    // Each text's own answer: whether it has several units, and a second half.
    let mut parts: HashMap<String, (bool, bool)> = HashMap::new();
    let ends: Vec<PartialDate> = claims
        .iter()
        .filter(|claim| claim.kind == ClaimKind::LastClass)
        .filter_map(claimed_day)
        .collect();
    claims.retain(|claim| match claim.kind {
        ClaimKind::FirstClass | ClaimKind::LastClass => {
            let (units, halves) = *parts.entry(claim.source.clone()).or_insert_with(|| {
                let text = sources.get(&claim.source).map(all_text).unwrap_or_default();
                (forms::has_units(&text), SECOND_HALF.is_match(&text))
            });
            let only_resumes = claim.label.eq_ignore_ascii_case("reprise");
            let after_the_first_half = || {
                let Some(day) = claimed_day(claim) else {
                    return true;
                };
                let before = |end: &PartialDate| days_to(end, &day);
                let mut gaps = ends.iter().filter_map(before);
                gaps.any(|days| (7..=MAX_WINTER_DAYS).contains(&days))
            };
            !(units && forms::names_unit(&claim.label))
                && (halves || !only_resumes)
                && (claim.kind == ClaimKind::LastClass
                    || !GO_ON.is_match(&claim.label)
                    || after_the_first_half())
        }
        _ => true,
    });
}

fn claimed_day(claim: &ExtractedClaim) -> Option<PartialDate> {
    let (year, month, day) = parse_claimed(&claim.date)?;
    Some(PartialDate {
        year,
        month,
        day,
        weekday: None,
    })
}

/// A material that says there is no final exam has no date for one, unless it plainly gives one
/// in another sentence. (Then the student sees both: `Facts::no_final_exam`.)
fn leave_out_no_final_exam(
    claims: &mut Vec<ExtractedClaim>,
    sources: &HashMap<String, SourceMaterial>,
) {
    // Each text that says so, once.
    let mut none: HashMap<String, Option<String>> = HashMap::new();
    claims.retain(|claim| {
        if claim.kind != ClaimKind::FinalExam {
            return true;
        }
        // (`new_exam_days` reads what such a sentence says after it.)
        if exam_days::cancelled_in(&claim.quote).is_some() {
            return false;
        }
        let denial = none.entry(claim.source.clone()).or_insert_with(|| {
            let text = sources.get(&claim.source).map(all_text).unwrap_or_default();
            Some(normalise(&text)).filter(|text| forms::says_no_final_exam(text))
        });
        denial.as_deref().is_none_or(|text| {
            let same_sentence = text.find(&claim.quote).is_some_and(|at| {
                let from = text[..at].rfind(['.', '\n', '!', '?', '。']).unwrap_or(0);
                forms::says_no_final_exam(&text[from..at + claim.quote.len()])
            });
            !same_sentence && forms::names_final_exam(&claim.quote, None)
        })
    });
}

/// The new day of a final exam that the material cancels in the sentence before: "It will be held on
/// December 16 instead."
fn new_exam_days(source: &SourceMaterial, key: &str) -> Vec<ExtractedClaim> {
    let text = normalise(&all_text(source));
    let order = numeric_order(&text);
    let mut out = Vec::new();
    for new in exam_days::new_days(&text) {
        let mentions = dates_in(&new.words, order);
        for claim in line_claims(&new.said, order, key) {
            let is_its = |mention: &&DateMention| date_text(&mention.start) == claim.date;
            let Some(day) = mentions.iter().rev().find(is_its) else {
                continue;
            };
            // (Whose course it is of isn't known here.)
            let on = chrono::NaiveDate::from_ymd_opt(2000, day.start.month, day.start.day);
            let is_plain = on.is_some_and(|on| exam_days::says_its_day(&new.said, on, |_| true));
            let quote = quote_around(&new.words, 0, day.range.end);
            let quote = quote.filter(|_| claim.kind == ClaimKind::FinalExam && is_plain);
            out.extend(quote.map(|quote| ExtractedClaim { quote, ..claim }));
        }
    }
    out
}

/// The sources without the outlines of an earlier year: a course's folder may still hold last
/// year's.
pub(super) fn without_earlier_years(
    sources: &HashMap<String, SourceMaterial>,
    ctx: &ValidationContext,
) -> HashMap<String, SourceMaterial> {
    sources
        .iter()
        .filter(|(_, source)| !is_earlier_outline(source, ctx))
        .map(|(key, source)| (key.clone(), source.clone()))
        .collect()
}

/// "The university's last day of classes is April 6", "fall classes begin": dates for every
/// course. They don't count where the course names its own, inside them; on the same day they
/// confirm it.
fn leave_out_the_schools(
    claims: &mut Vec<ExtractedClaim>,
    sources: &HashMap<String, SourceMaterial>,
) {
    // "Demo College, Fall 2026: first class September 9" is the course's; "University: classes
    // begin" isn't.
    static NAME: LazyLock<Regex> = LazyLock::new(|| regex(r"^.*[:：—|]"));
    static BARE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^\W*(?:(?:the|la|le)\s+|l['’])?\w+(?:['’]s)?(?:\s+calendar)?\W*$")
    });
    let mut orders: HashMap<&str, Option<NumericOrder>> = HashMap::new();
    for claim in claims.iter() {
        let order = || numeric_order(&sources.get(&claim.source).map(all_text).unwrap_or_default());
        orders.entry(&claim.source).or_insert_with(order);
    }
    let dates = |claim: &ExtractedClaim| dates_in(&claim.quote, orders[claim.source.as_str()]);
    let schools = |claim: &ExtractedClaim| {
        // (The quote of a long line may be cut to the part without the words.)
        let Some(at) = claim.quote.find(&claim.label) else {
            return false;
        };
        // The words themselves, with the season right before them.
        let from = claim.quote[..at].char_indices().rev().nth(7);
        let named = &claim.quote[from.map_or(0, |(from, _)| from)..at + claim.label.len()];
        let near = claim.quote[..at].char_indices().rev().nth(SCHOOL_REACH);
        let before = &claim.quote[near.map_or(0, |(from, _)| from)..at];
        let before = match NAME.find(before) {
            Some(name) if !BARE.is_match(name.as_str()) => &before[name.end()..],
            _ => before,
        };
        // "Début des cours à l'Université : 31 août".
        let words = at + claim.label.len();
        let dates = dates(claim);
        let next = dates.iter().find(|date| date.range.start >= words);
        let after = next.map_or("", |date| &claim.quote[words..date.range.start]);
        SCHOOL.is_match(before) || SCHOOL.is_match(after) || forms::is_for_every_course(named)
    };
    // "The first session in the computer lab" isn't the course's first class.
    let plain = |claim: &&ExtractedClaim| {
        let days = forms::class_days(&claim.quote, &dates(claim));
        let last = claim.kind == ClaimKind::LastClass;
        let mut days = days.iter().filter(|day| day.clear && day.last == last);
        days.any(|day| date_text(&day.on) == claim.date)
    };
    let own: Vec<(ClaimKind, PartialDate)> = claims
        .iter()
        .filter(|claim| !schools(claim))
        .filter(plain)
        .filter_map(|claim| Some((claim.kind, claimed_day(claim)?)))
        .collect();
    let left: Vec<bool> = claims
        .iter()
        .map(|claim| {
            let Some(all) = claimed_day(claim) else {
                return true;
            };
            let around = |(kind, own): &(ClaimKind, PartialDate)| {
                let days = match kind {
                    ClaimKind::FirstClass => days_to(&all, own),
                    ClaimKind::LastClass => days_to(own, &all),
                    _ => None,
                };
                *kind == claim.kind && days.is_some_and(|days| (1..MIN_TERM_DAYS).contains(&days))
            };
            !(schools(claim) && own.iter().any(around))
        })
        .collect();
    let mut left = left.into_iter();
    claims.retain(|_| left.next().unwrap_or(true));
}

/// What one text gives, whatever material it is of.
fn scan_text(parts: &[TextPart]) -> CalendarExtraction {
    scan(&HashMap::from([(String::new(), text_alone(parts))]))
}

fn text_alone(parts: &[TextPart]) -> SourceMaterial {
    SourceMaterial {
        material_id: String::new(),
        title: String::new(),
        url: None,
        published_at: None,
        parts: parts.to_vec(),
    }
}

/// A kind of date that the scan finds in a text. Of announcements, the newest with each of these
/// is read (`candidates::announcement_ids`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FoundDate {
    FirstClass,
    LastClass,
    WeekOff,
    ExamPeriod,
    /// Or that there is none.
    FinalExam,
    /// Less than a week without class.
    DayOff,
    /// The term's dates, or a row of a schedule.
    Other,
}

/// What the scan takes from a text that a calendar can use: dates of the course or of one of its
/// weeks, or a week off by its number ("Week 8: no class"). "Week 4: Rivers" is neither.
pub(super) fn found_dates(parts: &[TextPart]) -> BTreeSet<FoundDate> {
    let found = scan_text(parts);
    let says_when = |row: &ExtractedWeek| row.starts_on.is_some() || row.kind != WeekKind::Teaching;
    let order = numeric_order(&all_text(&text_alone(parts)));
    let is_week = |claim: &ExtractedClaim| {
        let weeks = stated_breaks(&claim.quote, order, "");
        weeks.iter().any(|week| week.date == claim.date)
    };
    let kind = |claim: &ExtractedClaim| match claim.kind {
        ClaimKind::FirstClass => FoundDate::FirstClass,
        ClaimKind::LastClass => FoundDate::LastClass,
        ClaimKind::Break if is_week(claim) => FoundDate::WeekOff,
        ClaimKind::Break => FoundDate::DayOff,
        ClaimKind::ExamPeriod => FoundDate::ExamPeriod,
        ClaimKind::FinalExam => FoundDate::FinalExam,
        ClaimKind::TermStart | ClaimKind::TermEnd => FoundDate::Other,
    };
    let rows = found.weeks.iter().filter(|row| says_when(row));
    let rows = rows.map(|_| FoundDate::Other);
    // (It takes the place of the one that gave its day.)
    let no_exam = exam_days::says_none(&normalise(&all_text(&text_alone(parts))));
    let no_exam = no_exam.then_some(FoundDate::FinalExam);
    let dates = found.claims.iter().map(kind).chain(rows);
    dates.chain(no_exam).collect()
}

/// How many weeks of a schedule with dates of their own a text has.
pub(super) fn dated_weeks(parts: &[TextPart], is_near: impl Fn(i32) -> bool) -> usize {
    let found = scan_text(parts);
    // ("2026-09-08" or "09-08": `date_text`)
    let year = |date: &str| date.get(..4)?.parse::<i32>().ok();
    let dated = found.weeks.iter().filter(|row| {
        let date = row.starts_on.as_deref();
        date.is_some_and(|date| year(date).is_none_or(&is_near))
    });
    dated.map(|row| row.week).collect::<BTreeSet<_>>().len()
}

/// What the materials state in plain words, as a second look at another reader's answer: fewer
/// claims than the scan's, and surer. The first and last classes with the date right after the
/// keyword and at most small words in between ("Classes begin on Tuesday, September 8", "Last
/// class: Dec 1"); breaks of a week or more ("Reading week: October 26 to 30"); and the rows of
/// the schedule.
pub fn plain_statements(sources: &HashMap<String, SourceMaterial>) -> CalendarExtraction {
    let mut extraction = scan(sources);
    extraction.claims.retain(|claim| {
        if claim.kind == ClaimKind::Break {
            let order = sources
                .get(&claim.source)
                .and_then(|source| numeric_order(&all_text(source)));
            let sure = stated_breaks(&claim.quote, order, &claim.source);
            return sure.iter().any(|sure| sure.date == claim.date);
        }
        if !matches!(claim.kind, ClaimKind::FirstClass | ClaimKind::LastClass) {
            return false;
        }
        // The quote is normalised text, so positions in it are the scan's own.
        let Some(after) = claim
            .quote
            .find(&claim.label)
            .map(|at| at + claim.label.len())
        else {
            return false;
        };
        let order = sources
            .get(&claim.source)
            .and_then(|source| numeric_order(&all_text(source)));
        // "The university's last day of classes" isn't the course's.
        let before = &claim.quote[..after];
        !SCHOOL.is_match(before)
            && dates_in(&claim.quote, order)
                .iter()
                .find(|mention| mention.range.start >= after)
                .is_some_and(|mention| {
                    date_text(&mention.start) == claim.date
                        && only_small_words(&claim.quote[after..mention.range.start])
                })
    });
    extraction
}

/// Words for the whole school.
static SCHOOL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:universit|college|school|campus|faculty|hochschule|c[ée]gep)|[学學]校|全校|校[历曆]",
    )
});

pub(super) fn all_text(source: &SourceMaterial) -> String {
    let parts: Vec<&str> = source.parts.iter().map(|p| p.text.as_str()).collect();
    parts.join("\n")
}

/// Whether the line at `index` heads a table whose columns can't be told apart ("Week
/// Wednesday Topic"): it has no number, and the next line starts with one and a date.
pub(super) fn heads_rows(lines: &[&str], index: usize, order: Option<NumericOrder>) -> bool {
    static WEEK_FIRST: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)^\s*(?:week|wk|semaine|sem\.?|周次|周|週)(?-u:\b)?[^\d]*$"));
    let next = lines.get(index + 1).copied().unwrap_or_default();
    WEEK_FIRST.is_match(lines[index])
        && ROW_NUMBER.is_match(next)
        && dates_in(next, order)
            .iter()
            .any(|date| wording::is_after_number(next, date))
}

/// The one-cell-per-line table that starts at `index` ("Week", or "Days" and then "Week"): the
/// cells of its header, and of each row.
pub(super) fn cell_table<'a>(
    lines: &[&'a str],
    index: usize,
    order: Option<NumericOrder>,
) -> Option<(Vec<&'a str>, Vec<Vec<&'a str>>)> {
    let header = cell_header(lines, index, order)?;
    let cells = &lines[index + header.len()..];
    let blank = cells.iter().position(|cell| cell.trim().is_empty());
    let rows = cell_rows(&cells[..blank.unwrap_or(cells.len())], &header, order);
    Some((header, rows))
}

/// Whether the line at `index` heads a table whose week column isn't the first, or whose cells
/// stand between bars: the next row has a number in that column. Rows that come before the first
/// week ("Part I: Earth") may stand between the two.
fn heads_table(lines: &[&str], index: usize) -> bool {
    let line = lines[index];
    let Some(headings) = wording::table_heading(line) else {
        return false;
    };
    let mut rows = lines[index + 1..]
        .iter()
        .filter(|l| !TABLE_RULE.is_match(l))
        .skip_while(|row| wording::comes_before_weeks(row, &headings));
    rows.next()
        .is_some_and(|row| wording::week_cell(row, Some(&headings)).is_some())
}

/// For each line, whether it or one below it in its block has this `border` between cells.
fn goes_on_with(lines: &[&str], border: char) -> Vec<bool> {
    let mut goes_on = vec![false; lines.len()];
    let mut below = false;
    for (at, line) in lines.iter().enumerate().rev() {
        below = !line.trim().is_empty() && (below || line.contains(border));
        goes_on[at] = below;
    }
    goes_on
}

/// The week's number that a table's row has in its column for it; a bare number at its start
/// where that column is the first one.
fn row_number(row: &str, header: &str) -> Option<u32> {
    let headings = wording::headings(header);
    let in_column = wording::week_cell(row, headings.as_deref());
    let first = headings
        .as_deref()
        .and_then(wording::week_column)
        .unwrap_or(0)
        == 0;
    in_column.or_else(|| ROW_NUMBER.captures(row).filter(|_| first)?[1].parse().ok())
}

/// For each line, where its block starts: after a blank line, or at a heading over dates.
fn block_starts(lines: &[&str]) -> Vec<usize> {
    let mut start = 0;
    let of = |(index, line): (usize, &&str)| {
        if line.trim().is_empty() {
            start = index + 1;
        } else if wording::is_days_column(line) {
            start = index;
        }
        start
    };
    lines.iter().enumerate().map(of).collect()
}

/// Whether the dates of a block stand before their events ("October 14" / "Film night" / "No
/// class"): its first date comes before its first label. Then a label's date isn't the next one.
fn dates_first(block: &[&str], order: Option<NumericOrder>) -> bool {
    let mut lines = block.iter().map(|line| line.trim());
    lines
        .find_map(|line| match wording::is_date_cell(line, order) {
            true => Some(true),
            false => is_label(line, order).then_some(false),
        })
        .unwrap_or(false)
}

/// A short line that only says what the date on the next one is.
fn is_label(line: &str, order: Option<NumericOrder>) -> bool {
    line.chars().count() <= MAX_LABEL_LINE_CHARS
        && KEYWORDS.iter().any(|keyword| keyword.words.is_match(line))
        && dates_in(line, order).is_empty()
}

/// The header of a one-cell-per-line table starting at `index` ("Week", or "Days" and then
/// "Week"): its cells, when rows follow.
fn cell_header<'a>(
    lines: &[&'a str],
    index: usize,
    order: Option<NumericOrder>,
) -> Option<Vec<&'a str>> {
    let mut cells = Vec::new();
    for line in lines.iter().skip(index).take(MAX_HEADER_CELLS + 1) {
        let cell = line.trim();
        if cell.is_empty()
            || wording::is_date_cell(cell, order)
            || wording::cell_number(cell).is_some()
            || cell.chars().count() > MAX_HEADER_CELL_CHARS
        {
            break;
        }
        cells.push(cell);
    }
    let row = |at: usize| lines.get(index + cells.len() + at).map(|cell| cell.trim());
    let numbered = |cell: Option<&str>| cell.is_some_and(|c| wording::cell_number(c).is_some());
    let is_header = match cells
        .iter()
        .position(|cell| wording::is_week_heading(cell))?
    {
        0 => numbered(row(0)),
        // The weeks' days first.
        1 => {
            wording::is_date_heading(cells[0])
                && row(0).is_some_and(|cell| wording::is_date_cell(cell, order))
                && numbered(row(1))
        }
        _ => false,
    };
    (cells.len() >= 2 && is_header).then_some(cells)
}

/// The rows of a one-cell-per-line table under `header`.
fn cell_rows<'a>(
    lines: &[&'a str],
    header: &[&str],
    order: Option<NumericOrder>,
) -> Vec<Vec<&'a str>> {
    if wording::is_week_heading(header[0]) {
        return numbered_rows(lines, header.len(), order);
    }
    // Each row starts with its dates, then the week's number, or a break's words.
    let starts: Vec<usize> = (0..lines.len())
        .filter(|at| {
            let next = lines
                .get(at + 1)
                .map(|cell| cell.trim())
                .unwrap_or_default();
            wording::is_date_cell(lines[*at].trim(), order)
                && (wording::cell_number(next).is_some()
                    || matches!(next, "-" | "–" | "—" | "*")
                    || wording::names_break(next) == Some(true))
        })
        .collect();
    let ends = starts.iter().skip(1).copied().chain([lines.len()]);
    let mut rows = Vec::new();
    for (start, end) in starts.iter().zip(ends) {
        let full = end.min(start + header.len());
        rows.push(lines[*start..full].to_vec());
        // Cells that belong to no row: the table isn't read further.
        if full < end {
            break;
        }
    }
    rows
}

/// The rows of a one-cell-per-line table that start with their week's number. A row may have
/// fewer cells than the heading (empty or joined ones are left out), and a break's row may have
/// no number: the next number in the count shows where a row ends.
fn numbered_rows<'a>(
    lines: &[&'a str],
    columns: usize,
    order: Option<NumericOrder>,
) -> Vec<Vec<&'a str>> {
    let number = |at: usize| wording::cell_number(lines.get(at)?).filter(|n| *n <= MAX_ROW_WEEK);
    let no_number = |at: usize| {
        let cell = lines.get(at).map(|cell| cell.trim()).unwrap_or_default();
        matches!(cell, "-" | "–" | "—" | "*") || wording::is_date_cell(cell, order)
    };
    let names_break =
        |from: usize, to: usize| wording::names_break(&lines[from..to].join("\n")) == Some(true);
    let mut rows = Vec::new();
    let mut at = 0;
    let mut last: Option<u32> = None;
    while at < lines.len() {
        let own = number(at);
        let follows = |next: u32| match own.or(last) {
            Some(week) => next == week || next == week + 1 || next == week + 2 || next <= 1,
            None => true,
        };
        let goes_on =
            |next: &usize| number(*next).is_some_and(|n| Some(n) == own.or(last).map(|w| w + 1));
        let full = at + columns;
        let is_full = own.is_some() && number(full).is_some_and(follows);
        let end = if is_full {
            full
        } else {
            (at + 1..lines.len().min(at + 2 * columns + 1))
                .find(goes_on)
                .unwrap_or(if own.is_some() { full } else { lines.len() })
                .min(lines.len())
        };
        // A break's row without a number, alone or after a numbered one.
        let from = if own.is_some() { at + 2 } else { at };
        // (It starts after a full row, else with its dash, else with its first date.)
        // Only after a full row with its own words: "Reading week | October 27" could be the last
        // cells of the row above. Where they name a whole week, its other cells don't matter.
        let is_named = |at: usize| {
            let next = lines.get(at + 1).map(|cell| cell.trim());
            let is_week = end <= at + columns && wording::break_week(lines[at]).is_some();
            (own.is_none() || at == full)
                && next.is_some_and(|cell| wording::is_date_cell(cell, order))
                && (is_week || names_break(at, end))
        };
        let is_dash = |at: &usize| matches!(lines[*at].trim(), "-" | "–" | "—" | "*");
        let starts = (from..end).filter(|at| own.is_some() && *at == full);
        let mut starts = starts.chain((from..end).filter(is_dash)).chain(from..end);
        let loose =
            starts.find(|start| no_number(*start) && names_break(*start, end) || is_named(*start));
        match (own, loose) {
            (None, Some(start)) if start == at => {}
            (None, _) => break,
            (Some(_), Some(start)) => rows.push(lines[at..start].to_vec()),
            (Some(_), None) => rows.push(lines[at..end.min(full)].to_vec()),
        }
        match loose {
            Some(start) => rows.push(lines[start..end].to_vec()),
            // Cells that belong to no row: the table isn't read further.
            None if end > full => break,
            None => {}
        }
        last = own.or(last);
        at = end;
    }
    rows
}

/// Where the schedule rows of one material go.
struct Rows<'a> {
    order: Option<NumericOrder>,
    source: &'a str,
    weeks: &'a mut Vec<ExtractedWeek>,
    claims: &'a mut Vec<ExtractedClaim>,
}

impl Rows<'_> {
    /// One schedule row (and any keyword claims on it); a table's cells may be one a line. The
    /// number of its week, if it is a row of one.
    fn push(&mut self, cells: &str, header: Option<&str>) -> Option<u32> {
        let row = cells.trim().replace('\n', " ");
        let headings = header.and_then(wording::headings);
        if headings.as_deref().is_some_and(wording::lists_work) {
            self.claims
                .extend(line_claims(&row, self.order, self.source));
            return None;
        }
        let own = header.and_then(|header| row_number(cells, header));
        // "3 | Sept 22 | Quiz 1 (week 1)": a week named later in the row isn't its own.
        let opening = wording::row_number(&row, None);
        let token = opening.or_else(|| week_number(&row).filter(|_| own.is_none()));
        let Some(week) = token.or(own) else {
            self.push_break(cells, header);
            return None;
        };
        let mut claims = line_claims(&row, self.order, self.source);
        let own = wording::week_dates(cells, headings.as_deref(), self.order);
        let names_break = wording::names_break(cells) == Some(true)
            && !wording::calls_off_a_part(cells, headings.as_deref(), self.order);
        let kind = if names_break || wording::names_week_off(cells, self.order) {
            WeekKind::Break
        } else if claims.iter().any(is_exam) {
            WeekKind::Exam
        } else {
            WeekKind::Teaching
        };
        // "Week 2 | Sep 7–11 | … | Monday: no class": the row's own days are no break.
        let own: Vec<String> = own
            .dates
            .iter()
            .map(|date| date_text(&date.start))
            .collect();
        claims.retain(|claim| {
            kind == WeekKind::Break || claim.kind != ClaimKind::Break || !own.contains(&claim.date)
        });
        let header = header.filter(|_| token.is_none());
        let is_added = week <= MAX_ROW_WEEK && self.add(cells, week, kind, header);
        if is_added {
            self.claims.extend(claims);
        }
        is_added.then_some(week)
    }

    /// A dated row below one of `week` that has no number: the week's second class, perhaps
    /// (`validate` looks whether it is in that week).
    fn push_second(&mut self, cells: &str, week: u32, header: &str) {
        let headings = wording::headings(header);
        if !wording::is_dated_without_number(cells, headings.as_deref(), self.order) {
            return;
        }
        let row = cells.trim().replace('\n', " ");
        let claims = line_claims(&row, self.order, self.source);
        let kind = match claims.iter().any(is_exam) {
            true => WeekKind::Exam,
            false => WeekKind::Teaching,
        };
        if self.add(cells, week, kind, Some(header))
            && let Some(row) = self.weeks.last_mut()
        {
            row.carried = true;
        }
    }

    /// A break's row without a week number.
    fn push_break(&mut self, cells: &str, header: Option<&str>) {
        let row = cells.trim().replace('\n', " ");
        if self.add(cells, 0, WeekKind::Break, header) {
            self.claims
                .extend(line_claims(&row, self.order, self.source));
        }
    }

    fn add(&mut self, cells: &str, week: u32, kind: WeekKind, header: Option<&str>) -> bool {
        let quote = first_words(&cells.trim().replace('\n', " ")).to_string();
        if quote.chars().count() < MIN_QUOTE_CHARS {
            return false;
        }
        let headings = header.and_then(wording::headings);
        let dates = wording::week_dates(cells, headings.as_deref(), self.order).dates;
        self.weeks.push(ExtractedWeek {
            week: i64::from(week),
            starts_on: dates.first().map(|mention| date_text(&mention.start)),
            kind,
            topic: None,
            quote,
            header_quote: header.map(|header| header.replace('\n', " ")),
            source: self.source.to_string(),
            carried: false,
        });
        true
    }
}

fn is_exam(claim: &ExtractedClaim) -> bool {
    matches!(claim.kind, ClaimKind::ExamPeriod | ClaimKind::FinalExam)
}

/// A row as it is quoted: whole, or as many of its first words as a quote may have.
fn first_words(row: &str) -> &str {
    let Some((most, _)) = row.char_indices().nth(MAX_QUOTE_CHARS) else {
        return row;
    };
    let end = row[..most].rfind(char::is_whitespace).unwrap_or(most);
    row[..end].trim_end()
}

/// The breaks of a week or more that a sentence states.
fn stated_breaks(sentence: &str, order: Option<NumericOrder>, source: &str) -> Vec<ExtractedClaim> {
    let mentions = dates_in(sentence, order);
    // A range this long is a term's, not a break's.
    let long_enough = |mention: &DateMention| {
        let Some(end) = &mention.end else { return true };
        days_to(&mention.start, end).is_some_and(|days| (2..=MAX_BREAK_DAYS).contains(&days))
    };
    let stated = mentions.iter().filter(|mention| {
        long_enough(mention) && wording::is_breaks_date(sentence, mention, &mentions)
    });
    let claims = stated.filter_map(|mention| {
        let label = name_of_week_off(sentence, mention)
            .or_else(|| break_phrase(sentence))
            .or_else(|| wording::break_week(sentence));
        Some(ExtractedClaim {
            kind: ClaimKind::Break,
            date: date_text(&mention.start),
            end_date: mention.end.as_ref().map(date_text),
            label: label.unwrap_or_default().to_string(),
            quote: quote_around(sentence, mention.range.start, mention.range.end)?,
            source: source.to_string(),
        })
    });
    claims.collect()
}

/// The name of a break that takes the whole week: "Term break: October 19–23, no classes" keeps
/// it, and so does "No classes October 19–23 (reading week)".
fn name_of_week_off<'a>(line: &'a str, mention: &DateMention) -> Option<&'a str> {
    let takes_week = mention.end.is_some() || wording::is_week_of(line, mention);
    wording::break_week(line).filter(|_| takes_week)
}

/// The claims of one line: each keyword with its date.
fn line_claims(line: &str, order: Option<NumericOrder>, source: &str) -> Vec<ExtractedClaim> {
    claims_after(false, (line, line), order, source)
}

/// `line_claims` of a sentence, as one line and with its line ends; `began` when the one before
/// it says when the classes begin.
fn claims_after(
    began: bool,
    (line, cut): (&str, &str),
    order: Option<NumericOrder>,
    source: &str,
) -> Vec<ExtractedClaim> {
    let (line, cut) = (line.trim(), cut.trim());
    let mentions = dates_in(line, order);
    if mentions.is_empty() {
        return Vec::new();
    }
    // "The week after reading week" names no break.
    let own_words = wording::without_references(line);
    let mut keywords: Vec<(ClaimKind, std::ops::Range<usize>, bool)> = Vec::new();
    for keyword in KEYWORDS.iter() {
        for found in keyword.words.find_iter(&own_words) {
            // "final exam period" is the exam period, not a final exam.
            let covered = keywords
                .iter()
                .any(|(_, range, _)| range.start <= found.start() && found.end() <= range.end);
            let is_class = matches!(keyword.kind, ClaimKind::FirstClass | ClaimKind::LastClass);
            let of_another = || {
                GOES_ON.is_match(&line[found.end()..])
                    || forms::is_of_something_else(line, &found.range())
                    || forms::only_dates_a_cell(line, &found.range())
            };
            if !covered && !(is_class && of_another()) {
                keywords.push((keyword.kind, found.range(), keyword.near));
            }
        }
    }
    let named = |found: &regex::Match<'_>| {
        let mut all = keywords.iter();
        all.any(|(_, range, _)| range.start < found.end() && found.start() < range.end)
    };
    let ends: Vec<_> = THEN_ENDS
        .find_iter(line)
        .filter(|found| !named(found))
        .map(|found| (ClaimKind::LastClass, found.range(), true))
        .collect();
    let then: Vec<_> = ends.iter().map(|(_, range, _)| range.start).collect();
    keywords.extend(ends);
    keywords.sort_by_key(|(_, range, _)| range.start);
    let is_class = |kind: ClaimKind| matches!(kind, ClaimKind::FirstClass | ClaimKind::LastClass);
    let classes: Vec<(ClaimKind, usize)> = keywords
        .iter()
        .filter(|(kind, ..)| is_class(*kind))
        .map(|(kind, range, _)| (*kind, range.start))
        .collect();
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut out = term_claims(line, &mentions, source, &mut used);
    // The words that say when the classes begin, up to the end of their date.
    let mut beginning: Option<std::ops::Range<usize>> = None;
    for (kind, range, near) in keywords {
        let mut label = line[range.clone()].to_string();
        // "And finish on …" only after the first class; "the last one is on …" also right after
        // a sentence about it.
        if then.contains(&range.start) {
            let says_last = label.to_lowercase().contains("last");
            let from = match &beginning {
                Some(words) => words.end,
                None if began && says_last => 0,
                None => continue,
            };
            let between = line.get(from..range.start);
            if !between.is_some_and(forms::goes_to_the_end) {
                continue;
            }
            // With what it is the end of: "This unit begins on … and ends".
            if let Some(words) = &beginning {
                label = line[words.start..range.end].to_string();
            }
        }
        // A day on which something is due is no class and no break; a date past the words for
        // the last class isn't the first one's.
        let others = |m: &DateMention| {
            let between = range.end.min(m.range.end)..range.start.max(m.range.start);
            let mut classes = classes.iter();
            is_class(kind) && classes.any(|(other, at)| *other != kind && between.contains(at))
        };
        let exam_date = |m: &DateMention| forms::exam_date(cut, &range, &m.range);
        let is_clear =
            kind == ClaimKind::FinalExam && mentions.iter().any(|m| exam_date(m) == ExamDate::Own);
        let is_exams = |m: &DateMention| match kind {
            ClaimKind::FinalExam if is_clear => exam_date(m) == ExamDate::Own,
            ClaimKind::FinalExam => exam_date(m) != ExamDate::Other,
            // "Exams on October 13 and 14" are two days.
            ClaimKind::ExamPeriod => {
                matches!(exam_date(m), ExamDate::Own | ExamDate::Unclear)
                    && !wording::is_two_days(line, m)
            }
            _ => true,
        };
        let own = |m: &DateMention| {
            !wording::is_deadline_for(kind, line, m)
                && is_exams(m)
                && !others(m)
                && !(near
                    && kind == ClaimKind::LastClass
                    && forms::ends_with_work(&line[m.range.end..]))
                && (!near
                    || range.end <= m.range.start
                        && only_small_words(&line[range.end..m.range.start]))
        };
        let after = mentions.iter().enumerate().find(|(i, m)| {
            !used.contains(i)
                && own(m)
                && m.range.start >= range.end
                && m.range.start - range.end <= KEYWORD_REACH
        });
        // An exam's date isn't just any date before it.
        let is_exam = matches!(kind, ClaimKind::ExamPeriod | ClaimKind::FinalExam);
        // ("The course ends on December 14 with the final exam", "On December 14 we write it".)
        let is_exams_before = |between: &str| {
            static WITH: LazyLock<Regex> = LazyLock::new(|| {
                regex(
                    r"(?i)^[\s,]*(?:with|we\s+(?:will\s+)?(?:have|write|hold)|schreiben\s+wir\s+(?:die|eine|unsere))(?-u:\b)",
                )
            });
            only_small_words(&WITH.replace(between, ""))
        };
        let before = || {
            mentions.iter().enumerate().rev().find(|(i, m)| {
                !used.contains(i)
                    && own(m)
                    && m.range.end <= range.start
                    && range.start - m.range.end <= KEYWORD_REACH
                    && (!is_exam
                        || is_exams_before(&line[m.range.end..range.start])
                        || kind == ClaimKind::FinalExam
                            && forms::is_exams_day(line, &range, &m.range))
            })
        };
        let beside = mentions.iter().enumerate().rev().find(|(_, m)| {
            !near && m.range.end <= range.start && BESIDE.is_match(&line[m.range.end..range.start])
        });
        let goes_on = after.is_some_and(|(_, m)| only_small_words(&line[range.end..m.range.start]));
        let found = match beside {
            // Two names of one day: "No class on October 12 (Thanksgiving)".
            Some((index, _)) if !goes_on && used.contains(&index) => None,
            Some((index, mention)) if !goes_on && own(mention) => Some((index, mention)),
            _ => after.or_else(before),
        };
        let Some((index, mention)) = found else {
            continue;
        };
        let kind = match (kind, mention.end.is_some()) {
            (ClaimKind::ExamPeriod, false) => continue,
            // "Moved from December 1 to December 8": which of them is it?
            (ClaimKind::FirstClass | ClaimKind::LastClass, true) => continue,
            (ClaimKind::FinalExam, true) => ClaimKind::ExamPeriod,
            (kind, _) => kind,
        };
        // "No class on October 13 and 15", "Oct 13 and 15: no class": each day of the list.
        let listed = |pair: &&[DateMention]| {
            kind == ClaimKind::Break && wording::is_listed_after(line, &pair[1], &pair[0])
        };
        let rest = mentions[index..].windows(2).take_while(listed).count();
        let first = mentions[..=index].windows(2).rev().take_while(listed);
        let days = match kind {
            // "The oral part is on December 14 and the written part on December 16": the student
            // chooses, as between the days of two materials.
            ClaimKind::FinalExam => exam_days::days_of_parts(line, &mentions, index),
            _ => index - first.count()..index + rest + 1,
        };
        for (at, mention) in mentions.iter().enumerate() {
            let is_anothers = kind == ClaimKind::FinalExam
                && at != index
                && exam_days::is_anothers(&line[mention.range.end..]);
            if !days.contains(&at) || is_anothers {
                continue;
            }
            let Some(quote) = quote_around(
                line,
                range.start.min(mention.range.start),
                range.end.max(mention.range.end),
            ) else {
                continue;
            };
            used.insert(at);
            if kind == ClaimKind::FirstClass {
                let from = range.start.min(mention.range.start);
                beginning = Some(from..range.end.max(mention.range.end));
            }
            let name = match kind {
                ClaimKind::Break if wording::break_week(&label).is_none() => {
                    name_of_week_off(line, mention)
                }
                _ => None,
            };
            out.push(ExtractedClaim {
                kind,
                date: date_text(&mention.start),
                end_date: mention.end.as_ref().map(date_text),
                label: name.unwrap_or(&label).to_string(),
                quote,
                source: source.to_string(),
            });
        }
    }
    out
}

/// The first and the last class that words around the dates give: "Lectures run from September
/// 9 to December 9", "本课3月1日开始，6月18日结束".
fn term_claims(
    line: &str,
    mentions: &[DateMention],
    source: &str,
    used: &mut BTreeSet<usize>,
) -> Vec<ExtractedClaim> {
    let mut out = Vec::new();
    for (index, mention) in mentions.iter().enumerate() {
        let (before, after) = (&line[..mention.range.start], &line[mention.range.end..]);
        let term = mention.end.and_then(|end| {
            let long = days_to(&mention.start, &end).is_some_and(|days| days >= MIN_TERM_DAYS);
            let before = before.trim_end();
            let before = ["from", "du", "vom"]
                .iter()
                .find_map(|word| before.strip_suffix(word))
                .unwrap_or(before);
            // ("In the computer lab from October 14 to November 25" is a part of the course.)
            let whole = |found: &regex::Match<'_>| {
                forms::ends_there(after) && !forms::is_of_something_else(line, &found.range())
            };
            RUNS_FROM
                .find(before)
                .filter(|found| long && whole(found))
                .map(|found| (end, found.as_str().trim()))
        });
        let begins = |before: &str| COURSE_ZH.is_match(before);
        // Between the date before, which the course starts on, and this one.
        let then = index.checked_sub(1).is_some_and(|last| {
            let last = &mentions[last].range;
            let between = line.get(last.end..mention.range.start);
            begins(&line[..last.start]) && between.is_some_and(|words| THEN_ZH.is_match(words))
        });
        let label = term.map_or("", |(_, words)| words);
        let found = match term {
            Some((end, _)) => vec![
                (ClaimKind::FirstClass, mention.start),
                (ClaimKind::LastClass, end),
            ],
            None if mention.end.is_some() => continue,
            None if begins(before) && STARTS_AFTER.is_match(after) => {
                vec![(ClaimKind::FirstClass, mention.start)]
            }
            None if (then || begins(before)) && ENDS_AFTER.is_match(after) => {
                vec![(ClaimKind::LastClass, mention.start)]
            }
            None => continue,
        };
        let Some(quote) = quote_around(line, mention.range.start, mention.range.end) else {
            continue;
        };
        used.insert(index);
        out.extend(found.into_iter().map(|(kind, date)| ExtractedClaim {
            kind,
            date: date_text(&date),
            end_date: None,
            label: label.to_string(),
            quote: quote.clone(),
            source: source.to_string(),
        }));
    }
    out
}

/// The line, or the part of it around `start..end` (plus some context), as a quote of at most
/// `MAX_QUOTE_CHARS` characters; None when even the core is too long or too short.
fn quote_around(line: &str, start: usize, end: usize) -> Option<String> {
    let length = line.chars().count();
    if length <= MAX_QUOTE_CHARS {
        return (length >= MIN_QUOTE_CHARS).then(|| line.to_string());
    }
    let mut from = start.saturating_sub(QUOTE_CONTEXT);
    while !line.is_char_boundary(from) {
        from -= 1;
    }
    let mut to = (end + QUOTE_CONTEXT).min(line.len());
    while !line.is_char_boundary(to) {
        to += 1;
    }
    let quote = line[from..to].trim();
    let chars = quote.chars().count();
    (MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS)
        .contains(&chars)
        .then(|| quote.to_string())
        .or_else(|| {
            let core = line.get(start..end)?.trim();
            let chars = core.chars().count();
            (MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS)
                .contains(&chars)
                .then(|| core.to_string())
        })
}

/// "2026-09-08" or "09-08".
fn date_text(date: &PartialDate) -> String {
    match date.year {
        Some(year) => format!("{year:04}-{:02}-{:02}", date.month, date.day),
        None => format!("{:02}-{:02}", date.month, date.day),
    }
}

/// The same claim found twice (e.g. a heading and its paragraph) is one claim.
fn dedupe(claims: &mut Vec<ExtractedClaim>) {
    let mut seen = BTreeSet::new();
    claims.retain(|c| seen.insert((c.kind, c.date.clone(), c.end_date.clone(), c.source.clone())));
}

fn not_found(claims: &[ExtractedClaim], weeks: &[ExtractedWeek]) -> Vec<NotFound> {
    let has = |kind: ClaimKind| claims.iter().any(|c| c.kind == kind);
    let mut out = Vec::new();
    if !has(ClaimKind::FirstClass) {
        out.push(NotFound::FirstClass);
    }
    if !has(ClaimKind::LastClass) {
        out.push(NotFound::LastClass);
    }
    if !has(ClaimKind::Break) {
        out.push(NotFound::Breaks);
    }
    if !has(ClaimKind::ExamPeriod) {
        out.push(NotFound::ExamPeriod);
    }
    if !has(ClaimKind::FinalExam) {
        out.push(NotFound::FinalExam);
    }
    if weeks.is_empty() {
        out.push(NotFound::Weeks);
    }
    out
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;
    use crate::calendar::assemble::{AssembleInput, Assembled, CrossChecks, DateKind, assemble};
    use crate::calendar::proof::{NotShownCode, facts};
    use crate::calendar::text::TextPart;
    use crate::calendar::validate::{ValidationContext, validate};
    use crate::term::{BreakKind, CoursePhase};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn a_weeks_number_says_something_with_a_day_or_without_a_class() {
        for (text, expected) in [
            ("The last class is on December 4.", true),
            ("Week 5 (October 5): Rivers of the north", true),
            ("Week 8: no class", true),
            ("Week 8: reading week", true),
            // (The scan reads a week off by its number only in a row of its own.)
            ("There is no class in Week 8.", false),
            ("Week 4: Rivers of the north", false),
            (
                "Week 4: Rivers of the north\nMy office hours move to September 30.",
                false,
            ),
            ("Welcome to the course.", false),
        ] {
            let part = TextPart {
                locator: None,
                text: text.into(),
            };
            assert_eq!(!found_dates(&[part]).is_empty(), expected, "{text}");
        }
    }

    /// A day without class is another thing than a reading week: neither stands for the other.
    #[test]
    fn a_text_gives_its_kinds_of_dates() {
        use FoundDate::*;
        for (text, expected) in [
            ("Classes begin Tuesday, September 8.", vec![FirstClass]),
            ("The last class is on December 4.", vec![LastClass]),
            ("Reading week: October 26-30 (no classes).", vec![WeekOff]),
            ("Reading week is the week of October 26.", vec![WeekOff]),
            ("No classes from October 26 to October 30.", vec![WeekOff]),
            ("No class on Monday, October 12.", vec![DayOff]),
            ("There is no class on November 26 and 27.", vec![DayOff]),
            ("The final exam period is December 10-22.", vec![ExamPeriod]),
            ("The final exam is on December 16.", vec![FinalExam]),
            ("There is no final exam in this course.", vec![FinalExam]),
            ("The final exam is cancelled.", vec![FinalExam]),
            (
                "The final exam is cancelled. We will reschedule it.",
                vec![],
            ),
            ("There is no final exam review session.", vec![]),
            ("Week 8: no class", vec![Other]),
            ("Week 5 (October 5): Rivers of the north", vec![Other]),
            (
                "Reading week: October 26-30.\nThe last class is on December 4.",
                vec![LastClass, WeekOff],
            ),
        ] {
            let part = TextPart {
                locator: None,
                text: text.into(),
            };
            let found: Vec<FoundDate> = found_dates(&[part]).into_iter().collect();
            assert_eq!(found, expected, "{text}");
        }
    }

    /// A dated row without a number has the one above it, in its own table.
    #[test]
    fn a_second_row_has_the_number_above_it() {
        for border in ["\t", " | "] {
            let text = [
                ["Week", "Date", "Topic"],
                ["", "Sep 3", "Orientation"],
                ["1", "Sep 8", "Clay"],
                ["", "Sep 10", "Kilns"],
                ["2", "Sep 15", "Glaze"],
                ["", "Sep 17", "No class"],
                ["", "Dec 14", "Final exam"],
                ["Week", "Date", "Guest"],
                ["", "Sep 17", "A. Demo"],
                ["1", "Sep 8", "B. Demo"],
                ["", "Sep 10", "C. Demo"],
                // (Below an empty line the table is over.)
                ["\n", "Sep 24", "D. Demo"],
            ]
            .map(|row| row.join(border) + "\n")
            .concat();
            let locator = None;
            let found = scan_text(&[TextPart { locator, text }]);
            let rows: Vec<_> = found.weeks.iter().filter(|row| row.carried).collect();
            let rows: Vec<_> = rows
                .iter()
                .map(|row| (row.week, row.starts_on.as_deref().unwrap_or("-"), row.kind))
                .collect();
            let expected = [
                (1, "09-10", WeekKind::Teaching),
                (2, "12-14", WeekKind::Exam),
                (1, "09-10", WeekKind::Teaching),
            ];
            assert_eq!(rows, expected, "{border:?}");
        }
    }

    #[test]
    fn only_days_off_come_in_lists() {
        for (line, expected) in [
            ("Oct 13 and 15: no class", vec!["10-13", "10-15"]),
            (
                "No class on October 13, 15 and 20",
                vec!["10-13", "10-15", "10-20"],
            ),
            ("First class: September 8 and 10", vec!["09-08"]),
            // (Of these the student chooses one.)
            ("Final exam: December 10 and 12", vec!["12-10", "12-12"]),
            ("December 10 and 12: final exam", vec!["12-10", "12-12"]),
            (
                "Final exam: section 1 on December 10, section 2 on December 12",
                vec!["12-10", "12-12"],
            ),
            ("Final exam: December 10, December 20 grades", vec!["12-10"]),
            (
                "Final exam: December 10 and December 12 (make-up)",
                vec!["12-10"],
            ),
            ("Quiz: December 4, December 10: final exam", vec!["12-10"]),
            (
                "Final exam: December 10, and December 12 is when grades are posted",
                vec!["12-10"],
            ),
            (
                "Quiz on December 4 and December 10: final exam",
                vec!["12-10"],
            ),
        ] {
            let claims = line_claims(line, None, "outline");
            let dates: Vec<_> = claims.into_iter().map(|claim| claim.date).collect();
            assert_eq!(dates, expected, "{line}");
        }
    }

    /// A day that the final exam isn't on, or that something beside it has, is none of it.
    #[test]
    fn a_day_beside_the_final_exam_is_none_of_it() {
        for (line, expected) in [
            (
                "The final exam is not on December 14, but on December 16",
                &["12-16"][..],
            ),
            ("The final exam is no longer on December 14", &[]),
            ("Office hours before the final exam: December 11", &[]),
            ("Review session for the final exam: December 11", &[]),
            ("Reminder for the final exam: December 11", &["12-11"]),
        ] {
            let claims = line_claims(line, None, "outline");
            let dates: Vec<_> = claims.into_iter().map(|claim| claim.date).collect();
            assert_eq!(dates, expected, "{line}");
        }
    }

    type Claim = (ClaimKind, String, Option<String>);

    fn claims_in(body: &str) -> Vec<Claim> {
        let sources = HashMap::from([text("outline", body)]);
        let claims = scan(&sources).claims.into_iter();
        claims.map(|c| (c.kind, c.date, c.end_date)).collect()
    }

    fn claim(kind: ClaimKind, dates: &str) -> Claim {
        let (from, to) = dates.split_once(" to ").unzip();
        let end = to.map(str::to_string);
        (kind, from.unwrap_or(dates).to_string(), end)
    }

    /// "We begin with" and the like are no calendar words by themselves.
    #[test]
    fn words_that_say_something_else_too_arent_counted() {
        assert_eq!(
            keyword_count("We begin with maps. This course ends well."),
            0
        );
        assert_eq!(keyword_count("First class: September 8"), 1);
    }

    /// The first and last class, breaks and exams in the words that outlines have for them.
    #[test]
    fn statements_in_many_words() {
        use ClaimKind::{Break, ExamPeriod, FinalExam, FirstClass, LastClass};
        for (line, expected) in [
            (
                "We begin on Thursday, September 10.",
                vec![(FirstClass, "09-10")],
            ),
            (
                "The course starts on September 10 and ends on December 3.",
                vec![(FirstClass, "09-10"), (LastClass, "12-03")],
            ),
            (
                "We begin on September 10 and finish on December 3.",
                vec![(FirstClass, "09-10"), (LastClass, "12-03")],
            ),
            (
                "Our first meeting is on September 10. The last one is on December 3.",
                vec![(FirstClass, "09-10"), (LastClass, "12-03")],
            ),
            (
                "Lectures run every Tuesday from September 8 to December 8.",
                vec![(FirstClass, "09-08"), (LastClass, "12-08")],
            ),
            (
                "September 8: first class; December 8: last class",
                vec![(FirstClass, "09-08"), (LastClass, "12-08")],
            ),
            (
                "First class\nTuesday, September 8\nLast class\nTuesday, December 8",
                vec![(FirstClass, "09-08"), (LastClass, "12-08")],
            ),
            // The date above its label isn't the next one's.
            (
                "September 8\nFirst class\nDecember 8\nHand in the paper",
                vec![],
            ),
            (
                "La première séance a lieu le 8 septembre, la dernière séance le 8 décembre.",
                vec![(FirstClass, "09-08"), (LastClass, "12-08")],
            ),
            (
                "Les cours commencent le 8 septembre et se terminent le 8 décembre.",
                vec![(FirstClass, "09-08"), (LastClass, "12-08")],
            ),
            (
                "Semaine de relâche : du 19 au 23 octobre. Pas de cours le 12 octobre.",
                vec![(Break, "10-19 to 10-23"), (Break, "10-12")],
            ),
            (
                "Session d'examens : du 10 au 22 décembre",
                vec![(ExamPeriod, "12-10 to 12-22")],
            ),
            (
                "Erste Sitzung: 14. Oktober. Letzte Sitzung: 3. Februar.",
                vec![(FirstClass, "10-14"), (LastClass, "02-03")],
            ),
            (
                "Weihnachtspause: 21. Dezember bis 8. Januar. Klausur im Prüfungszeitraum 8.–19. Februar",
                vec![(Break, "12-21 to 01-08"), (ExamPeriod, "02-08 to 02-19")],
            ),
            (
                "本课3月1日（星期一）开始，6月18日（星期五）结束。",
                vec![(FirstClass, "03-01"), (LastClass, "06-18")],
            ),
            (
                "第一次上课：3月1日\n最后一次上课：6月18日",
                vec![(FirstClass, "03-01"), (LastClass, "06-18")],
            ),
            (
                "Final exams run from December 10 to December 22.",
                vec![(ExamPeriod, "12-10 to 12-22")],
            ),
            ("Final exam: December 14", vec![(FinalExam, "12-14")]),
            // The date right before the words is theirs, unless small words lead to the next one.
            (
                "September 8: first class, September 15: maps",
                vec![(FirstClass, "09-08")],
            ),
            (
                "First class: September 8 (no class on Labour Day).",
                vec![(FirstClass, "09-08")],
            ),
            (
                "A visit on October 9 (no class on October 12)",
                vec![(Break, "10-12")],
            ),
            (
                "Vorlesungszeit: 12. Oktober bis 5. Februar",
                vec![(FirstClass, "10-12"), (LastClass, "02-05")],
            ),
            // The course calls itself a module, and has no others.
            (
                "The module begins on September 10. The module ends on December 3.",
                vec![(FirstClass, "09-10"), (LastClass, "12-03")],
            ),
            // After the first half, the classes' next start is the second one's.
            (
                "Last class of the fall: December 2. We meet again on January 12.",
                vec![(LastClass, "12-02"), (FirstClass, "01-12")],
            ),
            // "And finish" is about the classes in the same sentence only.
            (
                "Our first meeting is on September 10. Groups write a report and finish on December 3.",
                vec![(FirstClass, "09-10")],
            ),
        ] {
            let mut found = claims_in(line);
            let mut expected: Vec<_> = expected
                .into_iter()
                .map(|(kind, dates)| claim(kind, dates))
                .collect();
            let key = |c: &Claim| (c.1.clone(), format!("{:?}", c.0));
            found.sort_by_key(key);
            expected.sort_by_key(key);
            assert_eq!(found, expected, "{line}");
        }
    }

    /// The same words about something else.
    #[test]
    fn statements_about_other_things_are_left() {
        for line in [
            // A topic, a piece of work, a part of the course.
            "We begin with Homer; read book 1 by September 10.",
            "We begin with Homer on the evening of September 10.",
            "First seminar presentation: October 8",
            "Last class quiz: December 3",
            "Last class presentations are on November 25.",
            "First class reading: Larkin, for September 16.",
            "The first seminar presentation is on September 30.",
            "Read the first class's reading by September 16.",
            "Module 1 ends on October 9. Module 2 covers maps.",
            // The classes go on after a break.
            "We meet again on November 2.",
            // No words say when the classes began.
            "The library and its cafe finish on December 3.",
            "The last one is on December 3.",
            // Two days for one class, and a stretch too short for a term.
            "The last class moved from December 1 to December 8.",
            "Lectures run from September 8 to September 18.",
            // An exam that isn't the final one, and none at all.
            "Midterm exams October 19-23",
            "There is no final exam; the final exam slot on December 14 stays free.",
            "We visit the archive on October 9, and the final exam counts 40%.",
            "图书馆9月14日开始开放。",
            // A long line is no label of the date on the next one.
            "Read the syllabus before the first class and send your questions here:\nSeptember 22",
        ] {
            assert_eq!(claims_in(line), [], "{line}");
        }
    }

    /// In texts stored before alpha.3, the cells of a web page's table are one a line, those of a
    /// Word table have a blank line between them.
    #[test]
    fn a_label_under_its_date_isnt_the_next_dates() {
        let rows = [
            ["Date", "What", "Notes"],
            ["October 14", "Film night", "No class"],
            ["November 18", "Quiz 2", "Room 5"],
            ["December 2", "Review", "Last class"],
            ["December 14", "Cake", "Hall B"],
        ];
        let cells = |row: &[&str; 3]| format!("<tr><td>{}</td></tr>", row.join("</td><td>"));
        let table: String = rows.iter().map(cells).collect();
        let [page, lines] = web_page(&format!("<table>{table}</table>"));
        let in_word = rows.concat().join("\n\n");
        for text in [
            lines[0].text.as_str(),
            &in_word,
            &rows[1..].concat().join("\n"),
        ] {
            assert_eq!(claims_in(text), [], "{text}");
        }
        // Lists and tables that start with the event.
        let first = claim(ClaimKind::FirstClass, "09-09");
        let last = claim(ClaimKind::LastClass, "12-02");
        // In the row of a line, each label is beside its date.
        let off = claim(ClaimKind::Break, "10-14");
        assert_eq!(claims_in(&page[0].text), [off, last.clone()]);
        for text in [
            "First class\nSeptember 9\nLast class\nDecember 2",
            "Event\nDate\nPlace\nFirst class\nSeptember 9\nHall 3\nLast class\nDecember 2\n-",
            "Room 5\nFirst class\nSeptember 9\nQuiz 1\nOctober 14\nLast class\nDecember 2",
            // Another block, whose dates come first.
            "October 14\nFilm night\n\nFirst class\nSeptember 9\nLast class\nDecember 2",
        ] {
            assert_eq!(claims_in(text), [first.clone(), last.clone()], "{text}");
        }
        // A table right below such a list.
        let below = format!("First class\nSeptember 9\n{}", rows.concat().join("\n"));
        assert_eq!(claims_in(&below), [first]);
    }

    /// The day on which an exam is cancelled is none, and the next sentence can give another one.
    #[test]
    fn a_cancelled_exam_has_its_new_day_only() {
        let exam = |day| claim(ClaimKind::FinalExam, day);
        for (text, days) in [
            (
                "The final exam on December 14 is cancelled and will be held on December 16, 2026 instead.",
                vec![exam("2026-12-16")],
            ),
            (
                "The final exam on December 14 is cancelled, the final exam is now on December 16.",
                vec![exam("12-16")],
            ),
            (
                "The final exam on December 14 is cancelled. It will be held on December 16.",
                vec![exam("12-16")],
            ),
            (
                "On December 16 we write the final exam, as the final exam on December 14 is cancelled.",
                vec![],
            ),
            (
                "The final exam on December 14 is cancelled. It may be held on December 16.",
                vec![],
            ),
            (
                "The final exam on December 14 is cancelled. It is on December 16, the last day of class.",
                vec![claim(ClaimKind::LastClass, "12-16"), exam("12-16")],
            ),
            // (The last class is no exam, and said once.)
            (
                "The final exam on December 14 is cancelled. It is on December 16 and the last class is on December 8.",
                vec![claim(ClaimKind::LastClass, "12-08"), exam("12-16")],
            ),
        ] {
            assert_eq!(claims_in(text), days, "{text}");
        }
    }

    /// The words right beside an exam's name, and right before the date, say what the date is.
    #[test]
    fn only_the_exams_own_date_counts() {
        use ClaimKind::{ExamPeriod, FinalExam};
        // (A German outline shows how its dates are written.)
        let claims = |line: &str| {
            let german = line
                .contains("klausur")
                .then_some("Die Sitzung findet im Haus statt.");
            claims_in(&format!("{line}\n\n{}", german.unwrap_or_default()))
        };
        for line in [
            "Deferred exams: January 11-15",
            "Deferred and supplemental exams are held January 11-15",
            "Deferred exam period: January 11-15",
            "No exams are held December 3 to 8.",
            "Oral exams: December 3-4",
            "Oral exams are held December 3-4 in my office.",
            "The oral exams will be held from December 3 to 4.",
            "Two exams are held December 14-15",
            "Exams will be held on October 13 and 14.",
            "You may look at your exams January 4-8 in my office.",
            "Take-home exams: December 3 to 10",
            "Wiederholungsklausuren finden im zweiten Prüfungszeitraum vom 22.03.2027 bis 03.04.2027 statt.",
            "Register for the final exam by November 20.",
            "Review session for the final exam: December 8",
            "Final exam review: December 8",
            "Final exam conflicts: report by November 20",
            "Final exam (deferred): January 12",
            "The final exam will be posted on December 10.",
            "In lieu of a final exam, a portfolio: December 15",
            "Anmeldung zur Abschlussklausur bis 15.01.2027",
            "Zur Abschlussklausur melden Sie sich bis 15.01.2027 an.",
            "Einsicht in die Abschlussklausur: 02.03.2027",
            "Als Vorbereitung auf die Abschlussklausur schreiben wir am 19.01.2027 eine Probeklausur.",
            "Statt einer Abschlussklausur schreiben Sie eine Hausarbeit bis 15.03.2027.",
            "Inscription à l'examen final : avant le 15 novembre",
            "Examen final différé : 12 janvier",
            "Aucun examen final, mais un travail final pour le 15 décembre.",
            "Au lieu d'un examen final, vous remettez un dossier le 15 décembre.",
            "期末考試特別安排申請：11月6日截止",
            "期末考试报名截止：12月1日",
            "期末考试：12月1日截止",
            "本课程不安排期末考试，期末论文1月5日提交。",
        ] {
            assert_eq!(claims(line), [], "{line}");
        }
        for (line, kind, dates) in [
            (
                "University exams take place December 9-22",
                ExamPeriod,
                "12-09 to 12-22",
            ),
            (
                "The fall exams are held from December 9 to 22.",
                ExamPeriod,
                "12-09 to 12-22",
            ),
            (
                "Marks stay open before the end of exams (December 9-22).",
                ExamPeriod,
                "12-09 to 12-22",
            ),
            (
                "Exam period: between December 9 and December 22",
                ExamPeriod,
                "12-09 to 12-22",
            ),
            (
                "Abschlussklausur: 09.02.2027 (Anmeldung bis 15.01.2027)",
                FinalExam,
                "2027-02-09",
            ),
            (
                "Abschlussklausur (Anmeldung bis 15.01.2027): 09.02.2027",
                FinalExam,
                "2027-02-09",
            ),
            (
                "Die Abschlussklausur findet am 09.02.2027 statt, Anmeldung bis 15.01.2027.",
                FinalExam,
                "2027-02-09",
            ),
            (
                "Abschlussklausur: 09.02.2027, Wiederholungsklausur: 30.03.2027",
                FinalExam,
                "2027-02-09",
            ),
            (
                "December 14: final exam (registration by November 20)",
                FinalExam,
                "12-14",
            ),
            (
                "Examen final : 15 décembre 2026, 13 h",
                FinalExam,
                "2026-12-15",
            ),
            (
                "期末考试：2026年12月29日，补考：2027年2月22日",
                FinalExam,
                "2026-12-29",
            ),
            // A paper handed in: the student sees that it may be no exam.
            (
                "Examen final maison : à remettre le 15 décembre",
                FinalExam,
                "12-15",
            ),
        ] {
            assert_eq!(claims(line), [claim(kind, dates)], "{line}");
        }
    }

    /// The end of the classes follows their beginning, and the words are about the course.
    #[test]
    fn a_beginning_and_an_end_are_the_courses() {
        use ClaimKind::{FinalExam, FirstClass, LastClass};
        let first = claim(FirstClass, "09-09");
        let both = [first.clone(), claim(LastClass, "12-02")];
        for text in [
            "We begin on September 9 and finish on December 2.",
            "We begin on September 9, 2026 (week 1), and finish on December 2.",
            "Dates: we begin on September 9 and end on December 2.",
            "This module begins on September 9 and ends on December 2.",
            "The first class meets on September 9 and the last on December 2.",
            "The first class is on September 9. The last one of the fall is on December 2, and we go on until April 7.",
            "The course runs from September 9 to December 2.",
            "Lectures are held from September 9 to December 2 on Wednesdays.",
            "We meet every Wednesday from September 9 to December 2, apart from reading week.",
            "Classes run from September 9 to December 2, and there is no final exam.",
            "Nothing is hidden behind that: we meet every Wednesday from September 9 to December 2.",
            "The course begins on September 9 with section L0101 and ends on December 2 with section L5101.",
            "Première séance : 9 septembre. Montage et écoute à la dernière séance, le 2 décembre.",
            "Les cours commencent le 9 septembre. Les cours se terminent le 2 décembre.",
            "Les cours commencent le 9 septembre. Les cours finissent le 2 décembre.",
            "Les cours commencent le 9 septembre. Les cours prennent fin le 2 décembre.",
            "Début des cours : 9 septembre\nFin du cours : 2 décembre",
            "Das Seminar findet im Haus statt.\nErster Termin: 09.09.2026\nLetzter Termin: 02.12.2026",
            "本课程共12周，9月9日开始，12月2日结束。",
            "本课程自9月9日起上课，12月2日结束。",
            "开课：9月9日，结课：12月2日",
        ] {
            let year = |claim: Claim| (claim.0, claim.1.replace("2026-", ""), claim.2);
            let found: Vec<_> = claims_in(text).into_iter().map(year).collect();
            assert_eq!(found, both, "{text}");
        }
        for text in [
            "Classes begin on September 9, and the homework help starts the same week and ends on December 11.",
            "Classes begin on September 9, and the add period begins that day and ends on September 22.",
            "Our first class is on September 9 and our first trip is on September 19. Our last is on November 14.",
            "The first class is on September 9. The first quiz is on September 23 and the last is on November 25.",
            "We begin on September 9 with The Mill and finish on October 14.",
        ] {
            let claims = claims_in(text);
            assert!(
                claims.contains(&first) && claims.iter().all(|c| c.0 == FirstClass),
                "{text}"
            );
        }
        for text in [
            // About a part of the course, or something in it.
            "We meet on Wednesdays from October 14 to November 25 in the computer lab.",
            "We meet every Wednesday from September 9 to October 14 for the first part of the course.",
            "Our first novel is The Mill, which we start on September 16 and finish on October 7.",
            "Student presentations: we begin on September 30, two a week.",
            "Tutorials: classes begin on September 21.",
            "University: classes begin August 31.",
            "University dates: classes begin August 31.",
            "The film club is open to all: we meet every Wednesday from September 9 to December 2.",
            "In the labs we start on September 16.",
            "The workshop begins on October 14.",
            "Unit 1: Land\nThis unit begins on September 9 and ends on October 14.\nUnit 2: Sea",
            "The unit ends on October 14 with a test. The second unit is about the sea.",
            // The term with its exams.
            "The course runs from September 9 to December 22, including the exam period.",
            "The course runs from September 9 to December 22 (with the examination period).",
            "The course ends on December 14 with the essay.",
            "Le quiz a lieu à la fin du cours le 29 septembre.",
            "Concert: December 1. Reprise: December 18.",
            "Die Übung beginnt am 20. Oktober.",
            "Hausarbeit, letzter Termin: 16. Februar",
            "本课程的小组展示11月10日开始，12月8日结束。",
            "本课程9月1日起在平台发布课件。",
            "開課單位：中文系 更新日期：8月20日",
            "结课报告：12月15日",
        ] {
            let claims = claims_in(text);
            let class = |c: &&Claim| matches!(c.0, FirstClass | LastClass);
            assert_eq!(claims.iter().find(class), None, "{text}");
        }
        // A label that says nothing of it, before words that name the classes themselves.
        for label in [
            "About the schedule, after all",
            "Room 204",
            "Hello everyone",
            "The seminar on tides",
        ] {
            let text = format!("{label}: Classes begin on September 9.");
            assert_eq!(claims_in(&text), [claim(FirstClass, "09-09")], "{text}");
        }
        let text = "Correction: we begin on September 9.";
        assert_eq!(claims_in(text), [claim(FirstClass, "09-09")]);
        let exam = "The course ends on December 14 with the final exam.";
        assert_eq!(claims_in(exam), [claim(FinalExam, "12-14")]);
        let half = "Dernière séance : 9 décembre\nReprise : 20 janvier";
        let only_end = [claim(LastClass, "12-09")];
        assert_eq!(claims_in(half), only_end);
        let both = [only_end[0].clone(), claim(FirstClass, "01-20")];
        assert_eq!(claims_in(&format!("Second semestre\n{half}")), both);
    }

    /// The school's dates count where the course states none of its own.
    #[test]
    fn the_schools_dates_give_way_to_the_courses() {
        use ClaimKind::{FirstClass, LastClass};
        let schools = "Fall classes begin on September 8. The last day of classes is December 8.";
        let both = [claim(FirstClass, "09-08"), claim(LastClass, "12-08")];
        assert_eq!(claims_in(schools), both);
        let own =
            format!("{schools}\nOur first class is on September 10.\nLast class: December 3.");
        assert_eq!(
            claims_in(&own),
            [claim(FirstClass, "09-10"), claim(LastClass, "12-03")]
        );
        // On the course's own day it confirms that day; another day stays out.
        let note = "The last day of classes is December 4.";
        for (own, confirmed) in [("December 4", 1), ("December 3", 0)] {
            let own = format!("Draft: the last class is on {own}.");
            let sources = HashMap::from([text("draft", &own), text("note", note)]);
            let found = scan(&sources).claims;
            let of = |source: &str| found.iter().filter(|c| c.source == source).count();
            assert_eq!((of("draft"), of("note")), (1, confirmed), "{own}");
        }
        // In other languages, with the school's name on either side of the words.
        for (schools, own) in [
            (
                "Début des cours à l'Université : 31 août",
                "Première séance : 8 septembre",
            ),
            (
                "Université : les cours commencent le 31 août",
                "Première séance : 8 septembre",
            ),
            (
                "Universität: Die Vorlesungen beginnen am 31. August",
                "Das Seminar beginnt am 8. September",
            ),
            (
                "Classes begin at the University on August 31",
                "First class: September 8",
            ),
            ("全校8月31日开课", "第一次课：9月8日"),
        ] {
            let text = format!("{schools}.\n{own}.");
            assert_eq!(claims_in(&text), [claim(FirstClass, "09-08")], "{text}");
            assert_eq!(
                claims_in(schools),
                [claim(FirstClass, "08-31")],
                "{schools}"
            );
        }
        // Only a plain statement is the course's own, and a name above it isn't the school's.
        for text in [
            "First day of classes: September 9. The first session in the computer lab is on September 16.",
            "Demo College, Fall 2026: first class September 9. Our first seminar with a guest is on September 16.",
            "Université de Demo, DEM210 — Première séance : 9 septembre",
        ] {
            assert_eq!(claims_in(text)[0], claim(FirstClass, "09-09"), "{text}");
        }
        // Two dates of the course's own: the student chooses.
        let two = "Demo College, Fall 2026: first class September 9.\nFirst lecture: September 16.";
        let days = [claim(FirstClass, "09-09"), claim(FirstClass, "09-16")];
        assert_eq!(claims_in(two), days);
        // Not inside the school's: these are no dates of the same term.
        let other = format!("{schools}\nOur first class is on January 7.");
        assert!(claims_in(&other).contains(&claim(FirstClass, "09-08")));
    }

    fn rows_in(body: &str) -> Vec<(i64, Option<String>, WeekKind)> {
        let sources = HashMap::from([text("schedule", body)]);
        let weeks = scan(&sources).weeks.into_iter();
        weeks.map(|w| (w.week, w.starts_on, w.kind)).collect()
    }

    /// Rows as headings, as a list, as a Markdown table, and with the days before the number.
    #[test]
    fn rows_have_many_forms() {
        use WeekKind::{Break, Teaching};
        let row = |week, on: &str, kind| (week, Some(on.to_string()), kind);
        let expected = [
            row(6, "10-13", Teaching),
            row(0, "10-26", Break),
            row(7, "11-03", Teaching),
        ];
        for body in [
            "### Week 6 · October 13\nMaps\n\n### Reading week · October 26-30\n",
            "- Week 6 (Oct 13): Maps\n- Oct 26-30: reading week\n- Week 7 (Nov 3): Rivers",
            "- October 13 (week 6): Maps\n- October 26-30: reading week\n- November 3 (week 7): Rivers",
            "| Week | Date | Topic |\n|---|---|---|\n| 6 | Oct 13 | Maps |\n| – | Oct 26-30 | Reading week |\n| 7 | Nov 3 | Rivers |",
            "| Date | Week | Topic |\n|:---|:---:|---|\n| Oct 13 | 6 | Maps |\n| Oct 26-30 | – | Reading week |\n| Nov 3 | 7 | Rivers |",
            "Days\nWeek\nTopic\nOct 13\n6\nMaps\nOct 26-30\n–\nReading week\nNov 3\n7\nRivers",
            "Datum | Woche | Thema\n13. Okt. | 6 | Karten\n26.–30. Okt. | – | Lesewoche\n3. Nov. | 7 | Flüsse",
        ] {
            let rows = rows_in(body);
            if body.starts_with('#') {
                // A break's heading names no week: it is a statement.
                assert_eq!(rows, expected[..1], "{body}");
                let is_break = claim(ClaimKind::Break, "10-26 to 10-30");
                assert!(claims_in(body).contains(&is_break), "{body}");
            } else {
                assert_eq!(rows, expected, "{body}");
            }
        }
        let undated = |week| (week, None, Teaching);
        for (body, expected) in [
            // A list's other rows may have no date; another list starts anew.
            (
                "- Week 6 (Oct 13): Maps\n- Week 7: Rivers",
                vec![row(6, "10-13", Teaching), undated(7)],
            ),
            (
                "- Week 6 (Oct 13): Maps\n\n- Week 7 quiz",
                vec![row(6, "10-13", Teaching)],
            ),
            // Cells that belong to no row end the table.
            (
                "Days\nWeek\nTopic\nOct 13\n6\nMaps\nOffice hours\nNov 3\n7\nRivers",
                vec![row(6, "10-13", Teaching)],
            ),
            (
                "日期\n周次\n主题\n3月1日\n第1周\n导论\n3月8日\n第2周\n地图",
                vec![row(1, "03-01", Teaching), row(2, "03-08", Teaching)],
            ),
        ] {
            assert_eq!(rows_in(body), expected, "{body}");
        }
        // Lines that only look like rows: a list of work, a table of marks or of deadlines.
        for body in [
            "Due date\nWeek\nTask\nOct 13\n6\nEssay",
            "- Week 6 quiz\n- October 13: essay",
            "| Task | Weight |\n|---|---|\n| Essay | 30 |\n| Quiz | 10 |",
        ] {
            assert_eq!(rows_in(body), [], "{body}");
        }
    }

    /// In a table with one cell a line, a break's row may have its name where the others have their
    /// number.
    #[test]
    fn a_row_may_begin_with_the_name_of_its_break() {
        use WeekKind::{Break, Teaching};
        let row = |week, on: &str, kind| (week, Some(on.to_string()), kind);
        let expected = [
            row(7, "10-20", Teaching),
            row(0, "10-27", Break),
            row(8, "11-03", Teaching),
            row(9, "11-10", Teaching),
        ];
        for number in ["", "Week "] {
            for (name, rest) in [
                ("Reading week", "No class"),
                ("Fall break", "–"),
                ("Reading week", "Catch up on the readings"),
            ] {
                for body in [
                    format!(
                        "Week\nDate\nTopic\n{number}7\nOct 20\nFish\n{name}\nOct 27\n{rest}\n\
                         {number}8\nNov 3\nBirds\n{number}9\nNov 10\nAnts"
                    ),
                    format!(
                        "Week\nTopic\nDate\n{number}7\nFish\nOct 20\n{name}\nOct 27\n\
                         {number}8\nBirds\nNov 3\n{number}9\nAnts\nNov 10"
                    ),
                    format!(
                        "Week\nDate\nTopic\nReading\n{number}7\nOct 20\nFish\nCh. 7\n\
                         {name}\nOct 27\n{rest}\n{number}8\nNov 3\nBirds\nCh. 8\n\
                         {number}9\nNov 10\nAnts\nCh. 9"
                    ),
                ] {
                    assert_eq!(rows_in(&body), expected, "{body}");
                }
            }
        }
        // A holiday is a break only if the row says nothing else.
        for (rest, is_break) in [("No class", true), ("Bring your draft on Tuesday", false)] {
            let body = format!("Week\nDate\nTopic\n7\nNov 17\nFish\nThanksgiving\nNov 24\n{rest}");
            let mut expected = vec![row(7, "11-17", Teaching)];
            expected.extend(is_break.then(|| row(0, "11-24", Break)));
            assert_eq!(rows_in(&body), expected, "{body}");
        }
        // Below the table, or longer than a row: these are no cells of a row.
        for below in [
            "Reading week\nOct 27\nOffice hours\nMondays",
            "Reading week: October 26-30\nOffice hours on Mondays",
            "Reading week\nNo class",
        ] {
            let body = format!("Week\nDate\nTopic\n7\nOct 20\nFish\n{below}");
            assert_eq!(rows_in(&body), [row(7, "10-20", Teaching)], "{body}");
        }
        // It is the week's own topic, and the date behind it is another column's.
        let due = "Week\nDate\nTopic\nDue\n7\nOct 20\nFish\nOct 23\n8\nOct 27\nReading week\nOct 30\n\
                   9\nNov 3\nBirds\nNov 6";
        let expected = [
            row(7, "10-20", Teaching),
            row(8, "10-27", Break),
            row(9, "11-03", Teaching),
        ];
        assert_eq!(rows_in(due), expected);
    }

    /// The second look at another reader's answer takes only a date right after its keyword.
    #[test]
    fn plain_statements_are_the_sure_ones() {
        let stated = |text: &str| -> Vec<(ClaimKind, String)> {
            let part = TextPart {
                locator: None,
                text: text.into(),
            };
            let sources = HashMap::from([material("outline", vec![part])]);
            let claims = plain_statements(&sources).claims;
            claims.into_iter().map(|c| (c.kind, c.date)).collect()
        };
        for (text, kind, on) in [
            (
                "Classes begin on Tuesday, September 8, 2026.",
                ClaimKind::FirstClass,
                "2026-09-08",
            ),
            (
                "Last class of the term: Dec 1",
                ClaimKind::LastClass,
                "12-01",
            ),
            (
                "The last class is on Decem-\nber 2.",
                ClaimKind::LastClass,
                "12-02",
            ),
            ("开课日期：9月14日", ClaimKind::FirstClass, "09-14"),
            ("Reading week: October 26-30", ClaimKind::Break, "10-26"),
            (
                "There are no classes on Tuesdays or Thursdays during reading\nweek, from October 26 to October 30.",
                ClaimKind::Break,
                "10-26",
            ),
            (
                "Nov 23–27 Thanksgiving recess, no classes all week",
                ClaimKind::Break,
                "11-23",
            ),
            (
                "Exams are December 9 to 22, the fall break is October 13 to 16.",
                ClaimKind::Break,
                "10-13",
            ),
        ] {
            assert_eq!(stated(text), [(kind, on.to_string())], "{text}");
        }
        // The scan takes the nearest date for these; they don't say it is the first class's.
        for text in [
            "9月14日开课，12月7日结课",
            "Orientation is on September 3. Because of the long weekend, our first class is on",
            "First class test: October 5",
            "The first lecture is recorded. The drop deadline is September 20.",
            // The school's dates, a term with a break in it, a day off, and work that is due.
            "The university's last day of classes is Tuesday, April 6.",
            "We meet every Thursday from January 14 to April 8, except in reading week.",
            "No class on Monday, October 12 (Thanksgiving).",
            "Essays are due in reading week, by October 28.",
        ] {
            assert_eq!(stated(text), [], "{text}");
        }
    }

    fn material(id: &str, parts: Vec<TextPart>) -> (String, SourceMaterial) {
        (
            id.to_string(),
            SourceMaterial {
                material_id: id.to_string(),
                title: id.to_string(),
                url: None,
                published_at: None,
                parts,
            },
        )
    }

    fn text(id: &str, body: &str) -> (String, SourceMaterial) {
        material(
            id,
            vec![TextPart {
                locator: Some("p. 1".into()),
                text: body.into(),
            }],
        )
    }

    fn context() -> ValidationContext {
        ValidationContext {
            today: Some(date(2026, 9, 28)),
            first_class: None,
            outer_frame: None,
            session_start: Some(date(2026, 9, 1)),
            week_one_monday: None,
            lms_term_start: None,
            ..ValidationContext::default()
        }
    }

    /// Scan → validate → assemble.
    fn calendar_of(sources: &HashMap<String, SourceMaterial>, today: NaiveDate) -> Assembled {
        let extraction = scan(sources);
        let validated = validate(&extraction, sources, &context());
        assemble(&AssembleInput {
            validated: &validated,
            checks: CrossChecks {
                facts: facts(sources, date(2026, 9, 8)),
                ..CrossChecks::default()
            },
            current: None,
            current_week: None,
            current_phase: CoursePhase::Unknown,
            today,
            full_year: false,
        })
        .unwrap_or_else(|_| panic!("bad output: {extraction:#?} {validated:#?}"))
    }

    fn open(a: &Assembled) -> Vec<NotShownCode> {
        a.not_shown.iter().map(|what| what.code).collect()
    }

    const OUTLINE: &str = "DEM332H5 Demo Methods — Fall 2026\n\
        Instructor: Dr. Demo. Office hours: Tue 2-4pm.\n\
        Important dates\n\
        Classes begin: Tuesday, September 8\n\
        Thanksgiving (no class): October 12\n\
        Reading week: Oct 26–30\n\
        Last day of classes: Dec 8; final exam period: Dec 10–22\n\
        Assignment 1 due Oct 9 at 11:59pm.";

    #[test]
    fn an_outline_scans_into_a_calendar() {
        let sources = HashMap::from([text("outline", OUTLINE)]);
        let extraction = scan(&sources);
        assert_eq!(extraction.stated_term.text.as_deref(), Some("Fall 2026"));
        let kinds: Vec<ClaimKind> = extraction.claims.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                ClaimKind::FirstClass,
                ClaimKind::Break,
                ClaimKind::Break,
                ClaimKind::LastClass,
                ClaimKind::ExamPeriod
            ]
        );
        assert!(extraction.not_found.contains(&NotFound::Weeks));
        let a = calendar_of(&sources, date(2026, 10, 28));
        assert_eq!(a.calendar.segments[0].first_class, date(2026, 9, 8));
        assert_eq!(a.calendar.segments[0].last_class, Some(date(2026, 12, 8)));
        assert_eq!(
            a.calendar.exam_period.map(|p| p.end),
            Some(date(2026, 12, 22))
        );
        let kinds: Vec<BreakKind> = a.calendar.breaks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [BreakKind::Holiday, BreakKind::ReadingWeek]);
        assert!(a.conflicts.is_empty(), "{:?}", a.conflicts);
        // Nothing but the week numbers is open: the outline has none.
        assert_eq!(open(&a), [NotShownCode::WeekAfterBreak]);
        assert_eq!(a.resulting_phase, CoursePhase::Break);
    }

    /// The text of a web page: as it is extracted, and as it was before a table's row was a line
    /// (a line for each cell with text). That one is stored until the page is read again.
    fn web_page(html: &str) -> [Vec<TextPart>; 2] {
        let segments = pagelamp_extract::extract_html(html).into_iter();
        let page: Vec<TextPart> = segments
            .map(|segment| TextPart {
                locator: segment.locator,
                text: segment.text,
            })
            .collect();
        let cells = |line: &str| {
            let cells: Vec<&str> = line.split('\t').filter(|cell| !cell.is_empty()).collect();
            cells.join("\n")
        };
        let mut earlier = page.clone();
        for part in &mut earlier {
            part.text = part.text.lines().map(cells).collect::<Vec<_>>().join("\n");
        }
        assert_ne!(page, earlier);
        [page, earlier]
    }

    /// CAL-37 (the scan part): an HTML schedule table.
    #[test]
    fn an_html_schedule_table_gives_week_rows() {
        let pages = web_page(
            "<h2>Schedule</h2><table><tr><th>Week</th><th>Topic</th><th>Date</th></tr>\
             <tr><td>0</td><td>Orientation</td><td>Sept 8</td></tr>\
             <tr><td>1</td><td>Demo basics</td><td>Sept 15</td></tr>\
             <tr><td>2</td><td>Sampling</td><td>Sept 22</td></tr>\
             <tr><td>3</td><td>Methods</td><td>Sept 29</td></tr></table>",
        );
        for (parts, heading) in pages
            .into_iter()
            .zip(["Week\tTopic\tDate", "Week Topic Date"])
        {
            let sources = HashMap::from([
                material("schedule", parts),
                text(
                    "outline",
                    "Classes begin: Tuesday, September 8. Last day of classes: Dec 8.",
                ),
            ]);
            let extraction = scan(&sources);
            let rows: Vec<(i64, Option<&str>)> = extraction
                .weeks
                .iter()
                .map(|w| (w.week, w.starts_on.as_deref()))
                .collect();
            assert_eq!(
                rows,
                [
                    (0, Some("09-08")),
                    (1, Some("09-15")),
                    (2, Some("09-22")),
                    (3, Some("09-29"))
                ]
            );
            let quoted = extraction.weeks[0].header_quote.as_deref();
            assert_eq!(quoted, Some(heading));
            let a = calendar_of(&sources, date(2026, 9, 28));
            assert_eq!(a.calendar.weeks.len(), 4);
            assert_eq!(a.calendar.segments[0].first_week_number, 0);
            assert_eq!(a.resulting_week_today, Some(3));
        }
    }

    /// The same when a row begins with the name of its break: its date is the break's, and the week
    /// above keeps its own.
    #[test]
    fn an_html_row_without_a_number_gives_its_break() {
        for (week, rest) in [
            ("Week ", "<td>No class</td>"),
            ("", "<td>Catch up</td>"),
            ("", ""),
        ] {
            let rows = [(6, 13), (7, 20)].map(|(number, day)| {
                format!("<tr><td>{week}{number}</td><td>October {day}</td><td>Fish</td></tr>")
            });
            let pages = web_page(&format!(
                "<p>Fall 2026. First class: September 8. Last class: December 8.</p>\
                 <table><tr><th>Week</th><th>Date</th><th>Topic</th></tr>{}\
                 <tr><td>Reading week</td><td>October 27</td>{rest}</tr>\
                 <tr><td>{week}8</td><td>November 3</td><td>Birds</td></tr></table>",
                rows.concat()
            ));
            for parts in pages {
                let sources = HashMap::from([material("outline", parts)]);
                let a = calendar_of(&sources, date(2026, 10, 20));
                let breaks = a.calendar.breaks.iter();
                let breaks: Vec<_> = breaks
                    .map(|b| (b.span.start, b.span.end, b.numbered))
                    .collect();
                let week_off = (date(2026, 10, 26), date(2026, 10, 30), false);
                assert_eq!(breaks, [week_off], "{week} {rest}");
            }
        }
    }

    /// In one wide cell, a break has its own days: the date below it is the next row's.
    #[test]
    fn a_break_with_its_days_takes_no_date_from_the_next_cell() {
        let own = claim(ClaimKind::Break, "10-26 to 10-30");
        for wide in [
            "26–30 oct. : Semaine de lecture (aucun cours)",
            "October 26–30: Reading week (no lectures or labs)",
            "Fall Reading Week, October 26 to October 30, no classes",
            "Welcome to the second half. Oct 26–30: Reading week",
            "10/26 – 10/30: Reading week (no lectures or labs)",
        ] {
            for below in ["2 nov.", "Monday, November 2", "Nov 2 – Nov 6", "11/2"] {
                let body = format!("{wide}\n{below}\n8\nBirds");
                assert_eq!(claims_in(&body), std::slice::from_ref(&own), "{body}");
            }
        }
        // (The order of day and month is known from elsewhere.)
        let numeric = "10/5 – 10/9: Fall reading week (no lectures or labs)\n10/12\n8\nBirds\n\n\
                       First class: 9/15\nLast class: 11/30";
        let expected = [
            claim(ClaimKind::Break, "10-05 to 10-09"),
            claim(ClaimKind::FirstClass, "09-15"),
            claim(ClaimKind::LastClass, "11-30"),
        ];
        assert_eq!(claims_in(numeric), expected);
        // A line that the page cut goes on: after a word that asks for more, where the break has no
        // days yet, with more than a date below, and where the line is about something else.
        for (cut, expected) in [
            (
                "No classes in reading week, October 26–30, and on\nNovember 11 to November 13.",
                vec![own.clone(), claim(ClaimKind::Break, "11-11 to 11-13")],
            ),
            (
                "The fall reading week (no lectures, no tutorials, no labs, no classes) is\n\
                 October 26–30",
                vec![own.clone()],
            ),
            (
                "No classes: fall reading week October 26–30, winter break\n\
                 December 14 to January 4 (no labs)",
                vec![own.clone(), claim(ClaimKind::Break, "12-14 to 01-04")],
            ),
            (
                "Classes run every Tuesday from September 8, and the last class is held\nDecember 1",
                vec![claim(ClaimKind::LastClass, "12-01")],
            ),
        ] {
            assert_eq!(claims_in(cut), expected, "{cut}");
        }
        let row = |days: &str, week: u32, topic: &str| {
            format!("<tr><td>{days}</td><td>{week}</td><td>{topic}</td></tr>")
        };
        let pages = web_page(&format!(
            "<p>Fall 2026. First class: September 7. Last class: November 30.</p>\
             <table><tr><th>Date</th><th>Semaine</th><th>Sujet</th></tr>\
             {}{}<tr><td colspan=\"3\">26–30 oct. : Semaine de lecture (aucun cours)</td></tr>{}</table>",
            row("12 oct.", 6, "Villes"),
            row("19 oct.", 7, "Moulins"),
            row("2 nov.", 8, "Puits"),
        ));
        for parts in pages {
            let sources = HashMap::from([material("outline", parts)]);
            let a = calendar_of(&sources, date(2026, 10, 20));
            let breaks: Vec<_> = a.calendar.breaks.iter().map(|b| b.span).collect();
            let days: Vec<_> = breaks.iter().map(|span| (span.start, span.end)).collect();
            assert_eq!(days, [(date(2026, 10, 26), date(2026, 10, 30))]);
        }
    }

    #[test]
    fn text_tables_and_week_tokens_give_rows() {
        let body = "Week  Topic  Date\n1  Demo basics  Sept 8\n2  Sampling  Sept 15\n\
                    Week 3 (Sept 22): Methods\nWeek 8 Reading week (Oct 26–30)\n\
                    Classes begin September 8";
        let sources = HashMap::from([text("schedule", body)]);
        let extraction = scan(&sources);
        let rows: Vec<(i64, WeekKind, bool)> = extraction
            .weeks
            .iter()
            .map(|w| (w.week, w.kind, w.header_quote.is_some()))
            .collect();
        assert_eq!(
            rows,
            [
                (1, WeekKind::Teaching, true),
                (2, WeekKind::Teaching, true),
                (3, WeekKind::Teaching, false),
                (8, WeekKind::Break, false)
            ]
        );
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert!(a.calendar.breaks.iter().any(|b| b.numbered));
        assert!(
            a.dates
                .iter()
                .any(|d| d.kind == DateKind::WeekStart && d.week == Some(8))
        );
        assert_eq!(open(&a), [NotShownCode::Year, NotShownCode::LastClass]);
        // Numbers that the dates don't bear out: September 8 is week 1, October 26 week 8.
        let sources = HashMap::from([text("schedule", &body.replace("Week 8", "Week 7"))]);
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert!(open(&a).contains(&NotShownCode::WeekDoesNotFit));
    }

    #[test]
    fn a_chinese_outline_scans() {
        let body = "课程安排（2026 秋季）\n开课：9月8日（周二）\n阅读周：10月26日至30日\n\
                    最后一次课：12月8日\n期末考试周：12月10日-22日";
        let sources = HashMap::from([text("大纲", body)]);
        let a = calendar_of(&sources, date(2026, 9, 28));
        assert_eq!(a.calendar.segments[0].first_class, date(2026, 9, 8));
        assert_eq!(a.calendar.segments[0].last_class, Some(date(2026, 12, 8)));
        assert_eq!(a.calendar.breaks[0].kind, BreakKind::ReadingWeek);
        assert_eq!(
            a.calendar.exam_period.map(|p| p.start),
            Some(date(2026, 12, 10))
        );
    }

    #[test]
    fn noise_gives_no_claims() {
        let body = "No class quiz next week.\nAssignment 1 due Oct 9.\nOffice hours Tue 2-4pm.\n\
                    The final exam is worth 40%.\nExam period details will follow.";
        let extraction = scan(&HashMap::from([text("notes", body)]));
        assert!(extraction.claims.is_empty(), "{:?}", extraction.claims);
        assert!(extraction.weeks.is_empty());
        // A single date for an exam "period" isn't a period; a final exam on one day is.
        let extraction = scan(&HashMap::from([text(
            "notes",
            "Exam period begins Dec 10.\nFinal exam: December 15, 9am",
        )]));
        let kinds: Vec<ClaimKind> = extraction.claims.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [ClaimKind::FinalExam]);
    }

    /// The quote of a long line may hold the date of a break and not the words that name it.
    #[test]
    fn a_long_line_of_dates_is_read() {
        let english = "Key dates for the fall: first class Wednesday, September 9 | reading week \
            October 26–30 | essay proposal due in the week of November 2–6, office hours by \
            appointment | last class Wednesday, December 2 | final exam period December 9–21, room \
            to be announced, winter break December 23 – January 4, marks by January 15, questions \
            to the course address, and please read the whole page before you write to us";
        let claims = claims_in(english);
        for expected in [
            claim(ClaimKind::FirstClass, "09-09"),
            claim(ClaimKind::LastClass, "12-02"),
        ] {
            assert!(claims.contains(&expected), "{expected:?} in {claims:?}");
        }
        // The same with each kind of mark where the quote is cut.
        let filler =
            "我们阅读关于城市、河流和茶馆的文章，讨论作者的观点，并写出自己的看法，".repeat(9);
        for mark in ["–", "·", "é", "至"] {
            for pad in 0..40 {
                let pad = "x".repeat(pad);
                claims_in(&english.replace("winter break", &format!("{pad}{mark} winter break")));
                claims_in(&format!(
                    "本学期的阅读周为10月26日至30日，{filler}{pad}{mark}，国庆假期停课10月1日至7日，期间不上课"
                ));
            }
        }
    }

    #[test]
    fn long_lines_are_quoted_around_the_date() {
        let filler = "Please read the course policies carefully before the term starts. ".repeat(6);
        let body = format!("{filler}Classes begin Tuesday, September 8 in room DH 2060. {filler}");
        let extraction = scan(&HashMap::from([text("outline", &body)]));
        let claim = &extraction.claims[0];
        assert!(claim.quote.contains("Classes begin Tuesday, September 8"));
        assert!(claim.quote.chars().count() <= MAX_QUOTE_CHARS);
        assert!(body.contains(&claim.quote));
    }
}
