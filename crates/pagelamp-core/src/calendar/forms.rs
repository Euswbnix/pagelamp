//! The few simple forms in which a sentence, a cell or a row proves something
//! (docs/design/v0.3-course-calendar.md §7.6). Pure.
//!
//! A statement proves something only when all of it fits one of them. One that names the same
//! thing in any other words proves nothing, and is listed for the student to compare. That is
//! why the lists here stay short: a sentence they don't know costs a look, not a wrong date.

use std::ops::Range;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::{Captures, Regex};

use super::wording::{self, NamedDaysOff};
use crate::dates::parse::{DateMention, NumericOrder, PartialDate, dates_in, with_bars};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid form regex")
}

/// What a statement says about the first or the last class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ClassDay {
    pub last: bool,
    pub on: PartialDate,
    /// Of a part of the course: the classes go on then, or stop for the winter break.
    pub part: bool,
    /// Of one module or unit, which is the whole course only where it has no others.
    pub unit: bool,
    pub terms: Option<TermWords>,
    /// The whole statement fits a form. Else it only names the thing, and this date.
    pub clear: bool,
}

/// Words that may give the term's dates: the rows of the schedule have a say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermWords {
    /// "Last day of classes", "Vorlesungsende": a day for every course.
    EveryCourse,
    /// "The course runs from … to …", "The course begins on …".
    Runs,
}

pub(super) const WEEKDAY: &str = r"(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day|mon|tues?|wed|thu(?:rs?)?|fri|sat|sun|(?:mon|diens|donners|frei|sams|sonn)tag|mittwoch|(?:lun|mar|mercre|jeu|vendre|same)di|dimanche)";
const CLASS: &str = r"(?:class(?:es)?|lectures?|meeting|session|seminar)";
const COURSE: &str = r"(?:(?:we|(?:course|class|seminar|module|unit|workshop|(?:fall|autumn|winter|spring|second)\s+half))(?:\s+will)?|lectures?|classes|teaching|instruction)";

/// What may stand before the name of a class and says nothing of which one it is: "our final
/// regular lecture".
pub(super) const USUAL: &str =
    r"(?:(?:regular(?:ly)?|scheduled|in-person|official|formal)(?-u:\b)\s+){0,2}";

/// "Our first class", "the course begins", "开课".
static FIRST: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:first\s+(?:day\s+of\s+)?{USUAL}{CLASS}|{COURSE}\s+(?:(?:begins?|starts?|meets?)\s+again|resumes?|first\s+meets?|meets?\s+for\s+the\s+first\s+time|begins?|starts?)|premi[eè]re?\s+(?:s[ée]ance|cours|rencontre|classe)|(?:cours|s[ée]minaire|atelier)\s+(?:commence|d[ée]bute)(?:nt)?|(?:d[ée]but|reprise)\s+des\s+cours|vorlesungsbeginn|(?:seminar|kurs)\s+beginnt|erste[rns]?\s+(?:regul[äa]re[rns]?\s+)?(?:sitzung|vorlesung|veranstaltung|termin))(?-u:\b)|开课|開課|(?:第一次|首次|第一堂|第一[节節])(?:正式)?[上授]?[课課]"
    ))
});

/// "The last class", "lectures end", "结课".
static LAST: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:(?:last|final)\s+(?:day\s+of\s+)?(?:(?:fall|autumn|winter|spring|summer)\s+)?{USUAL}{CLASS}|{COURSE}\s+(?:ends?|finish(?:es)?|stops?)|derni[eè]re?\s+(?:s[ée]ance|cours|rencontre|classe)|fin\s+des\s+cours|(?:cours|s[ée]minaire|atelier)\s+(?:se\s+termine(?:nt)?|fini(?:t|ssent)|pren(?:d|nent)\s+fin)|vorlesungsende|letzte[rns]?\s+(?:regul[äa]re[rns]?\s+)?(?:sitzung|vorlesung|veranstaltung|termin))(?-u:\b)|[结結][课課]|最[后後]一(?:次|[节節]|堂)(?:正式)?[上授]?[课課]"
    ))
});

/// After the first class: "… and finish on December 3", "… and the last on December 8".
static THEN_LAST: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:ends?|finish(?:es)?|stops?|last(?:\s+one)?|se\s+termine(?:nt)?|finit|derni[eè]re?|endet|letzte)(?-u:\b)",
    )
});

/// "Classes run from September 9 to December 9".
static RUNS: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:{COURSE}\s+(?:(?:is|are)\s+held|runs?|meets?)|cours\s+ont\s+lieu|vorlesungszeit)(?-u:\b)"
    ))
});

/// What may stand between the name of a class and its date.
static SMALL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:[\s:：|·,(（）)*_–—-]|\d{1,2}[:.h]\d{2}|(?-u:\b)(?:is|are|will|be|held|takes?|place|on|of|the|this|our|a|from|every|course|term|half|year|fall|autumn|winter|spring|summer|class|classes|lecture|seminar|session|meets?|day|date|in|for|am|den|ist|vom|a\s+lieu|est|le|la|du|de|before\s+the\s+(?:winter|christmas)\s+(?:break|holidays?|vacation)|avant\s+l['’]interruption\s+de\s+fin\s+d['’]ann[ée]e|(?:mon|tues|wednes|thurs|fri|satur|sun)days?|(?:lun|mar|mercre|jeu|vendre|same)di)(?-u:\b)|日期|时间|時間|是|为|為|[于於在])*$",
    )
});

/// Words that make a statement about the classes say something else.
static OTHERWISE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:labs?|tutorials?|practicals?|sections?|discussions?|university|college|school|campus|faculty|universit[ée]|moved?|moves|postponed|rescheduled|changed?|was|were|not|no|never|cancel(?:l?ed|s)?|except|but|instead|only|unless|if|may|might|pas|sauf|mais|report[ée]e?s?|nicht|kein\w*)(?-u:\b)|n['’]t(?-u:\b)|[不没沒改]",
    )
});

/// A class that only dates something else: "before the first class", "a week after we finish".
static BESIDE_CLASS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:after|before|by|until|since|following|apr[eè]s|avant)\s+(?:(?:the|our|your|this|la|le|les)\s+)?$",
    )
});

/// Whether the words for a class only date something else in a table's cell: "one week after the
/// last class (5 pm)", "December 8".
pub(super) fn only_dates_a_cell(text: &str, name: &Range<usize>) -> bool {
    let cell = text[name.end..].split(['\t', '|', '\n', ':', ';']).next();
    let rest = &text[name.end + cell.unwrap_or_default().len()..];
    let is_undated = cell.is_some_and(|cell| dates_in(cell, None).is_empty());
    is_undated && rest.starts_with(['\t', '|']) && BESIDE_CLASS.is_match(&text[..name.start])
}

/// Of a part of the course.
static PART: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:again|resumes?|reprise|(?:winter|spring|second)\s+half|before\s+the\s+(?:winter|christmas)|avant\s+l['’]interruption)(?-u:\b)",
    )
});

static UNIT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:module|unit)(?-u:\b)"));

/// "The course ends", not "last class".
static DOES_END: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)(?-u:\b)(?:ends?|finish(?:es)?|stops?|se\s+termine|finit|prend\s+fin)(?-u:\b)")
});

/// "The course begins", "der Kurs endet": the term's dates as often as the class's. Not "our first
/// class starts".
fn is_about_the_term(words: &str) -> bool {
    static TERM: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?:course|class|seminar|module|unit)\s+(?:will\s+)?(?:begins?|starts?|ends?|finish(?:es)?)",
            r"|(?:seminar|kurs)\s+(?:beginnt|endet)",
            r"|(?:cours|s[ée]minaire)\s+(?:commence|d[ée]bute|se\s+termine|finit|prend\s+fin))(?-u:\b)",
        ))
    });
    TERM.is_match(words)
}

pub(super) fn names_unit(words: &str) -> bool {
    UNIT.is_match(words)
}

/// Whether a text names several modules or units, so that the days of one aren't the course's.
pub(super) fn has_units(text: &str) -> bool {
    static SEVERAL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:(?:module|unit)s?\s+(?:2|two|ii|b)|(?:second|third|next|other|last|final|each|every|two|three|four|five|six)\s+(?:modules?|units?))(?-u:\b)",
        )
    });
    SEVERAL.is_match(text)
}

/// The groups that meet beside the classes.
static GROUPS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:labs?|laborator(?:y|ies)|tutorials?|practicals?|sections?|discussions?|recitations?|travaux\s+(?:pratiques|dirig[ée]s)|td|tp|[üu]bung(?:en)?)(?-u:\b)|[实實][验驗]|[辅輔][导導]",
    )
});

/// The classes themselves.
static CLASSES: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:class(?:es)?|lectures?|seminars?|sessions?|course|we|cours|s[ée]ances?|s[ée]minaires?|vorlesung(?:en)?)(?-u:\b)|上?[课課]",
    )
});

/// Whether words name a group that meets beside the classes, and not the classes.
fn names_group(text: &str) -> bool {
    GROUPS.is_match(text) && !CLASSES.is_match(text)
}

/// Whether words give a day for every course: the university's first or last day of classes.
pub(super) fn is_for_every_course(words: &str) -> bool {
    static EVERY: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?:fall|autumn|winter|spring|summer)\s+(?:classes|lectures)|days?\s+of\s+classes",
            r"|vorlesungs(?:beginn|ende|zeit)|vorlesungen\s+(?:beginnen|enden)|(?:beginn|ende)\s+der\s+vorlesungs?(?:en|zeit)",
            r"|(?:d[ée]but|rentr[ée]e|fin)\s+des\s+cours|cours\s+(?:commencent|d[ée]butent|se\s+terminent|finissent|prennent\s+fin))",
        ))
    });
    EVERY.is_match(words)
}

/// Whether the words for a first or a last class, at `name`, are about something else, by what
/// stands right beside them: "the novel, which we finish", "Presentations: we begin", "in the
/// labs we start", "Hausarbeit, letzter Termin", "à la fin du cours", "開課單位".
pub(super) fn is_of_something_else(text: &str, name: &Range<usize>) -> bool {
    /// The course does something, without more words for it.
    static DOES: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:begins?|starts?|meets?|ends?|finish(?:es)?|stops?|runs?|held|back|resumes?)(?-u:\b)",
        )
    });
    static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:class(?:es)?|lectures?|seminars?|course|teaching|instruction)(?-u:\b)",
        )
    });
    static SCHOOL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s*_#•·–—-]*(?:the\s+)?(?:university|school|campus|faculty)(?:['’]s)?(?:\s+(?:dates|calendar|schedule))?\s*$",
        )
    });
    static WHICH: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:which|that|whom)\s*$"));
    static WHERE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:in|for|at|during)\s+(?:the|our|your|each|all)\s+(?:[\w-]+\s+){0,2}?(?:labs?|laborator(?:y|ies)|tutorials?|sections?|discussions?|groups?|workshops?|presentations?|projects?|exhibition|forums?|field\s?work|novels?|books?)\s*,?\s*$",
        )
    });
    static LABEL: LazyLock<Regex> = LazyLock::new(|| regex(r"([^:：]*)[:：][\s*_]*$"));
    // "Nothing is hidden behind that: we meet …" is a sentence, not a label.
    static SENTENCE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?:^|[.;!?\n])\s*(?:nothing|it)\s+(?:is|has|was|will)(?-u:\b)[^.;!?\n]*$")
    });
    static OF_THE_COURSE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s*_#•·,&/–—-]|(?-u:\b)(?:important|key|main|course|class|classes|lectures?|seminar|meetings?|sessions?|term|semester|fall|autumn|winter|spring|summer|year|dates?|days?|times?|schedule|calendar|start|end|begin|when|we|and|the|our|of|for|about|after|all|place|where|location|room|format|duration|length|overview|information|details|logistics|organi[sz]ation|delivery|pattern|attendance|welcome|weeks|timeline|note|notice|news|please|reminder|corrections?|corrected|changes?|changed|updates?|updated|confirmed|is|has|new|first|second|half|[a-z]{2,5}\s?\d{2,4}\w*|\d+)(?-u:\b))*$",
        )
    });
    static AT_THE_END: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?:\b[àa]|\bavant|\bvers|\bd['’]ici)\s+la\s*$"));
    static OFFICE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"^\s*(?:[单單]位|[学學]院|[学學]?系|院系|部[门門]|[报報]告|[论論]文|作[业業]|考)")
    });
    static TERMIN: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)termin$"));
    let words = &text[name.clone()];
    if OFFICE.is_match(&text[name.end..])
        || AT_THE_END.is_match(&text[..name.start]) && words.to_lowercase().starts_with("fin")
        || TERMIN.is_match(words) && is_works_termin(text, name)
    {
        return true;
    }
    if !DOES.is_match(words) {
        return false;
    }
    let before = text[..name.start].trim_end();
    let article = ["the", "this", "our"].iter().find_map(|article| {
        let at = before.len().checked_sub(article.len())?;
        before
            .get(at..)?
            .eq_ignore_ascii_case(article)
            .then_some(at)
    });
    let before = &before[..article.unwrap_or(before.len())];
    // "About the schedule, after all: Classes begin …" names the classes itself.
    let is_label = |label: &str| match SUBJECT.is_match(words) {
        true => names_group(label) || SCHOOL.is_match(label),
        false => !OF_THE_COURSE.is_match(label) && !SENTENCE.is_match(label),
    };
    WHICH.is_match(before)
        || WHERE.is_match(before)
        || LABEL
            .captures(before)
            .is_some_and(|label| is_label(&label[1]))
}

/// Whether the "letzter Termin" at `name` is one of a paper, a test or a registration, by the
/// words beside it: "Portfolio: letzter Termin", "Letzter Termin zur Abgabe", and "Letzter
/// Termin: 16.02.2027 (Hausarbeit)". ("(Besprechung der Referate)" is what the class does.)
fn is_works_termin(text: &str, name: &Range<usize>) -> bool {
    const WORK: &str = r"(?:\w*arbeit(?:en)?\b|\w*berichte?s?\b|portfolio|projekt|protokoll|klausur|pr[üu]fung|referat|abgabe|anmeld|abmeld|r[üu]cktritt|essay)";
    // (A capital without a mark before it begins a line of its own.)
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i:{WORK})[^.;()|\n\d]*(?:[,:(–—-]\s*\w+|\s\p{{Ll}}\w+|[\s,:(–—-]\d\.)\s+(?i:termin)$"
        ))
    });
    static NAMED: LazyLock<Regex> = LazyLock::new(|| regex(&format!("(?i){WORK}")));
    static IN_BRACKETS: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^\s*\(\s*(?:(?:abgabe|der|des|die|das|zur)\s+)*{WORK}\w*\s*\)"
        ))
    });
    let after = &text[name.end..];
    let date = dates_in(after, Some(NumericOrder::German))
        .into_iter()
        .next();
    let date = date.map_or(after.len()..after.len(), |date| date.range);
    BEFORE.is_match(&text[..name.end])
        || NAMED.is_match(&after[..date.start])
        || IN_BRACKETS.is_match(&after[date.end..])
}

/// Whether the words after "the course ends on December 14" make it the day of an exam or a
/// paper: "with the final exam", "including the exam period".
pub(super) fn ends_with_work(after: &str) -> bool {
    static WITH: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^[\s,(（]*(?:(?-u:\b)(?:with|including|includes?|incl\.?|avec|par|y\s+compris|incluant|mit|inklusive)(?-u:\b)|einschlie(?:ß|ss)lich|[àa]\s+l['’]|含|包括|以)",
            r"(?:\s+(?:the|a|an|your|our|its|le|la|les|une?|dem|der|des|einer?|final|last|in-class|written|take-?home|finale?))*",
            r"(?:\s+l['’])?\s*(?:exam|tests?(?-u:\b)|essay|papers?(?-u:\b)|project|portfolio|assignment|submission|quiz|remise|travail|klausur|pr[üu]fung|abgabe|考[试試]|期末)",
        ))
    });
    WITH.is_match(after)
}

/// Whether nothing but the end of the classes follows their beginning: the words between the
/// first class's date and "finish on", "the last one is on". ("Classes begin on September 9, and
/// the homework help … ends on December 11" is about the homework help.)
pub(super) fn goes_to_the_end(between: &str) -> bool {
    static NOTHING_ELSE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s,;.，；。–—-]|[（(][^()（）]*[)）]|(?-u:\b)(?:and|then|we|it|they|will|the|our|its|et|puis|la|le|und|die|der|with\s+section\s+\w+|in\s+(?:room|hall|raum|hs|sr|hörsaal)\s+[\w.-]+|in\s+(?:the\s+(?:\w+\s+){1,2}(?:hall|room|building)|[a-z]{2,4}\s?\d{2,4})|on\s+zoom|online|at\s+(?:noon|\d[\d:.]*(?:\s*[ap]\.?m\.?)?)|\d{1,2}:\d{2}\s*[–-]\s*\d{1,2}:\d{2}|(?:um\s+)?\d{1,2}(?::\d{2})?\s+uhr|au\s+local\s+[\w.-]+|en\s+salle\s+[\w.-]+|(?:19|20)\d\d)(?-u:\b)|[àa]\s+\d{1,2}\s?h(?:\s?\d{2})?(?-u:\b))*$",
        )
    });
    NOTHING_ELSE.is_match(between)
}

/// Whether a statement ends after its range of days, or only leaves some of them out: "from
/// January 14 to April 8, apart from reading week". ("… to November 25 in the computer lab" is a
/// part of the course.)
pub(super) fn ends_there(after: &str) -> bool {
    static END: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^\s*(?:$|[.;!?)\]。；（(]|[,:–—-]?\s*(?:(?-u:\b)(?:apart\s+from|except(?:ing)?|excluding|with\s+(?:no|a\s+break|the\s+exception)|without|inclusive|but\s+not|and\s+there|from\s+\d|at\s+\d",
            r"|(?:on|every|each)\s+(?:mon|tues|wednes|thurs|fri|satur|sun)days?|sauf|hors|au[ßs]er|ohne|mit\s+ausnahme)(?-u:\b)|\d{1,2}[:.h]\d{0,2}|[àa]\s+l['’]exception))",
        ))
    });
    END.is_match(after) && !ends_with_work(after)
}

/// Whether a date of a schedule row is no day of class by itself: the row or the heading of its
/// column says that it stands for its week ("Week of", "w/c"), or the schedule (`title`, the
/// line above it) or the row is a lab's or a tutorial's.
pub(super) fn is_a_weeks(
    row: &str,
    mention: &DateMention,
    headings: Option<&[String]>,
    title: Option<&str>,
) -> bool {
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:week|wk|semaine|woche)[\s\d:(,.*_–-]*(?:of|beginning|begins|starting|starts|commencing|ending|ends|from|du|vom)[\s:]*(?:the\s+)?|(?-u:\b)w/[cbe][\s:]*)$",
        )
    });
    static HEADING: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:week\s+of|beginning|starting|commencing|ending|(?:week|wk)\s+(?:dates?|starts?|begins?|ends?)|w/[cbe]|semaine\s+du|woche\s+vom)(?-u:\b)",
        )
    });
    let heading = wording::heading_of(row, headings, mention);
    let is_groups = |cell: &str| {
        let rest = GROUPS.replace_all(cell, "");
        names_group(cell) && !rest.chars().any(char::is_alphabetic)
    };
    BEFORE.is_match(&row[..mention.range.start])
        || heading.is_some_and(|heading| HEADING.is_match(heading) || names_group(heading))
        || title.is_some_and(names_group)
        || row.split(['|', '\t', '\n']).any(is_groups)
}

/// Whether the days of a schedule stand for their weeks: most are Mondays, and the class isn't
/// said to meet on one.
pub(super) fn are_weeks(days: &[NaiveDate], class_weekdays: &[Weekday]) -> bool {
    let mondays = days.iter().filter(|day| day.weekday() == Weekday::Mon);
    mondays.count() * 2 > days.len() && !class_weekdays.contains(&Weekday::Mon)
}

/// What the words beside an exam's name, and those right before a date, say the date is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExamDate {
    /// The exam's own.
    Own,
    /// The day a paper is handed in.
    HandedIn,
    /// Its registration, a resit, a viewing, a revision class, another exam, or none at all.
    Other,
    /// One of these perhaps: other words than the known ones stand beside the two.
    Unclear,
}

/// The exam's names in German, French and Traditional Chinese, beside which only known words may
/// stand: "Anmeldeschluss für die Abschlussklausur", "Notes de l'examen final", "期末考試請假".
static STRICT: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:examen\s+final|(?:p[ée]riode|session|semaines?)\s+d(?:es\s+|['’])examens?|abschluss(?:klausur|pr[üu]fung)|pr[üu]fungs(?:zeitraum|phase|wochen?|periode|zeit)|klausur(?:en)?(?:zeitraum|phase|wochen?))(?-u:\b)|期末考試[周週]?",
    )
});

/// Whether only an article, a weekday, a time, a room, a weight and the like stand beside an
/// exam's name and a date: before the two, between them, and after them up to the next mark.
fn stands_alone(text: &str, name: &Range<usize>, date: &Range<usize>) -> bool {
    static END: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?:\p{L}{3}|\d{4}|\))\.\s|[\n|\t;；。!?！？,，(（]|\s[/–—-]\s"));
    static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:\p{L}",
            r"|die|der|das|de[nmsr]|eine[nmrs]?|ein|unsere[rn]?|unser|es|gibt|wir|schreiben|geschrieben|findet|statt|ist|wird|am|um|vom|von|bis|zum|im|in|und|mit|für|ende|beginn|termine?|datum|wichtige|pr[üu]fung(?:en|sleistung)?|klausur(?:en)?|leistungsnachweise?|semesters?|vorlesung(?:szeit)?|kurs(?:es)?|minuten|min|minütige|stunden?|std|uhr|prozent|note|geplant|angesetzt|dauert|\p{L}+semester|gesamtnote|endnote|gewicht(?:ung)?|dauer|raum|hs|sr|hörsaal|saal|präsenz|schriftliche[nr]?|schriftlich|mündliche[nr]?|mündlich|benotete|woche|sitzung|zählt|(?:mon|diens|donners|frei|sams)tags?|mittwochs?|sonnabend|sonntag|mo|di|mi|do|fr|sa",
            r"|les?|la|du|des?|une?|aux?|et|ou|aura|auront|lieu|est|prévue?s?|fixée?s?|déroule|sera|se|tient|tiendra|tiendront|déroulera|il|pendant|lors|durant|dates?|importantes|heures?|minutes?|durée|pondération|pour|vaut|compte|finale?s?|finaux|examens?|cours|session|trimestre|semaines?|évaluations?|écrite?|orale?|individuel|cumulatif|récapitulatif|matière|local|salle|pavillon|classe|présentiel|en|ligne|aucun|livre|permis|premi[eè]re?|lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche",
            r"|the|our|this|an|exam(?:ination)?|are|will|be|held|takes?|place|on|from|to|at|of|for|course|dates?|weeks?|room|online|hours?|time|[ap]m|(?:mon|tues|wednes|thurs|fri|satur|sun)day)$",
        ))
    });
    static KNOWN_ZH: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"本?[课課]程|本?[学學]期|本[课課]|[时時][间間]|日期|地[点點]|星期|[周週]|第|上午|下午|[晚]上|期末|考[试試]|[笔筆][试試]|[闭閉]卷|[开開]卷|教室|小[时時]|分[钟鐘]|[举舉]行|[进進]行|[总總]成[绩績]|[占佔节節点點分时時于於在是为為定将將的与與及和至到一二三四五六日]",
        )
    });
    static RESIT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*[(（]\s*(?:resit|reprise|rattrapage|diff[ée]r[ée]|(?:nach|ersatz|wiederholungs|zweit)\p{L}+|wiederholung|[补補重][考修])\s*[)）]",
        )
    });
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| regex(r"[(（][^()（）]*[)）]"));
    let (first, second) = match name.start < date.start {
        true => (name, date),
        false => (date, name),
    };
    // (A line without a full stop may have been put together with the one before it or after it.)
    let dates = |words: &str| dates_in(words, Some(NumericOrder::German));
    let before = &text[..first.start];
    let ended = dates(before).into_iter().map(|date| date.range.end);
    let ends = END.find_iter(before);
    let ends = ends.filter(|end| !end.as_str().contains(['(', '（']));
    let ends = ends.map(|end| end.end());
    let start = ended.chain(ends).max().unwrap_or(0);
    let after = &text[second.end..];
    let after = &after[..END.find(after).map_or(after.len(), |end| end.start())];
    let beside = [
        &text[start..first.start],
        text.get(first.end..second.start).unwrap_or_default(),
        if after.contains(": ") { "" } else { after },
    ];
    // "2. Prüfungszeitraum", "Abschlussklausur, 2. Termin"
    // (Not "Session d'examens : 2 au 14 mai 2027": there the number is a day.)
    static SECOND: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:[2-9]\.\s*(?:pr[üu]fungs|klausur|abschluss|termin)|[23](?:e|[èe]me|nde?)\s+session",
            r"|(?:session|termin)\s+(?:2|II)(?-u:\b)|(?:pr[üu]fungs(?:zeitraum|phase)|klausurenphase|klausur)\s+(?:2|II)(?:\s*[^\s.\d]|\s*$))|第二次",
        ))
    });
    let is_second = SECOND.is_match(&text[start..second.start]);
    let is_known = |words: &&str| {
        // "Abschlussklausur (Anmeldung bis 15.01.2027): 11.02.2027"
        let mut words = BRACKETS
            .replace_all(words, |brackets: &Captures<'_>| {
                let words = brackets[0].to_string();
                if dates(&words).is_empty() {
                    words
                } else {
                    " ".into()
                }
            })
            .into_owned();
        for date in dates(&words.clone()).iter().rev() {
            words.replace_range(date.range.clone(), " ");
        }
        let words = KNOWN_ZH.replace_all(&words, " ");
        let mut words = words.split(|c: char| !c.is_alphabetic());
        words.all(|word| word.is_empty() || KNOWN.is_match(word))
    };
    !is_second && !RESIT.is_match(&text[second.end..]) && beside.iter().all(is_known)
}

/// What a date says about the exam that `name` names. Only the words right beside the two count:
/// "Final exam: February 9 (registration by January 15)" gives both days their own.
pub(super) fn exam_date(text: &str, name: &Range<usize>, date: &Range<usize>) -> ExamDate {
    let text = &*with_bars(text);
    // "Deferred exams", "no exams", "register for the final exam", "Einsicht in die …".
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?:\b(?:deferred|make-?\s?up|supplement(?:al|ary)|special|alternat(?:e|ive)|lab(?:oratory)?|placement|language|unit|no|two|three|four|five|both|second|mock|practice|past|mid-?\s?terms?|mid-?semester",
            r"|aucune?|sans|deuxi[èe]me|seconde|partiels?|keine?|ohne|zweite[nrs]?)(?:\s+and\s+(?:deferred|make-?\s?up|supplement(?:al|ary)|special|alternat(?:e|ive)|practical|placement|other))?[\s*_]+",
            r"|\b(?:regist(?:er|ration)|sign(?:ing)?[\s-]?up|appl(?:y|ications?)|reviews?|revision|prepar(?:e|ing|ation)|viewing|look\s+at|conflicts?|questions?|resits?|retakes?|rewrites?|make-?\s?up|(?:deferred|alternat(?:e|ive)|supplementary)\s+sitting|instead|in\s+(?:lieu|place)|replac(?:es?|ing)|marks?|grades?|results?|(?:sheets?|guides?|notes|outlines?|topics)\s+(?:for|of|on|about)",
            r"|inscriptions?|consultation|r[ée]visions?|reprise|rattrapage|pr[ée]paration|documents?|questions?|r[ée]sultats|au\s+lieu|[àa]\s+la\s+place|remplace|pas",
            r"|anmeldung|abmeldung|einsicht(?:nahme)?|wiederholung|(?:nachhol|nachschreib|ersatz|wiederholungs|zweit)(?:termin|klausur|pr[üu]fung)|nach(?:klausur|pr[üu]fung)|vorbereitung|probeklausur|fragen|ergebnisse|(?:an)?statt|anstelle)\b",
            r"(?:[\s*_]+(?:for|of|to|about|the|an?|your|our|this|session|class|deadline|form|pour|de|du|la|le|les|[àa]|un|zur|zum|für|auf|in|die|der|das|den|eine[rs]?|von)\b|[\s*_]+[dl]['’](?:une?\b)?)*[\s*_]*",
            r"|没有|沒有|无|無|不[设設]|不安排|不[举舉]行|不[进進]行|代替|取代|替代|第二次|期中)$",
        ))
    });
    // Not "Oral and written exams", nor "Oral final exam".
    static ONE_EXAM: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\bfinal\s+exam(?:ination)?$"));
    static ORAL: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)\b(?:oral|prac(?:tical)?)[\s*_]+$"));
    // "You must register for the final exam on December 14": perhaps the exam's own day.
    static ABOUT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)\b(?:regist\w+|sign\w*[\s-]?up|appl\w+|reviews?|revision|prepar\w+|viewing|conflicts?|questions?|marks?|grades?|results?|documents?)\s(?:[\w-]+\s+){0,3}$",
        )
    });
    static ON: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^[\s*_]*(?:on\s+|[(（]\s*)"));
    // "Final exam review", "Exams for deferred students", "Examen final différé", "期末考试补考".
    static AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:[\s*_-]*(?:regist(?:er|ration)|sign[\s-]?up|reviews?|revision|prep(?:aration)?|practice|conflicts?|(?:for\s+)?deferr(?:ed|al)|make-?\s?up|resits?|retakes?|rewrites?|viewing|marks?|grades?|results?|questions",
            r"|diff[ée]r[ée]s?|de\s+reprise|reprise|rattrapage|blanc)\b|\s*\(\s*(?:deferred|make-?\s?up|resit|diff[ée]r[ée]|reprise)\b)",
        ))
    });
    // The same in a cell beside the name: "Final exam | Deferred sitting", "Review session | Final
    // exam". ("Review" alone before it is a topic, and "Registration in October" says no more of
    // the exam's day.)
    const OTHER_CELL: &str = concat!(
        r"(?:(?:deferred|conflict|make-?\s?up|supplement(?:al|ary)|alternat(?:e|ive)|practice|mock|resit)(?:\s+(?:exams?|sittings?|dates?|period))?|resits?|retakes?|viewing",
        r"|(?:regist(?:er|ration)|sign[\s-]?up)(?:\s+(?:deadline|opens|closes|ends|period))?|(?:review|revision)\s+(?:sessions?|class(?:es)?|lectures?)",
        r"|inscriptions?|reprise|rattrapage|consultation|(?:session|examen)\s+diff[ée]r[ée]e?|anmeldung|wiederholung|nachklausur|einsicht(?:nahme)?|[补補缓緩]考|重修|[复複][习習][课課])",
    );
    static CELL_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?:^|[|\n])[\s*_]*{OTHER_CELL}[\s*_]*\|[\s*_]*$"
        ))
    });
    static CELL_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^[\s*_]*\|[\s*_]*(?:{OTHER_CELL}|reviews?|revision)[\s*_]*(?:[|(\n]|$)"
        ))
    });
    // "Registration by", "wird … bekannt gegeben am".
    static TO_DATE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)\b(?:regist(?:er|ration)|sign(?:ing)?[\s-]?up|viewing|review(?:\s+session)?|revision|resits?|retakes?|make-?\s?up|deferr(?:ed|al)|posted|released|published|announced|uploaded|discussed|explained|reviewed|returned|graded|marked|handed\s+(?:out|back)",
            r"|inscriptions?|consultation|r[ée]vision|reprise|anmeldung|abmeldung|melden\s+sie\s+sich|einsicht(?:nahme)?|wiederholung)",
            r"(?:[\s:]+(?:by|until|before|no\s+later\s+than|from|on|opens|closes|ends|deadline|bis|zum|am|ab|vom|avant|jusqu['’]au|le|du)\b)*[\s:]*$",
        ))
    });
    static TO_DATE_ZH: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"申[请請]|[报報]名|[补補緩缓重]考|重修|[补補]救|答疑|查[卷分]|成[绩績]|[复複][习習]|模[拟擬]",
        )
    });
    // "isn't on December 14, but on …", "covers everything up to December 4".
    static NOT_ON: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?:(?-u:\b)(?:not|no\s+longer|never|nicht(?:\s+mehr)?)|n['’]t|n['’](?:est|aura|a)\s+(?:pas|plus)|不是|不在|不再)",
            r"(?:\s*(?-u:\b)(?:be|held|taking|take|place|scheduled|on|for|am|le|lieu|du)(?-u:\b))*\s*$",
            r"|(?-u:\b)(?:cover(?:s|ed|ing)?|includ(?:es?|ing)|everything|materials?|contents?|topics?|chapters?|lectures?|readings?)(?-u:\b)[^.;!?]*(?-u:\b)(?:up\s+to|until|till|through|since|before)(?:\s+and\s+including)?\s*$",
        ))
    });
    // "Office hours before the final exam: December 11" (not "… before the final exam on …").
    static BESIDE_IT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:before|after|until|till|prior\s+to|ahead\s+of|avant|apr[èe]s|vor|nach)\s+(?:(?:the|our|your|de[mr]|unserer?|die)\s+|l['’])?$",
        )
    });
    static CLOSES: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:截止|止)"));
    static HANDED_IN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:take-?\s?home|maison|remise|abzugeben|abgabe|hausarbeit)(?-u:\b)|[àa]\s+(?:remettre|rendre|d[ée]poser)|提交|上交",
        )
    });
    /// The end of a long line's part (the words looked for are close).
    fn tail(text: &str) -> &str {
        let near = text.char_indices().rev().nth(60);
        &text[near.map_or(0, |(at, _)| at)..]
    }
    let before = tail(&text[..name.start]);
    let between = text.get(name.end..date.start).unwrap_or_default();
    let is_one = ONE_EXAM.is_match(&text[name.clone()]);
    if is_one
        && ABOUT.is_match(before)
        && let Some(on) = ON.find(between)
    {
        // "… the final exam on December 14 must be reported by November 20"
        if !dates_in(between, None).is_empty() {
            return ExamDate::Other;
        }
        if on.end() == between.len() {
            return ExamDate::Unclear;
        }
    }
    if BEFORE.is_match(before)
        || ORAL.is_match(before) && !is_one
        || AFTER.is_match(&text[name.end..])
        || CELL_BEFORE.is_match(before)
        || CELL_AFTER.is_match(&text[name.end..])
        || is_about_an_exam(&text[name.end..])
        || TO_DATE.is_match(between)
        || TO_DATE_ZH.is_match(between)
        || NOT_ON.is_match(between)
        || BESIDE_IT.is_match(before)
            && date.start >= name.end
            && ON.find(between).is_none_or(|on| on.end() < between.len())
        || CLOSES.is_match(&text[date.end..])
    {
        return ExamDate::Other;
    }
    // The name is in one line, and the date in the next one: perhaps another statement's, unless
    // the first one can't end there ("… will be held on").
    static GOES_ON: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:on|from|am|vom|den|le|du|au)\s*\n\s*$"));
    if between.contains('\n') && !GOES_ON.is_match(between) {
        return ExamDate::Unclear;
    }
    let home = before.trim_end().len().saturating_sub(10);
    let home = before.get(home..).unwrap_or_default();
    let is_strict = || STRICT.is_match(&text[name.clone()]);
    match HANDED_IN.is_match(home) || HANDED_IN.is_match(between) {
        true => ExamDate::HandedIn,
        false if !date.is_empty() && is_strict() && !stands_alone(text, name, date) => {
            ExamDate::Unclear
        }
        false => ExamDate::Own,
    }
}

/// Whether the words right after an exam's name make it what another hour is for: "Final exam —
/// study session and Q&A", "Final exam (office hours)".
fn is_about_an_exam(after: &str) -> bool {
    static ABOUT_IT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s*_,:;.(（–—-]*(?:[\p{L}-]+\s+){0,2}(?:reviews?|revision|study\s+(?:sessions?|groups?|hours?|days?)|office\s+hours?|q\s*(?:&|and)\s*a|questions\s+(?:and|&)\s+answers)(?-u:\b)",
        )
    });
    ABOUT_IT.is_match(after)
}

/// Whether a statement or a row says that the final exam that `name` names is on the `date`
/// before it: "Dec 14, 2-5 pm: Final exam", "Final | Dec 14 | 9:00 | Final exam". Only a week's
/// number or a label like "Finals" stands before the date, only a time and a room between the
/// two, and the name ends what is said: not "Midterm: Oct 21, 2 pm, final exam TBA", "Dec 7, 2
/// pm: final exam review", "Dec 8, Lab 10: Final exam", "Dec 8: Final exam — office hours".
pub(super) fn is_exams_day(text: &str, name: &Range<usize>, date: &Range<usize>) -> bool {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)^[\s*_#>|•·+-]*(?:(?:(?:week|wk|semaine|woche)\s*)?\d{{1,2}}(?-u:\b)|第\s*\d{{1,2}}\s*[周週]|finals?(?:\s+week)?(?-u:\b)|exam(?:ination)?s?(?-u:\b))?[\s*_|:,(（–—-]*(?:on\s+)?(?:{WEEKDAY}(?-u:\b)[\s.,|]*)?$"
        ))
    });
    static BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
        let time = r"\d{1,2}(?:[:.h]\d{2})?\s*(?:[ap]\.?m(?-u:\b)\.?|h(?-u:\b)|uhr(?-u:\b))?";
        let clock = r"\d{1,2}(?:[:h]\d{2}(?:\s*[ap]\.?m(?-u:\b)\.?|\s+uhr)?|\s*[ap]\.?m(?-u:\b)\.?|\s*h(?-u:\b)|\s+uhr)";
        regex(&format!(
            r"(?i)^(?:[\s*_|,:;)）–—-]|[(（]\s*{WEEKDAY}\.?\s*[)）]|{WEEKDAY}(?-u:\b)\.?|(?:at|from|the|is|on|um|von|[àa]|de)\s|{time}\s*(?:[–—-]|to|bis|[àa])\s*{time}|{clock}|(?:in\s+)?(?:(?:room|rm\.?|hall|salle|local|raum|hs|h[öo]rsaal)\s+[\w.-]*\d[\w.-]*|[a-z]{{2,4}}\s?\d{{2,4}}(?-u:\b)|(?:the\s+)?gym(?:nasium)?(?-u:\b)))*$"
        ))
    });
    static ENDS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s*_]*(?:$|[.;|)）,–—-]|[(（]|(?:takes?\s+place|will\s+(?:be|take)|is|in|at|on|from|worth|counts?|lasts?)(?-u:\b))",
        )
    });
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:tb[acd]|to\s+be\s+(?:announced|confirmed|determined|scheduled)|not|registrar)(?-u:\b)",
        )
    });
    static NO_ROOM: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:labs?|quiz|week|wk)\s?\d"));
    let between = text.get(date.end..name.start);
    // (The sentence ends with the next full stop: "… Final exam. The time is TBA.")
    let after = &text[name.end..];
    let after = &after[..after.find(". ").unwrap_or(after.len())];
    let after = &after.to_lowercase().replace("not cumulative", "");
    between.is_some_and(|between| BETWEEN.is_match(between) && !NO_ROOM.is_match(between))
        && LABEL.is_match(&text[..date.start])
        && ENDS.is_match(after)
        && !OPEN.is_match(after)
}

/// Whether a row of a schedule plainly names the final exam as what is held on its day.
pub(super) fn holds_final_exam(row: &str, on: Option<NaiveDate>) -> bool {
    let is_so = |text: &str, name: &Range<usize>, date: &Range<usize>| match date.end <= name.start
    {
        true => is_exams_day(text, name, date),
        false => {
            let between = &text[name.end..date.start];
            !between.chars().any(char::is_alphabetic)
        }
    };
    let dates = dates_on(row, on);
    names_final_exam(row, on)
        && FINAL_EXAM.find_iter(row).any(|name| {
            let mut dates = dates.iter();
            dates.any(|date| is_so(row, &name.range(), &date.range))
        })
}

/// Whether other words than the known ones stand beside an exam period that begins on this day.
pub(super) fn is_unclear_exam_period(text: &str, on: NaiveDate) -> bool {
    dates_are(text, &STRICT, Some(on), |date| date == ExamDate::Unclear)
}

/// Whether words call a date (this one, where it is given) the final exam: not a paper that is
/// due, another test, or another day about it.
pub(super) fn names_final_exam(text: &str, on: Option<NaiveDate>) -> bool {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(?:take-?\s?home|due|submit|mid-?\s?term|hand(?:ed)?\s+in)(?-u:\b)")
    });
    FINAL_EXAM.is_match(text)
        && !OTHER.is_match(text)
        && dates_are(text, &FINAL_EXAM, on, |date| date == ExamDate::Own)
}

pub(super) static FINAL_EXAM: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:final\s+(?:exam(?:ination)?|assessment|test)|examen\s+final|abschluss(?:klausur|pr[üu]fung))(?-u:\b)|期末考[试試]",
    )
});

/// The places of a text that give this day, in whatever order the material writes numbers.
fn dates_on(text: &str, on: Option<NaiveDate>) -> Vec<DateMention> {
    let orders = [
        None,
        Some(NumericOrder::MonthFirst),
        Some(NumericOrder::DayFirst),
        Some(NumericOrder::German),
    ];
    let mut mentions: Vec<DateMention> = orders
        .iter()
        .flat_map(|order| dates_in(text, *order))
        .collect();
    let on = on.map(|on| (on.month(), on.day()));
    mentions.retain(|mention| Some((mention.start.month, mention.start.day)) == on);
    mentions
}

/// Whether a day that a text gives beside the names that `names` finds is so: this day, where it
/// is given and can be found.
fn dates_are(
    text: &str,
    names: &Regex,
    on: Option<NaiveDate>,
    is_so: impl Fn(ExamDate) -> bool,
) -> bool {
    let found: Vec<Range<usize>> = names.find_iter(text).map(|name| name.range()).collect();
    // (The order of "09.02.2027" is the material's; here only this day counts.)
    let orders = [
        None,
        Some(NumericOrder::MonthFirst),
        Some(NumericOrder::DayFirst),
        Some(NumericOrder::German),
    ];
    let mentions = orders.iter().flat_map(|order| dates_in(text, *order));
    let mentions: Vec<DateMention> = mentions.collect();
    let is_day = |mention: &&DateMention| {
        on.is_some_and(|on| (mention.start.month, mention.start.day) == (on.month(), on.day()))
    };
    let mut days = mentions.iter().filter(is_day);
    let end = text.len()..text.len();
    if on.is_none() || mentions.is_empty() {
        return found
            .iter()
            .any(|name| is_so(exam_date(&text[..name.end], name, &(name.end..name.end))));
    }
    let gap = |name: &Range<usize>, day: &Range<usize>| {
        let after = day.start.checked_sub(name.end);
        after
            .or_else(|| name.start.checked_sub(day.end))
            .unwrap_or(0)
    };
    days.any(|day| {
        let nearest = found.iter().min_by_key(|name| gap(name, &day.range));
        is_so(exam_date(text, nearest.unwrap_or(&end), &day.range))
    })
}

/// Whether a text says that the course has no final exam (`no_final_exam`).
pub(super) fn says_no_final_exam(text: &str) -> bool {
    no_final_exam(text).is_some()
}

/// Whether a text only says that the final exam is cancelled, not that there is none.
pub(super) fn only_cancels_final_exam(text: &str) -> bool {
    statement_of(&NONE, text).is_none() && statement_of(&CANCELLED, text).is_some()
}

/// The sentence in which a text says that the course has no final exam, as a whole statement: not
/// "no final exam will be moved", "no final exam review", "auditors write no final exam", "Evening
/// section: no final exam".
pub(super) fn no_final_exam(text: &str) -> Option<&str> {
    statement_of(&NONE, text).or_else(|| statement_of(&CANCELLED, text))
}

static NONE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?im)(?:(?:^[\s#>*_+•·-]*|[.,;:!?()|/–—]\s*|(?-u:\b)(?:and|but|so|that|with|because|et|mais|und|aber)\s+)[*_]*",
        r"(?:(?:(?:there(?:\s+(?:is|will\s+be)|['’]s)|(?:this|the|our)\s+(?:course|class|seminar|module|unit)\s+(?:has|will\s+have)|we\s+(?:have|will\s+have)",
        r"|(?:il\s+)?n['’]y\s+a(?:ura)?|(?:ce|le)\s+(?:cours|s[ée]minaire)\s+n['’]a|ne\s+comporte|es\s+(?:gibt|findet)|in\s+diese[mr]\s+(?:kurs|seminar|modul|veranstaltung|vorlesung)\s+(?:findet|gibt\s+es)|(?:der|dieser)\s+kurs\s+hat|(?:das|dieses)\s+seminar\s+hat)[\s*_]+)?",
        r"(?:no|without\s+a|pas\s+d(?:e\s+|['’])|aucun|sans|keine?|ohne)",
        r"|(?:this|the|our)\s+(?:course|class|seminar|module|unit)\s+(?:(?:does|will)\s+not|doesn['’]t|won['’]t)\s+have\s+an?y?|we\s+(?:(?:do|will)\s+not|don['’]t|won['’]t)\s+have\s+an?y?",
        r"|there\s+(?:(?:is|will)\s+not|isn['’]t|won['’]t)(?:\s+be)?\s+an?y?)",
        r"[\s*_]*(?:final\s+exam(?:ination)?|examen\s+final|abschluss(?:klausur|pr[üu]fung))[\s*_]*",
        r"(?:$|[.,;:!()|/–—]|(?:in|for|dans|in)\s+(?:this|the|our|ce|diese[mr]?)\s+(?:course|class|seminar|module|unit|cours|s[ée]minaire|kurs|veranstaltung)|(?:and|but|only|mais|et|und|sondern|statt)(?-u:\b))",
        r"|(?:^|[^\p{Han}]|[课課]程?|[学學]期)(?:没有|沒有|无|無|不[设設]|不安排|不[举舉]行|不[进進]行)期末考[试試]\s*(?:$|[^\p{Han}\s]))",
    ))
});

/// "The final exam (on December 14) has been cancelled", "期末考试取消".
static CANCELLED: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?im)(?:(?:(?:^[\s#>*_+•·-]*|[.,;:!?()|/–—]\s*|(?-u:\b)(?:and|but|so|that|et|und)\s+)[*_]*(?:(?:the|our|this)\s+)?final\s+exam(?:ination)?(?:\s+(?:on|of|scheduled\s+for|planned\s+for)\s+[^.;:!?\n]{3,40}?)?",
        r"\s*(?::|(?-u:\b)(?:is|was|has\s+been)(?:\s+(?:now|hereby|therefore))?)?\s+cancell?ed|[课課]?期末考[试試](?:已|已[经經]|被)?取消了?)[\s*_]*(?:$|[.,;!)|。！，；]))",
    ))
});

/// The sentence of `text` in which `words` stand as a whole statement of the course.
fn statement_of<'a>(words: &Regex, text: &'a str) -> Option<&'a str> {
    let ends = ['.', '\n', '!', '?', '。', '！', '？'];
    let bars = with_bars(text);
    words.find_iter(&bars).find_map(|found| {
        // (The match can begin and end with the marks around the statement.)
        let words = found
            .as_str()
            .trim_matches(|c: char| ends.contains(&c) || c.is_whitespace());
        let at = found.start() + found.as_str().find(words)?;
        let start = text[..at].rfind(ends).map_or(0, |end| end + 1);
        let start = (start..=at).find(|start| text.is_char_boundary(*start))?;
        let end = text[at + words.len()..].find(ends);
        let end = end.map_or(text.len(), |end| at + words.len() + end);
        let sentence = text[start..end].trim();
        let is_asked = text[end..].starts_with(['?', '？']);
        (!is_asked && is_of_the_course(sentence)).then_some(sentence)
    })
}

/// Whether "no final exam" in this statement is of the whole course, and for sure: not "If you take
/// the project option, there is no final exam."
pub(super) fn is_of_the_course(statement: &str) -> bool {
    !is_of_a_part(statement) && !IF.is_match(statement)
}

static OF_A_PART: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:(?:the|this|that|your|one|(?:mon|tues|wednes|thurs|fri|satur)day|morning|afternoon|evening|night|day|online|distance|part-time|honou?rs|exchange|visiting|international|transfer|repeat(?:ing)?|returning|(?:under-?)?graduate)",
        r"[\s-]+(?:sections?|streams?|cohorts?|students?)|(?:morning|afternoon|evening|night|online)[\s-]+(?:class(?:es)?|groups?)|audit(?:ors?|ing))(?-u:\b)",
        // "Lab: no final exam."
        r"|^[\s#>*_+•·-]*(?:the\s+)?(?:labs?|laborator(?:y|ies)|tutorials?|practicals?|recitations?|t[dp]|tutorium|[üu]bung(?:en)?)(?:\s+(?:parts?|components?|sections?))?[\s*_]*[:：–—|-]|^[\s*_]*(?:[实實][验驗]|[辅輔][导導])[课課]?\s*[:：没沒无無不]",
        // "In the lab, there is no final exam."
        r"|(?-u:\b)(?:in|for|during|dans|pour|en|f[üu]r|bei[m]?|im)\s+(?:(?:the|our|your|le|la|les|der|die|das|den|dem)\s+)?(?:labs?|laborator(?:y|ies)|laboratoires?|tutorials?|tutorat|tutorium|practicals?|praktikum|recitations?|t[dp]|[üu]bung(?:en)?)(?-u:\b)",
        r"|(?:[实實][验驗][课課]?|[辅輔][导導][课課]?|[研][讨討][课課])[^。；！？\n]{0,4}(?:没有|沒有|无|無|不)",
    ))
});

/// What is so under a condition only or for some, isn't so, was so in another year, or has another
/// day.
static IF: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?-u:\b)(?:if|unless|whether|provided|in\s+case|not\s+(?:true|correct|the\s+case)|si|s['’]il|wenn|falls|sofern|ob",
        r"|students?\s+(?:who|with|in|on|taking)|those\s+(?:who|with|in|on|taking)|options?|tracks?|pathway",
        r"|(?:not|never|may|might|could|would)(?:\s+(?:yet|be|been|also))*\s+cancell?ed|n['’]t(?:\s+(?:yet|be|been))*\s+cancell?ed",
        r"|last\s+(?:year|term|semester|fall|autumn|winter|spring|summer)|previous\s+(?:years?|terms?)|(?:will|['’]ll|to|been|is|was|and)\s+(?:be\s+|soon\s+)?re-?schedul\w*|moved\s+to|new\s+dates?|poll|vote|anyone|faq)(?-u:\b)",
        r"|如果|若|假如|要是|是否|[并並][没沒]|[并並]非|上个?[学學]期|上個[学學]期|去年|往年|改[到期在]|改[为為]\s*\d",
    ))
});

/// Whether a sentence is about one section, the labs, or some of the students.
pub(super) fn is_of_a_part(sentence: &str) -> bool {
    wording::names_section(sentence) || OF_A_PART.is_match(sentence)
}

/// Whether words name the exams after the classes, and not those in the middle or later ones.
pub(super) fn names_final_exams(text: &str) -> bool {
    static FINAL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:final\s+(?:exam(?:ination)?|assessment)s?|finals\s+week|(?:exam(?:ination)?|assessment)\s+(?:period|session)|examens\s+finaux|pr[üu]fungs(?:phase|zeit(?:raum)?))(?-u:\b)|(?-u:\b)(?:p[ée]riode|session)\s+d['’]examens|期末|考[试試][周週期]",
        )
    });
    static MIDDLE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:mid-?\s?terms?|intra|partiels?)(?-u:\b)|期中"));
    FINAL.is_match(text)
        && !MIDDLE.is_match(text)
        && dates_are(text, &FINAL, None, |date| date != ExamDate::Other)
}

/// `text` with these stretches of it blanked (positions stay).
fn without<'a>(text: &str, ranges: impl Iterator<Item = &'a Range<usize>>) -> String {
    let mut rest = text.to_string();
    for range in ranges {
        rest.replace_range(range.clone(), &" ".repeat(range.len()));
    }
    rest
}

/// What a statement says of its `dates`: each must stand right beside the name of a first or a
/// last class, and nothing else may be said of the classes. Otherwise any of them may be the one
/// it names, and none is clear.
pub(super) fn class_days(text: &str, dates: &[DateMention]) -> Vec<ClassDay> {
    static CLASSES_BEGIN: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?-u:\b)(classes|lectures|we)\s+(?:will\s+)?(?:begin|start)(?-u:\b)")
    });
    let mut names: Vec<(Range<usize>, bool)> = Vec::new();
    for (pattern, last) in [(&*FIRST, false), (&*LAST, true)] {
        let found = pattern.find_iter(text);
        names.extend(found.map(|name| (name.range(), last)));
    }
    names.retain(|(name, _)| {
        !BESIDE_CLASS.is_match(&text[..name.start]) && !is_of_something_else(text, name)
    });
    names.sort_by_key(|(name, _)| name.start);
    let runs = RUNS
        .find(text)
        .filter(|runs| !is_of_something_else(text, &runs.range()));
    let small = |from: usize, to: usize| {
        let between = text.get(from..to);
        between.is_some_and(|between| SMALL.is_match(&wording::without_asides(between)))
    };
    let day = |last, on| ClassDay {
        last,
        on,
        part: false,
        unit: false,
        terms: None,
        clear: true,
    };
    let of = |words: &str, day: ClassDay| ClassDay {
        part: PART.is_match(words),
        unit: UNIT.is_match(words),
        terms: match is_about_the_term(words) {
            true => Some(TermWords::Runs),
            false => is_for_every_course(words).then_some(TermWords::EveryCourse),
        },
        ..day
    };
    let mut said: Vec<ClassDay> = Vec::new();
    let mut clear = true;
    // Where the words of the date before end.
    let mut from = 0;
    let mut began = false;
    for (index, date) in dates.iter().enumerate() {
        if let Some(end) = date.end {
            match &runs {
                Some(found) if small(found.end(), date.range.start) => {
                    // (Else it is a part of the course, or the term with its exams.)
                    if ends_there(&text[date.range.end..]) {
                        let both = [day(false, date.start), day(true, end)];
                        said.extend(both.map(|day| ClassDay {
                            terms: Some(TermWords::Runs),
                            ..of(found.as_str(), day)
                        }));
                    }
                }
                _ => clear = false,
            }
            from = date.range.end;
            continue;
        }
        let before = names
            .iter()
            .rfind(|(name, _)| from <= name.start && name.end <= date.range.start)
            .filter(|(name, _)| small(name.end, date.range.start));
        let then = || {
            let words = text.get(from..date.range.start)?;
            let found = THEN_LAST.find_iter(words).last().filter(|_| began)?;
            let is_end = goes_to_the_end(&words[..found.start()]);
            (is_end && small(from + found.end(), date.range.start)).then_some(true)
        };
        let until = dates
            .get(index + 1)
            .map_or(text.len(), |next| next.range.start);
        let after = names.iter().find(|(name, _)| {
            date.range.end <= name.start && name.end <= until && small(date.range.end, name.start)
        });
        // "November 2: first class after reading week".
        let beside_break = wording::is_beside_a_break(text, date);
        let mut to = date.range.end;
        let mut goes_on = false;
        let last = match before {
            _ if beside_break => None,
            Some((_, last)) => Some(*last),
            None => match then() {
                Some(last) => {
                    goes_on = true;
                    Some(last)
                }
                None => after.map(|(name, last)| {
                    to = name.end;
                    *last
                }),
            },
        };
        began = last == Some(false);
        match last {
            // "The course ends on December 14 with the final exam."
            Some(true)
                if ends_with_work(&text[date.range.end..])
                    && DOES_END.is_match(&text[from..to]) => {}
            Some(last) => {
                let mut said_of = of(&text[from..to], day(last, date.start));
                // The end's words go on from the beginning's: "This unit begins on … and ends
                // on". "Classes begin on … and end on …" may be the term's dates. (Of "We begin
                // on …" only the beginning: the class may end on another weekday than it began.)
                if let Some(first) = said.last_mut().filter(|_| goes_on) {
                    said_of.terms = first.terms;
                    if let Some(begin) = CLASSES_BEGIN.captures(&text[..from]) {
                        let every = first.terms.or(Some(TermWords::EveryCourse));
                        first.terms = every;
                        if !begin[1].eq_ignore_ascii_case("we") {
                            said_of.terms = every;
                        }
                    }
                    said_of.unit |= first.unit;
                }
                said.push(said_of);
            }
            None => clear &= beside_break,
        }
        from = to;
    }
    if clear && !OTHERWISE.is_match(&without(text, dates.iter().map(|date| &date.range))) {
        return said;
    }
    let days = dates.iter().flat_map(|date| [Some(date.start), date.end]);
    let days: Vec<PartialDate> = days.flatten().collect();
    let names_one = |last: &bool| {
        let mut names = names.iter().filter(|(_, of)| of == last);
        names.any(|(name, _)| !PART.is_match(&text[name.clone()]))
    };
    let unclear = |last: bool| {
        let days = days.iter();
        days.map(move |on| ClassDay {
            clear: false,
            ..day(last, *on)
        })
    };
    let kinds = [false, true].into_iter().filter(names_one);
    kinds.flat_map(unclear).collect()
}

/// Whether the day of a first or a last class stands there and isn't among the `dates` read:
/// "Letzte Sitzung: 25.1.", which may be a section too.
pub(super) fn has_unread_class_day(text: &str, dates: &[DateMention]) -> bool {
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:(?:erste|letzte)[rns]?\s+(?:sitzung|vorlesung|veranstaltung|termin)|vorlesungs(?:beginn|ende))(?-u:\b)",
        )
    });
    static DOTTED: LazyLock<Regex> = LazyLock::new(|| regex(r"\d{1,2}\.\s?\d{1,2}\."));
    NAME.find_iter(text).any(|name| {
        DOTTED.find_iter(&text[name.end()..]).any(|day| {
            let at = name.end() + day.start();
            SMALL.is_match(&text[name.end()..at])
                && !dates.iter().any(|date| date.range.contains(&at))
        })
    })
}

/// Whether the words of a schedule row call its own day the first or the last class, as a cell
/// or a part of one: "Last class", "First class: welcome".
pub(super) fn names_class(row: &str) -> Option<bool> {
    let row = &row.replace(" - ", " | ").replace(" / ", " | ");
    let parts = || {
        row.split([
            '|', '\t', '\n', '·', ':', '：', '–', '—', ',', ';', '(', '（', '.', '!',
        ])
    };
    let is = |pattern: &Regex| {
        parts().any(|part| {
            let part = part.trim_matches(|c: char| !c.is_alphanumeric());
            pattern.find(part).is_some_and(|name| {
                SMALL.is_match(&part[..name.start()]) && SMALL.is_match(&part[name.end()..])
            })
        })
    };
    match (is(&FIRST), is(&LAST)) {
        _ if OTHERWISE.is_match(row) => None,
        (true, false) => Some(false),
        (false, true) => Some(true),
        _ => None,
    }
}

/// The weekdays in a text, each with its place.
fn weekdays_in(text: &str) -> Vec<(Weekday, Range<usize>)> {
    static WEEKDAY: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?P<a>mon(?:days?)?|lundis?|montags?)|(?P<b>tue(?:s(?:days?)?)?|mardis?|dienstags?)|(?P<c>wed(?:nesdays?)?|mercredis?|mittwochs?)",
            r"|(?P<d>thu(?:rs?(?:days?)?)?|jeudis?|donnerstags?)|(?P<e>fri(?:days?)?|vendredis?|freitags?)|(?P<f>sat(?:urdays?)?|samedis?|samstags?)|(?P<g>sun(?:days?)?|dimanches?|sonntags?))(?-u:\b)",
            r"|(?:星期|[周週])(?:(?P<za>一)|(?P<zb>二)|(?P<zc>三)|(?P<zd>四)|(?P<ze>五)|(?P<zf>六)|(?P<zg>[日天]))",
        ))
    });
    const NAMES: [([&str; 2], Weekday); 7] = [
        (["a", "za"], Weekday::Mon),
        (["b", "zb"], Weekday::Tue),
        (["c", "zc"], Weekday::Wed),
        (["d", "zd"], Weekday::Thu),
        (["e", "ze"], Weekday::Fri),
        (["f", "zf"], Weekday::Sat),
        (["g", "zg"], Weekday::Sun),
    ];
    let found = WEEKDAY.captures_iter(text).filter_map(|found| {
        let is = |names: [&str; 2]| names.iter().any(|name| found.name(name).is_some());
        let (_, day) = NAMES.into_iter().find(|(names, _)| is(*names))?;
        Some((day, found.get(0)?.range()))
    });
    found.collect()
}

/// The weekdays on which a text says that the class meets: "Lectures: Mondays and Wednesdays,
/// 10-11", "We meet every Thursday", "Class | Tue/Thu 1:00", "Classes: MWF". Not those of its
/// labs, nor a day on which there is none.
pub(super) fn class_weekdays(text: &str) -> Vec<Weekday> {
    static LINKS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s:：|,/(（*_–—-]|(?-u:\b)(?:meets?|meetings?|times?|days?|hours?|schedule|is|are|will|be|held|on|every|each|the|when|takes?|place|twice|once|two|a|week|weekly|both|ont|lieu|le|les|tous|chaque|se|donnent?|immer)(?-u:\b)|时间|時間|每|在|于)*$",
        )
    });
    static TIME: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s,(（]*(?:(?:from|at|de|von|um)\s+)?(?:\d{1,2}(?:[:.h]\d{2}|\s*(?:-|–|to|[ap]\.?m|h(?-u:\b)|uhr))|[上下]午|晚上)",
        )
    });
    static EVERY: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)(?:(?-u:\b)(?:every|each|le|chaque|tous\s+les|jeden)\s+|[:：|][\s*_]*|每)$")
    });
    static AND_ALSO: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:,?\s*(?-u:\b)(?:and|et|und|or)(?-u:\b)|[,/&、和及]|\+)\s*(?:(?:on|the|le|les)\s+)?$",
        )
    });
    static UNTIL: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^\s*(?:-|–|—|(?-u:\b)(?:to|through|au|bis)(?-u:\b)|[至到])\s*$")
    });
    // "MWF", "TTh", "M/W".
    static LETTERS: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?-u:\b)(?:M/?W(?:/?F)?|M/?F|W/?F|Tu?/?(?:Th|R))(?-u:\b)"));
    let mut out: Vec<Weekday> = Vec::new();
    for statement in text.lines().flat_map(wording::sentences) {
        if wording::names_days_off(statement).is_some() {
            continue;
        }
        let dates = dates_in(statement, None);
        let in_date = |at: usize| dates.iter().any(|date| date.range.contains(&at));
        let after_name = |at: usize| {
            let name = CLASSES.find_iter(&statement[..at]).last();
            name.is_some_and(|name| LINKS.is_match(&statement[name.end()..at]))
        };
        let mut days = weekdays_in(statement);
        days.retain(|(_, at)| !in_date(at.start));
        // Where the list of days ends that a class's name began.
        let mut list: Option<usize> = None;
        for (index, (day, at)) in days.iter().enumerate() {
            let words = list.and_then(|end| statement.get(end..at.start));
            let next = days.get(index + 1);
            let next = next.and_then(|(_, next)| statement.get(at.end..next.start));
            let goes_on = |words: &str| AND_ALSO.is_match(words) || UNTIL.is_match(words);
            let word = &statement[at.clone()];
            // "We meet Monday to discuss" is one day.
            let usual = word.len() > 4 && word.ends_with(['s', 'S'])
                || TIME.is_match(&statement[at.end..])
                || EVERY.is_match(&statement[..at.start])
                || next.is_some_and(goes_on);
            if words.is_some_and(|words| UNTIL.is_match(words)) {
                let mut between = out.last().map_or(*day, |last| last.succ());
                while between != *day {
                    out.push(between);
                    between = between.succ();
                }
            } else if !words.is_some_and(goes_on) && !(usual && after_name(at.start)) {
                list = None;
                continue;
            }
            out.push(*day);
            list = Some(at.end);
        }
        for letters in LETTERS.find_iter(statement) {
            if !after_name(letters.start()) {
                continue;
            }
            let letters = letters.as_str();
            let has = [
                (letters.starts_with('M'), Weekday::Mon),
                (letters.starts_with('T'), Weekday::Tue),
                (letters.contains('W'), Weekday::Wed),
                (letters.ends_with(['h', 'R']), Weekday::Thu),
                (letters.ends_with('F'), Weekday::Fri),
            ];
            out.extend(has.into_iter().filter(|(has, _)| *has).map(|(_, day)| day));
        }
    }
    out.sort_by_key(|day| day.num_days_from_monday());
    out.dedup();
    out
}

/// The weekdays of a line that gives a time and doesn't say of what: "Tues & Thurs 2:30-3:45 pm,
/// Room 204", "When: MWF". They are the class's if nothing says otherwise, which shows nothing,
/// but a day on them may be a class.
pub(super) fn bare_weekdays(text: &str) -> Vec<Weekday> {
    let mut above = "";
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let heading = std::mem::replace(&mut above, line);
        let gives_time = line.contains(|c: char| c.is_ascii_digit() || ":：".contains(c));
        let has_date = |line: &str| !dates_in(line, None).is_empty();
        // ("Office hours", and not "Final exam period: December 9-22".)
        let is_of_other = !has_date(heading) && wording::is_beside_classes(heading, None);
        if gives_time && !is_of_other {
            // ("Tues. and Thurs., 2:30" is one statement.)
            let line = line.replace(". ", " ").replace(".,", ",");
            out.extend(class_weekdays(&format!("Class: {line}")));
        }
    }
    out
}

/// What a statement says about days off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DaysOff {
    pub named: NamedDaysOff,
    /// It says nothing but the name of the days off and when they are.
    pub simple: bool,
    /// The dates it gives them.
    pub dates: Vec<DateMention>,
    /// The weekdays it gives without a date.
    pub weekdays: Vec<Weekday>,
}

/// What a text says about days off, if it names any: "No class on October 12 (Thanksgiving)",
/// "Reading week (Week 8): October 26–30". In a schedule `row`, whose own dates these are, only
/// the part that names them counts: "Cells and tissues; no class on Monday". With a date, any
/// "no" or "except" beside a class counts too ("There will not be a class on October 13");
/// without one, a word such as "break" or "closed" alone doesn't ("We take a break").
pub(super) fn days_off(
    text: &str,
    dates: &[DateMention],
    row: Option<&[DateMention]>,
) -> Option<DaysOff> {
    static SMALL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:(?:week|wk|semaine)\s*\d{1,2}|the|an?|and|or|on|of|in|is|are|will|be|there|then|so|we|have|our|this\s+(?:course|year|term)|in\s+any\s+section|all|whole|both|during|days?|dates?|weeks?|wk|semaines?|term|semester|fall|autumn|winter|spring|reading|study|mid-?term|university|campus|college|lectures?|tutorials?|seminars?|labs?|class(?:es)?|courses?|no|le|la|les|du|de|des|et|il|y|a|der|die|das|am|und|keine?)(?-u:\b)|['’]s(?-u:\b)|第\s*\d{1,2}\s*[周週]|[全整一][周週天]|[为為是的了节節]",
        )
    });
    // Around a range of days; with one date they give only where the days off begin or end.
    static FROM: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:runs?|lasts?|goes|from|to|du|au|vom|bis)(?-u:\b)"));
    // They are, but not, or not only: "except October 13", "reading week is cancelled".
    static OTHERWISE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:except|excluding|instead|sauf|au(?:ß|ss)er|next\s+class|(?:weeks?|breaks?|holidays?|recess)[\s,:]+(?:is|are|was|were|has\s+been|will\s+be)\s+(?:not|cancel\w*|postponed|moved))(?-u:\b)|除[^.。；]{0,12}外",
        )
    });
    // A class that isn't, in words that no list of names has.
    static DENIED: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:except|excluding|sauf|(?:not?|never|aucune?|nicht|keine?)(?-u:\b)[^.!?;|\t]{0,30}(?-u:\b)(?:class(?:es)?|lectures?|seminar|meet|cours|s[ée]ances?|sitzung|vorlesung)",
            r"|(?:class(?:es)?|lectures?|seminar|cours|s[ée]ance)(?-u:\b)[^.!?;|\t]{0,30}(?-u:\b)(?:not|pas|nicht))(?-u:\b)|n['’]t(?-u:\b)[^.!?;|\t]{0,30}(?-u:\b)(?:class(?:es)?|lectures?|meet)(?-u:\b)",
        ))
    });
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| regex(r"(?-u:\b)\d{1,2}:\d{2}(?-u:\b)"));
    static ROW_NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\s|]*\d{1,2}(?-u:\b)"));
    static HOLIDAY: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:thanksgiving|easter|good\s+friday|\w+\s+day|christmas|new\s+year|国庆|國慶|中秋)$",
        )
    });
    // Alone they may be about anything.
    static LOOSE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:breaks?|recess|vacations?|holidays?|closed|closure|stops?\s+for|easter|christmas|new\s+year|pause|vacances|休息)$",
        )
    });
    // The whole of it, or only the weekday beside it ("Fall break, no class on Monday")?
    static BREAK: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)^(?:breaks?|recess|vacations?|pause|vacances)$"));
    let names = wording::names_of_days_off(text);
    let is_own = |date: &&DateMention| row.is_some_and(|own| own.contains(date));
    let others: Vec<DateMention> = dates.iter().filter(|date| !is_own(date)).cloned().collect();
    let named = match wording::names_days_off(text) {
        Some(named) => named,
        None if others.is_empty() || !DENIED.is_match(text) => return None,
        None => NamedDaysOff {
            own: true,
            whole_week: false,
        },
    };
    let rest = without(text, dates.iter().map(|date| &date.range).chain(&names));
    let weekdays = weekdays_in(&rest);
    let is_loose = names.iter().all(|name| LOOSE.is_match(&text[name.clone()]));
    let no_time = weekdays.is_empty()
        && !CLOCK
            .replace_all(text, "")
            .chars()
            .any(|c| c.is_ascii_digit());
    if named.own && row.is_none() && is_loose && no_time {
        return None;
    }
    // "There is no class in Thanksgiving week": when that is, the calendar can't say.
    let is_holiday = |name: &Range<usize>| HOLIDAY.is_match(&text[name.clone()]);
    let in_words_only = row.is_none() && no_time && names.iter().any(is_holiday);
    let in_part_of_break =
        !weekdays.is_empty() && names.iter().any(|name| BREAK.is_match(&text[name.clone()]));
    let mut rest = without(&rest, weekdays.iter().map(|(_, at)| at));
    let blank = |found: &regex::Captures<'_>| " ".repeat(found[0].len());
    if !others.is_empty() && others.iter().all(|date| date.end.is_some()) {
        rest = FROM.replace_all(&rest, blank).into_owned();
    }
    if row.is_some() {
        rest = ROW_NUMBER.replace(&rest, blank).into_owned();
    }
    let rest = SMALL.replace_all(&rest, blank);
    let says_more = |part: &Range<usize>| rest[part.clone()].chars().any(char::is_alphanumeric);
    // The part of a row that is about them, from the first name to the last.
    let parts = parts(text, dates);
    let has_name = |part: &Range<usize>| names.iter().any(|name| part.contains(&name.start));
    let about = match (row, parts.iter().position(has_name)) {
        (Some(_), Some(first)) => {
            let plain = |part: &&Range<usize>| !says_more(part);
            let from = parts[..first].iter().rev().take_while(plain).last();
            let last = parts.iter().rposition(has_name).unwrap_or(first);
            let to = parts[last + 1..].iter().take_while(plain).last();
            from.unwrap_or(&parts[first]).start..to.unwrap_or(&parts[last]).end
        }
        _ => 0..text.len(),
    };
    let plain = without(text, dates.iter().map(|date| &date.range));
    let plain = wording::without_asides(&plain) + &plain;
    let in_part = |at: usize| about.contains(&at);
    let of_another =
        |date: &DateMention| !in_part(date.range.start) && wording::may_be_days_off(text, date);
    Some(DaysOff {
        simple: !named.own
            || !OTHERWISE.is_match(&plain)
                && !in_part_of_break
                && !in_words_only
                && !says_more(&about)
                && !others.iter().any(of_another),
        named,
        dates: others
            .into_iter()
            .filter(|date| in_part(date.range.start))
            .collect(),
        weekdays: weekdays
            .into_iter()
            .filter(|(_, at)| in_part(at.start))
            .map(|(day, _)| day)
            .collect(),
    })
}

/// Tests that are held, not work that is handed in.
const TEST: &str = r"(?:quiz(?:zes)?|tests?|mid-?\s?terms?|exams?|examinations?|examens?|intra|partiels?|contr[ôo]les?|klausur|pr[üu]fung)";
const TEST_ZH: &str = "测验|測驗|小测|小測|考试|考試|期中";

/// "We review for the final exam": a class about a test, unless something is due.
pub(super) fn prepares_for_exam(words: &str) -> bool {
    static PREPARES: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)(?:review|revis|prepar|practi[cs])\w*\s+(?:\p{{L}}+\s+){{0,4}}{TEST}(?-u:\b)"
        ))
    });
    PREPARES.is_match(words) && !says_due(words)
}

/// Work that is due, and what else isn't a class on its day.
static HANDED_IN: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:due|deadlines?|drop|withdraw(?:al)?|submit(?:ted)?|submissions?|hand(?:ed)?[-\s]?in|take-?\s?home|last\s+day|opens?|closes?|posted|released|returned|available|grades?|marks|register|registration|enrol(?:l?ment)?|sign[-\s]?up|feedback|office\s+hours?|remises?|remettre|rendre|date\s+limite|abandon|soumettre|abgabe|abzugeben)(?-u:\b)|[ée]ch[ée]ance|d[ée]p[ôo]ts?(?-u:\b)|截止|提交|上交|交作[业業]|退课|退課|退选|退選|成绩|成績",
    )
});

/// Whether the words of a schedule row say that there is a class on its day: a test held then,
/// or a topic. Not days off, and not only work ("Essay 2", "Essay 2 due") or nothing at all.
pub(super) fn holds_class(words: &str) -> bool {
    says_of_day(words).contains(&OnDay::Class)
}

/// Words that say that something is due.
static DUE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:due|deadlines?|submit(?:ted)?|submissions?|hand(?:ed)?[-\s]?in|take-?\s?home|remises?|remettre|rendre|date\s+limite|soumettre|abgabe|abzugeben)(?-u:\b)|[ée]ch[ée]ance|d[ée]p[ôo]ts?(?-u:\b)|截止|提交|上交|交作[业業]",
    )
});

pub(super) fn says_due(words: &str) -> bool {
    DUE.is_match(words)
}

/// Names of work that is handed in.
static WORK_NAMES: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:(?:hw|ps)\d*|essays?|papers?|reports?|projects?|proposals?|drafts?|homework|assignments?|problem\s+sets?|psets?|reflections?|journals?|exercises?|bibliograph(?:y|ies)|outlines?|portfolios?|devoirs?|projets?|travaux|travail(?:\s+de\s+session)?|hausarbeit(?:en)?)(?-u:\b)|作[业業]|[论論]文",
    )
});

/// Names that are work only where it is due: "Quiz 3" and "小组报告" are held.
static WORK_NAMES_DUE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?i)(?-u:\b)(?:{TEST}|surveys?|questionnaires?|worksheets?|peer\s+reviews?|slides|rapports?|\w+(?:arbeit(?:en)?|berichte?s?|aufgaben?|bl[äa]tt(?:er)?))(?-u:\b)|[报報]告"
    ))
});

/// What else may stand beside a name of work.
static BESIDE_WORK: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?-u:\b)(?:the|an?|your|our|my|group|final|first|second|third|last|research|term|short|reading|annotated|individual|written|course|class|week|wk|semaine|woche|room|day|dates?|online|canvas|(?:web)?site|and|or|of|for|to|by|at|on|in|is|are|be|add|from|until|before|start|beginning|end|noon|midnight|[ap]m|one|two|three|four|five|et|le|la|les|du|des|de|en|finale?|und|der|die|das|dem|den|bis|(?:mon|tues|wednes|thurs|fri|satur|sun)days?|mon|tues?|wed|thu(?:rs?)?|fri|sat|sun)(?-u:\b)|[的及与與和第次前日周週本请請一二三四五]|[课課]程|[学學]期|期末|最[终終]",
    )
});

/// How far the words of a schedule row are about work, and not about a class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Work {
    /// They name something else too: "Conclusion; final paper due", "Review and feedback".
    #[default]
    No,
    /// Something is due, and no list of words knows what: "Case study 2 due", "Essay 3 due on
    /// Moodle", but also "Conclusion and final paper due".
    Perhaps,
    /// Nothing is left beside the work: "Essay 1 due", "Final paper", "Grades posted".
    Only,
}

pub(super) fn work(words: &str) -> Work {
    static COURSE_OUTLINE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:course|class)\s+outline|plan\s+de\s+cours"));
    // They may also stand in a topic: "Feedback loops", "Register and style".
    static WEAK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:feedback|grades?|marks|register|registration|enrol(?:l?ment)?|sign[-\s]?ups?|available|posted|opens?|closes?|returned|released|drop|withdraw(?:al)?|abandon|office\s+hours?)(?-u:\b)|成[绩績]|退[选選课課]",
        )
    });
    if wording::names_days_off(words).is_some_and(|named| named.own) || names_class(words).is_some()
    {
        return Work::No;
    }
    let dates = dates_in(words, None);
    let (mut names_work, mut perhaps) = (false, false);
    // Whether the part before names something else, which may be what is due: "Case study 2 (due)".
    let mut open = false;
    for part in parts(words, &dates) {
        let dates = dates.iter().filter(|date| part.contains(&date.range.start));
        let dates: Vec<Range<usize>> = dates
            .map(|date| date.range.start - part.start..date.range.end.min(part.end) - part.start)
            .collect();
        let mut rest = without(&words[part], dates.iter());
        rest = COURSE_OUTLINE
            .replace_all(&rest, "introduction")
            .into_owned();
        let due = says_due(&rest);
        rest = DUE.replace_all(&rest, " ").into_owned();
        let is_name = |names: &&Regex| due || !std::ptr::eq(*names, &*WORK_NAMES_DUE);
        let mut named = false;
        for names in [&*WORK_NAMES_DUE, &*WORK_NAMES, &*WEAK]
            .into_iter()
            .filter(is_name)
        {
            named |= names.is_match(&rest);
            rest = names.replace_all(&rest, " ").into_owned();
        }
        let more = BESIDE_WORK.replace_all(&rest, "");
        let more = more.chars().any(char::is_alphabetic);
        if open && (more || named) {
            return Work::No;
        }
        perhaps |= due && (more || open);
        open = !due && (more || open);
        names_work |= due || named;
    }
    match (open, perhaps, names_work) {
        (false, true, _) => Work::Perhaps,
        (false, false, true) => Work::Only,
        _ => Work::No,
    }
}

/// Whether a heading is only the name of some work ("Essay", "Rapport", "Laborbericht"): the
/// table under it lists work and no classes.
pub(super) fn is_name_of_work(heading: &str) -> bool {
    static MORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:rapports?|exercices?|s[ée]ries?|laboratoires?|comptes?[\s-]+rendus?|\w*berichte?)(?-u:\b)|[实實][验驗][报報]告|[项項]目",
        )
    });
    let mut rest = heading.to_string();
    let mut named = false;
    for names in [&*MORE, &*WORK_NAMES_DUE, &*WORK_NAMES] {
        named |= names.is_match(&rest);
        rest = names.replace_all(&rest, " ").into_owned();
    }
    let rest = BESIDE_WORK.replace_all(&rest, "");
    named && !rest.chars().any(char::is_alphabetic)
}

/// Whether a text names lectures as classes of their own ("Lectures: Wednesdays", "The lecture is
/// on ..."). Then "No seminar on October 14" may be about a group beside them.
pub(super) fn has_lectures(text: &str) -> bool {
    static LECTURES: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?im)(?:^|[^\p{L}])(no|any|guest|public|special|keine?)?\s*(?:lectures?|vorlesung(?:en)?|cours\s+magistra(?:l|ux))(?:\s*[:：|\t]|\s+(?:(?:is\s+|ist\s+)?(?:on|every|each|am|jeden|le)\s+(?:mon|tue|wed|thu|fri|mi|di|do|fr|lun|mar|mer|jeu|ven)\w*|are|will|meets?|takes?|runs?|goes|findet|finden)(?-u:\b))",
        )
    });
    // "Vorlesung (Di 10–12)" as a line of its own. (Not "Voraussetzung: Besuch der Vorlesung".)
    static HEADING: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?im)(?:^|[|\t])[\s#*_•·>+-]*(?:lectures?|vorlesung(?:en)?|cours\s+magistra(?:l|ux))[\s*_]*(?:\(|$)",
        )
    });
    let mut found = LECTURES.captures_iter(text);
    found.any(|found| found.get(1).is_none()) || HEADING.is_match(text)
}

/// Whether a statement calls off only a seminar: "No seminars on October 14".
pub(super) fn is_only_no_seminar(text: &str) -> bool {
    static NO: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:no\s+seminars?|keine?\s+seminare?|pas\s+d(?:e\s+|['’])s[ée]minaires?)(?-u:\b)",
        )
    });
    NO.is_match(text) && {
        let rest = NO.replace_all(text, " ");
        wording::names_days_off(&rest).is_none()
    }
}

/// Whether a row's words say only that there is nothing on its day: "OFF", "n/a", "Receso". Not
/// "No tutorials" (the lecture may be held), nor "TBA".
pub(super) fn is_off(words: &str) -> bool {
    static OFF: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\W*(?:off(?:\s+week)?|week\s+off|n/a|none|no\s+hay\s+clases?|semana\s+de\s+lectura|receso|feriado|semaine\s+d['’]étude|秋假|期中假|[复復][习習][周週])\W*$",
        )
    });
    let dates = dates_in(words, None);
    let mut parts = parts(words, &dates).into_iter().map(|part| &words[part]);
    parts.any(|part| OFF.is_match(part)) && !holds_class(words)
}

/// Whether a sentence names the weekday or the holiday of its day off, so that it isn't the week
/// that begins on that day: "No class on Monday, October 12", "October 12 is Thanksgiving".
pub(super) fn names_its_day(sentence: &str) -> bool {
    static HOLIDAY: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)\b(?:thanksgiving|good\s+friday|easter\s+monday|(?:labou?r|family|victoria|canada|remembrance|memorial|veterans|independence)\s+day|action\s+de\s+gr[âa]ce|vendredi\s+saint|lundi\s+de\s+p[âa]ques|karfreitag|ostermontag|pfingstmontag)\b|国庆节|國慶節",
        )
    });
    let mut dates = dates_in(sentence, None).into_iter();
    let names_weekday = dates.any(|date| date.start.weekday.is_some());
    HOLIDAY.is_match(sentence) || names_weekday && !wording::opens_with_date(sentence, None)
}

/// What a part of a row's words says of its day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnDay {
    Class,
    Work,
    Nothing,
}

/// What each part of a schedule row says; nothing at all where it names days off.
fn says_of_day(words: &str) -> Vec<OnDay> {
    static HELD: LazyLock<Regex> =
        LazyLock::new(|| regex(&format!(r"(?i)(?-u:\b){TEST}(?-u:\b)|{TEST_ZH}")));
    static WORK: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\W*(?:(?:the|your|group|final|first|second|research|term|short|reading)\s+)*(?:essays?|papers?|reports?|projects?|proposals?|drafts?|homework|hw|assignments?|problem\s+sets?|psets?|reflections?|journals?|exercises?|devoirs?|travaux|travail|hausarbeit|作业|作業)\s*(?:#|no\.?)?\s*\d{0,2}\W*$",
        )
    });
    // "Remembrance Day" may be any holiday.
    static A_DAY: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:mon|tues|wednes|thurs|fri|satur|sun)?day\W*$"));
    // Also "OFF", "No tutorials" and names of weeks off; what else a part says still counts
    // ("Off-campus visit").
    static SAYS_NOTHING: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:no\s+(?:tutorials?|labs?|hay\s+clases?)|none|off|n/a|x|semaine\s+d['’][ée]tude|semana\s+de\s+lectura|receso|feriado",
            r"|week|wk|semaine|woche|this|in|on|at|the|of|from|to|and|is|class|room|pm|am|tba|tbd|mon|tues?|wed|thu(?:rs?)?|fri|sat|sun|(?:mon|tues|wednes|thurs|fri|satur|sun)days?)(?-u:\b)\.?",
            r"|秋假|期中假|[复復][习習][周週]",
        ))
    });
    if wording::names_days_off(words).is_some_and(|named| named.own) {
        return Vec::new();
    }
    let dates = dates_in(words, None);
    let says = |part: Range<usize>| {
        let inside = dates
            .iter()
            .filter(|date| part.contains(&date.range.start))
            .map(|date| date.range.start - part.start..date.range.end.min(part.end) - part.start);
        let inside: Vec<Range<usize>> = inside.collect();
        let part = without(&words[part], inside.iter());
        if HANDED_IN.is_match(&part) || WORK.is_match(&part) {
            return OnDay::Work;
        }
        let said = SAYS_NOTHING.replace_all(&part, "");
        let other = !A_DAY.is_match(&part) && said.chars().any(char::is_alphabetic);
        match HELD.is_match(&said) || other {
            true => OnDay::Class,
            false => OnDay::Nothing,
        }
    };
    parts(words, &dates).into_iter().map(says).collect()
}

/// The date of a class, or of a test held then, when a statement says that there is one: "Midterm
/// test: October 28, in class", "Guest lecture on October 28", "moved from October 12 to October
/// 28". Not one that names the day only as the end of something, calls the class off, or says that
/// work is due.
pub(super) fn class_date(text: &str, mention: &DateMention) -> Option<DateMention> {
    static MEETS: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r"(?i)(?-u:\b)(?:class(?:es)?|lectures?|seminars?|sessions?|tutorials?|labs?|presentations?|meets?|meeting|cours|s[ée]ances?|s[ée]minaires?|vorlesung(?:en)?|sitzung(?:en)?|{TEST})(?-u:\b)|[课課]|讲座|講座|{TEST_ZH}"
        ))
    });
    static CALLED_OFF: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:no|not|never|cancell?ed|off|without|pas|aucune?|kein[ens]?|nicht|entf[äa]ll(?:t|en)|f[äa]ll(?:t|en))(?-u:\b)|n['’]t(?-u:\b)|停|不上|没有|沒有|取消",
        )
    });
    static UP_TO: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:by|before|after|since|until|till?|up\s+to|to|through|as\s+of|no\s+later\s+than|avant|apr[eè]s|depuis|jusqu['’]au|vor|nach|bis|seit)\s*(?:(?:the|le|dem|zum|week\s+of)\s*)*$",
        )
    });
    // "Postponed to October 28": that is its new day. "From October 12 to 28" is one range. The
    // day after "from" is the old one only right behind the verb: "moved online from October 28",
    // "moved to 11:00 from October 28" say how the class is held on that day.
    static MOVED: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:(?:moved|rescheduled|postponed|shifted)(?-u:\b)|(?:d[ée]plac|report)ée?s?\s)(?:.*(?-u:\b)(to|until|till)|(?:[\s,]|(?-u:\b)(?:again|temporarily|exceptionally|now|once|forwards?|backwards?|back|ahead|by|an?|one|two|weeks?|days?|encore|exceptionnellement)(?-u:\b))*(?-u:\b)(?:from|du))\s+(?:the\s+)?$",
        )
    });
    let clause = wording::clause(text, &mention.range);
    let words = &text[clause.clone()];
    if !MEETS.is_match(words) || CALLED_OFF.is_match(words) || HANDED_IN.is_match(words) {
        return None;
    }
    static GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^\s*(?:on(?:wards?)?|to\s+(?:room|online|zoom)|en\s+salle)(?-u:\b)")
    });
    let before = &text[clause.start..mention.range.start];
    let after = &text[mention.range.end..clause.end.max(mention.range.end)];
    match MOVED.captures(before).filter(|_| !GOES_ON.is_match(after)) {
        Some(moved) if moved.get(1).is_some() => Some(mention.clone()),
        Some(_) => mention.end.map(|end| DateMention {
            start: end,
            end: None,
            ..mention.clone()
        }),
        None => {
            let day_off = wording::names_days_off(words).is_some_and(|named| named.own);
            (!UP_TO.is_match(before) && !day_off).then(|| mention.clone())
        }
    }
}

/// The parts of a row between its punctuation marks, not those inside a date.
fn parts(text: &str, dates: &[DateMention]) -> Vec<Range<usize>> {
    let in_date = |at: usize| dates.iter().any(|date| date.range.contains(&at));
    let mut parts = Vec::new();
    let mut from = 0;
    for (at, c) in text.char_indices() {
        let ends = matches!(
            c,
            '|' | '\n'
                | '\t'
                | ';'
                | '；'
                | '.'
                | '。'
                | ':'
                | '：'
                | ','
                | '，'
                | '('
                | ')'
                | '（'
                | '）'
                | '–'
                | '—'
        ) || text[at..].starts_with(" - ");
        if ends && !in_date(at) {
            parts.push(from..at);
            from = at + c.len_utf8();
        }
    }
    parts.push(from..text.len());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::parse::find_dates;

    /// Last or first, month, day, and "" for a clear statement of the whole course's.
    fn said(text: &str) -> Vec<(&'static str, u32, u32, &'static str)> {
        let found = class_days(text, &find_dates(text, None)).into_iter();
        let words = |said: ClassDay| {
            let how = match (said.clear, said.part) {
                (true, false) => "",
                (true, true) => "part",
                (false, _) => "unclear",
            };
            let which = if said.last { "last" } else { "first" };
            (which, said.on.month, said.on.day, how)
        };
        found.map(words).collect()
    }

    #[test]
    fn a_cell_dates_something_else_by_the_last_class() {
        let only = |text: &str| {
            let at = text.find("last class").unwrap();
            only_dates_a_cell(text, &(at..at + "last class".len()))
        };
        for text in [
            "Final paper\tone week after the last class\tDec 8",
            "Final paper | one week after the last class (5 pm) | Dec 8",
        ] {
            assert!(only(text), "{text}");
        }
        for text in [
            // The day in the cell is the class's.
            "Final paper\tbefore the last class (December 1)\t30%",
            // No cell, or one that names the class itself.
            "The final paper is due one week after the last class.",
            "Week 12\tlast class\tDec 1",
        ] {
            assert!(!only(text), "{text}");
        }
    }

    #[test]
    fn a_simple_statement_calls_a_day_the_first_or_the_last_class() {
        let (first, last) = (("first", 9, 8, ""), ("last", 12, 8, ""));
        for (text, expected) in [
            ("Our first class is on September 8.", vec![first]),
            ("September 8: first class", vec![first]),
            (
                "We meet for the first time on Tuesday, September 8.",
                vec![first],
            ),
            ("First lecture of the term: September 8", vec![first]),
            (
                "The first class is on September 8 at 15:00 in the boat house.",
                vec![first],
            ),
            (
                "We start on September 8 and finish on December 8.",
                vec![first, last],
            ),
            (
                "The first class is on September 8 and the last one is on December 8.",
                vec![first, last],
            ),
            (
                "Classes run from September 8 to December 8.",
                vec![first, last],
            ),
            ("Le cours commence le 8 septembre.", vec![first]),
            ("Première séance : 8 septembre", vec![first]),
            ("Dernier cours : 8 décembre", vec![last]),
            ("Erste Sitzung: September 8", vec![first]),
            ("本课9月8日（星期二）开课，12月8日结课。", vec![first, last]),
            // Of a part of the course.
            (
                "Last class before the winter break: December 8",
                vec![("last", 12, 8, "part")],
            ),
            (
                "We meet again on September 8.",
                vec![("first", 9, 8, "part")],
            ),
            (
                "Classes resume on September 8.",
                vec![("first", 9, 8, "part")],
            ),
        ] {
            assert_eq!(said(text), expected, "{text}");
        }
    }

    #[test]
    fn a_statement_that_says_more_proves_nothing() {
        let unclear = |which, month, day| (which, month, day, "unclear");
        let first = unclear("first", 9, 8);
        for (text, expected) in [
            (
                "September 8 first class, October 20 test",
                vec![first, unclear("first", 10, 20)],
            ),
            ("The first class was on September 8.", vec![first]),
            ("The first class isn't on September 8.", vec![first]),
            (
                "The first class of section 2 is on September 8.",
                vec![first],
            ),
            ("Labs: Tuesdays, first meeting September 8", vec![first]),
            (
                "The first class, postponed by a week, is on September 8.",
                vec![first],
            ),
            (
                "The last class has been moved from December 1 to December 8.",
                vec![unclear("last", 12, 1), unclear("last", 12, 8)],
            ),
            (
                "Our first class takes us to the museum, so bring a coat; September 8.",
                vec![first],
            ),
            (
                "Classes begin on September 8, and the homework help starts then and ends on December 8.",
                vec![first, unclear("first", 12, 8)],
            ),
            (
                "The university's last day of classes is December 8.",
                vec![unclear("last", 12, 8)],
            ),
        ] {
            assert_eq!(said(text), expected, "{text}");
        }
        // Nothing of the sort.
        for text in [
            "The last meeting before the break is on December 8.",
            "We meet on Tuesday, September 8.",
            "November 2: first class after reading week",
            "The first essay is due on September 8.",
            "Tutorials begin on September 8.",
            "The course ends on December 8 with the final exam.",
            "Read this before the first class: September 8.",
            "The essay is due on December 14, a week after we finish.",
        ] {
            assert_eq!(said(text), [], "{text}");
        }
    }

    #[test]
    fn a_rows_words_call_its_day_a_class() {
        for (row, expected) in [
            ("Last class", Some(true)),
            ("First class: welcome", Some(false)),
            ("Showing our maps (last class)", Some(true)),
            ("### Week 13 · Last class", Some(true)),
            ("Review for the last class test", None),
            ("Last class of section 2", None),
            ("No last class", None),
            ("13\tDec 1\tLast class\tDH 2060", Some(true)),
            ("13\tDec 1\tLast class\tmoved to Dec 8", None),
            ("13 | Dec 1 | Last class | moved to Dec 8", None),
            ("First and last class", None),
        ] {
            assert_eq!(names_class(row), expected, "{row}");
        }
    }

    #[test]
    fn what_a_rows_words_say_of_work() {
        for (words, is) in [
            ("Essay 1 due", Work::Only),
            ("Final paper", Work::Only),
            ("Essay outline and bibliography due", Work::Only),
            ("Grades posted", Work::Only),
            ("Case study 2 due", Work::Perhaps),
            ("Essay 3 due on Moodle", Work::Perhaps),
            ("Grelbin 3 due", Work::Perhaps),
            ("Conclusion and final paper due", Work::Perhaps),
            ("Remise du poster", Work::Perhaps),
            ("提交海报", Work::Perhaps),
            ("Grelbin 3", Work::No),
            ("Conclusion; final paper due", Work::No),
            ("Make-up class; final paper due", Work::No),
            ("Last class - final paper due", Work::No),
            ("Review and feedback", Work::No),
            ("Maps and globes", Work::No),
        ] {
            assert_eq!(work(words), is, "{words}");
        }
    }

    #[test]
    fn a_heading_that_is_only_the_name_of_some_work() {
        for heading in [
            "Essay",
            "Paper",
            "Rapport",
            "Laborbericht",
            "Hausarbeit",
            "Compte rendu",
            "实验报告",
        ] {
            assert!(is_name_of_work(heading), "{heading}");
        }
        for heading in [
            "",
            "Day",
            "Class",
            "Session",
            "Lecture",
            "Unit",
            "Module",
            "Topic",
            "Theme",
            "#",
            "Month",
            "Thema",
            "Vorlesung",
            "课题",
        ] {
            assert!(!is_name_of_work(heading), "{heading}");
        }
    }

    #[test]
    fn the_weekdays_on_which_the_class_meets() {
        use Weekday::*;
        for (text, expected) in [
            ("Lectures: Thursdays, 1-3 pm", vec![Thu]),
            ("Lectures: Mondays and Wednesdays, 10-11", vec![Mon, Wed]),
            ("We meet every Thursday.", vec![Thu]),
            ("Class | Tue/Thu 1:00 | Room 5", vec![Tue, Thu]),
            ("Classes: MWF 9:00", vec![Mon, Wed, Fri]),
            ("Lecture TTh 10-12", vec![Tue, Thu]),
            ("Class meets Monday to Thursday.", vec![Mon, Tue, Wed, Thu]),
            ("Cours : le mardi de 13 h à 16 h", vec![Tue]),
            ("上课时间：每周二 14:00", vec![Tue]),
            ("Lectures: Tuesdays. Labs: Fridays.", vec![Tue]),
            // Not the class, not every week, or none.
            ("Tutorials: Fridays, 2 pm", vec![]),
            ("Office hours: Mondays 2-4 pm", vec![]),
            ("No classes on Monday, October 12", vec![]),
            ("There is no class on Mondays in November.", vec![]),
            ("Our first class is on Tuesday, September 8.", vec![]),
            ("First lecture: Tuesday, September 8", vec![]),
            ("The lecture on Monday is about rivers.", vec![]),
            ("The class on Monday is cancelled.", vec![]),
            ("The course pack is sold on Mondays.", vec![]),
        ] {
            assert_eq!(class_weekdays(text), expected, "{text}");
            if expected.is_empty() {
                assert_eq!(bare_weekdays(text), [], "{text}");
            }
        }
    }

    #[test]
    fn weekdays_with_a_time_may_be_the_classes() {
        use Weekday::*;
        for (text, expected) in [
            ("Tues & Thurs 2:30-3:45 pm, Room 204", vec![Tue, Thu]),
            ("TuTh 10:00-11:15", vec![Tue, Thu]),
            ("Tues. and Thurs., 2:30", vec![Tue, Thu]),
            ("Days/Time: T/Th", vec![Tue, Thu]),
            ("When: Tuesdays and Thursdays", vec![Tue, Thu]),
            (
                "Final exam period: December 9-22\nMWF 9:00",
                vec![Mon, Wed, Fri],
            ),
            ("Thursday", vec![]),
            ("Thursday, December 3, 2:30 pm", vec![]),
            ("Office hours\nThursdays 2-3 pm", vec![]),
            ("Final exam: Thursday 2-5 pm", vec![]),
        ] {
            assert_eq!(bare_weekdays(text), expected, "{text}");
        }
    }

    #[test]
    fn a_rows_date_may_stand_for_its_week() {
        let is = |row: &str, headings: Option<&[&str]>, title: Option<&str>| {
            let headings: Option<Vec<String>> =
                headings.map(|all| all.iter().map(|cell| cell.to_string()).collect());
            let date = &find_dates(row, None)[0];
            is_a_weeks(row, date, headings.as_deref(), title)
        };
        for row in [
            "Week 1 (week of Sept 8): topic",
            "Week 1, beginning Sept 8: topic",
            "Week 1 ending Sept 11: topic",
            "1 | w/c Sept 7 | topic",
            "1 | Lab | Sept 10",
        ] {
            assert!(is(row, None, None), "{row}");
        }
        let row = "1 | Sept 10 | topic";
        for column in ["Week of", "Week beginning", "w/e", "Starting", "Lab date"] {
            assert!(is(row, Some(&["Week", column, "Topic"]), None), "{column}");
        }
        for title in ["Lab schedule", "Tutorials"] {
            assert!(is(row, None, Some(title)), "{title}");
        }
        for (columns, title) in [
            (["Week", "Date", "Topic"], None),
            (["Week", "Date", "Lab"], Some("Schedule")),
            (["Week", "Lecture", "Labs"], Some("Lectures and labs")),
        ] {
            assert!(!is(row, Some(&columns), title), "{columns:?}");
        }
    }

    #[test]
    fn words_for_days_off_and_nothing_else() {
        let off = |text: &str| days_off(text, &find_dates(text, None), None);
        for text in [
            "No class on October 13.",
            "There are no classes on October 12 (Thanksgiving).",
            "Reading week (Week 8): October 26–30",
            "October 26-30: fall break, no lectures",
            "Pas de cours le 13 octobre",
            "Thanksgiving | October 12 | no class",
            "10月12日放假。",
            "Our class on October 13 is cancelled.",
        ] {
            let off = off(text).unwrap();
            assert!(off.simple && off.named.own, "{text}: {off:?}");
            assert_eq!((off.dates.len(), off.weekdays.len()), (1, 0), "{text}");
        }
        for text in [
            "There will not be a class on October 13.",
            "We have class every week except October 13.",
            "No class on October 12, next class is Monday, October 19.",
            "No class on October 12, instead we meet on October 14.",
            "October 12 is not a holiday.",
            "Reading week is cancelled.",
            "No class the week after reading week.",
            "No class on the last day of October.",
            "No classes until October 28.",
            "No classes from October 13.",
            // Digits that may be a date.
            "No class on 10-13-2026.",
            "No class on 13.10 and on 14.10",
            "No class on 6/10",
            "2026.10.13停课",
        ] {
            assert!(!off(text).unwrap().simple, "{text}");
        }
        // A weekday without a date.
        let tuesday = off("No class on October 13 or on Tuesday.").unwrap();
        assert_eq!(tuesday.weekdays, [Weekday::Tue]);
        // They only date something else, or there are none.
        let after = off("The test is in the week after reading week.").unwrap();
        assert!(after.simple && !after.named.own);
        for text in [
            "We meet on October 13.",
            "Essay 1 is not due on October 13.",
            // "No" and "in class" are two cells.
            "Quiz 1\tno\tin class\tOctober 13",
            "Quiz 1 | no | in class | October 13",
        ] {
            assert_eq!(off(text), None, "{text}");
        }
    }

    #[test]
    fn of_a_row_only_the_part_about_days_off_counts() {
        let off = |row: &str| {
            let dates = find_dates(row, None);
            days_off(row, &dates, Some(&dates[..1])).unwrap()
        };
        for (row, dates, weekdays) in [
            ("Week 6 (Oct 12–16): Cells; no class on Monday", 0, 1),
            ("Week 6 (Oct 12–16): Cells (no class on October 12)", 1, 0),
            ("6 | Oct 13 | No class | Read chapter 5", 0, 0),
            ("Week 6 (Oct 13): No seminar, Smith away", 0, 0),
            (
                "6 | Oct 12–16 | Thanksgiving, no class Monday; essay due October 16",
                0,
                1,
            ),
        ] {
            let off = off(row);
            assert!(off.simple, "{row}: {off:?}");
            assert_eq!(
                (off.dates.len(), off.weekdays.len()),
                (dates, weekdays),
                "{row}"
            );
        }
        for row in [
            "6 | Oct 13 | No class, except the lab",
            "6 | Oct 13 | No class, but we meet on October 15",
            "6 | Oct 13 | Customs of holidays",
            "6 | Oct 13 | Not a holiday",
        ] {
            assert!(!off(row).simple, "{row}");
        }
    }

    #[test]
    fn the_final_exam_is_called_one() {
        for (text, one, period) in [
            ("Final exam: December 15", true, true),
            ("Examen final : 15 décembre", true, false),
            ("期末考试：12月15日", true, true),
            ("Final exam period: December 9–22", true, true),
            ("Exam period: December 9–22", false, true),
            ("Exams: December 9–22", false, false),
            ("Take-home final exam due December 15", false, true),
            ("Midterm exam period: October 19–23", false, false),
            ("Final paper: December 15", false, false),
        ] {
            assert_eq!(names_final_exam(text, None), one, "{text}");
            assert_eq!(names_final_exams(text), period, "{text}");
        }
        // Of two dates, the one that is the exam's.
        let text = "Abschlussklausur (Anmeldung bis 15.01.2027): 09.02.2027";
        let on =
            |day: u32| names_final_exam(text, NaiveDate::from_ymd_opt(2027, day / 100, day % 100));
        assert_eq!((on(209), on(115)), (true, false));
        // A date isn't the number of a second sitting.
        let on = NaiveDate::from_ymd_opt(2027, 2, 2);
        assert!(names_final_exam("Abschlussklausur: Termin 2.2.2027", on));
        assert!(!names_final_exam(
            "Abschlussklausur, Termin 2: 2.2.2027",
            on
        ));
    }

    #[test]
    fn a_row_holds_the_final_exam_when_nothing_else_is_on_its_day() {
        let on = NaiveDate::from_ymd_opt(2026, 12, 7);
        for row in [
            "14 | Dec 7 | Final exam",
            "Final exam | 14 | Dec 7",
            "14 | Dec 7 | Final exam (2 hours)",
            "Dec 7, 2 pm: Final exam",
            "Dec 7, 2-5 pm, Room 204: Final exam. The seats are TBA.",
        ] {
            assert!(holds_final_exam(row, on), "{row}");
        }
        for row in [
            "14 | Dec 7 | Harbours, final exam",
            "14 | Dec 7 | Harbours; final exam on Dec 14",
            "14 | Dec 7 | Harbours | Final exam",
            "Week 14 (Dec 7): Conclusion and final exam",
            "Week 14 (Dec 7): Final exam review",
            "Week 14 (Dec 7): Final exam not yet scheduled",
            "Final exam questions: 14 | Dec 7",
            "14 | Dec 7 | Final exam, due on Moodle",
            "Final exam: Harbours and coasts | Dec 7",
        ] {
            assert!(!holds_final_exam(row, on), "{row}");
        }
    }

    #[test]
    fn a_whole_statement_says_that_there_is_no_final_exam() {
        for text in [
            "There is no final exam.",
            "Last class: 8 December. No final exam.",
            "There is **no final exam** in this course.",
            "This course has no final exam, only a paper.",
            "Two essays and no final exam",
            "The course does not have a final exam.",
            "There is no final exam. The portfolio replaces it.",
            "No final exam / 没有期末考试",
            "本课程不安排期末考试，期末提交论文。",
            "Il n'y a pas d'examen final.",
            "Aucun examen final, mais un travail final.",
            "Es findet keine Abschlussklausur statt.",
            "Two essays, a group project, no final exam.",
            "Section B: no final exam. This course has no final exam at all; no final exam.",
            // A cell of its own.
            "Final exam\t0%\tNo final exam in this course",
            "Exams\tno final exam\ttwo essays",
        ] {
            assert!(says_no_final_exam(text), "{text}");
        }
        for text in [
            "No final exam will be given early.",
            "There is no final exam review session.",
            "There is no final exam for auditors.",
            "There is no final exam for the evening section.",
            "There is no final exam in Section B.",
            "Section B has no final exam.",
            "The evening section has no final exam, only a paper.",
            "Evening section: no final exam.",
            "Undergraduate students: no final exam.",
            "Section B: There is no final exam.",
            "For the evening class, there is no final exam.",
            "Auditors: no final exam.",
            "B 班：没有期末考试。",
            "There is no final exam in December.",
            "There is no quiz this week.",
            "There is no midterm exam in this course.",
            "There is no final quiz. The final exam stays as it is.",
            "There is no exam this week.",
            "If you do not have a final exam conflict, you write in Hall A.",
            "You will not have a final exam if your average is above 90%.",
            "Auditors write no final exam.",
            "Students without a final exam grade receive an F.",
            "没有期末考试成绩者，总评记零分。",
            "Pas d'examen final différé sans motif valable.",
            "Aucun examen final ne sera reporté.",
            "Keine Abschlussklausur wird vorgezogen.",
            "Is there no final exam in this course?",
            "No final exam in this course? There is one.",
            "Poll: no final exam in this course, or keep the one on December 16?",
            "FAQ: No final exam in this course? Yes, there is one.",
            "For anyone who does the capstone project, there is no final exam.",
            "For exchange students, there is no final exam in this course.",
            "The final exam is cancelled, and we will reschedule it soon.",
            "Dans le laboratoire, il n'y a pas d'examen final.",
            "In der Übung: keine Abschlussklausur.",
            "在实验课中，没有期末考试。",
        ] {
            assert!(!says_no_final_exam(text), "{text}");
        }
    }

    /// The card shows the whole sentence, and nothing of the ones around it.
    #[test]
    fn the_sentence_without_a_final_exam_is_quoted() {
        for (text, expected) in [
            (
                "Last class: 8 December. No final exam. See you!",
                "No final exam",
            ),
            (
                "Hello all!\nAs you know, there is no final exam in this course, only a paper.\nBye",
                "As you know, there is no final exam in this course, only a paper",
            ),
            (
                "Two essays and no final exam",
                "Two essays and no final exam",
            ),
            (
                "大家好。本课程不安排期末考试，期末提交论文。谢谢！",
                "本课程不安排期末考试，期末提交论文",
            ),
            (
                "Merci ! Aucun examen final, mais un travail final.",
                "Aucun examen final, mais un travail final",
            ),
        ] {
            assert_eq!(no_final_exam(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn a_final_exam_that_is_cancelled_is_none() {
        for text in [
            "The final exam is cancelled.",
            "The final exam has been canceled.",
            "The final exam on December 14 is cancelled.",
            "FINAL EXAM CANCELLED",
            "We won't have a final exam.",
            "There will not be a final exam.",
            "There isn't a final exam.",
            "期末考试取消",
            "本课程期末考试已取消。",
            "There's no final exam in this class.",
            "In diesem Kurs findet keine Abschlussklausur statt.",
            "本课程不安排期末考试，改为提交期末论文。",
        ] {
            assert!(no_final_exam(text).is_some(), "{text}");
        }
        for text in [
            "The final exam review is cancelled.",
            "The office hours before the final exam are cancelled.",
            "The final exam is cancelled if fewer than five students register.",
            "The final exam for section 2 is cancelled.",
            "The final exam is not cancelled.",
            "The final exam on December 14 is cancelled for the evening section.",
            "If you take the project option, there is no final exam.",
            "There is no final exam unless the class votes for one.",
            "It is not true that there is no final exam.",
            "Si vous choisissez le projet, il n'y a pas d'examen final.",
            "Wenn Sie das Projekt wählen, gibt es keine Abschlussprüfung.",
            "如果选择做项目，就没有期末考试。",
            "Lab: no final exam.",
            "Tutorials: there is no final exam.",
            "Lab section – no final exam",
            "In the lab, there is no final exam.",
            "实验课没有期末考试。",
            "For students who choose the project, there is no final exam.",
            "Project option: no final exam.",
            "The final exam on December 14 is not cancelled.",
            "The final exam scheduled for December 14 has not been cancelled.",
            "The final exam on December 14 may be cancelled.",
            "There was no final exam last year.",
            "上学期没有期末考试。",
            "原定12月14日的期末考试已取消，改为12月16日。",
        ] {
            assert_eq!(no_final_exam(text), None, "{text}");
        }
    }
}
