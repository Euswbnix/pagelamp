//! Whether an announcement says plainly on which day the final exam is (docs/design/
//! v0.3-course-calendar.md §7.10). A sync asks the student about such a day only: the scan also reads
//! days that only stand near the exam's name, as an outline has words of many forms. Pure.

use std::ops::Range;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;

use super::forms::{self, FINAL_EXAM};
use super::wording;
use crate::dates::parse::{DateMention, NumericOrder, dates_in, with_bars};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid exam regex")
}

/// Between two days of one exam that has parts: "on December 14 and the written part on December
/// 16", "section 1 on December 14, section 2 on December 16", "December 14 or 16".
static PARTS: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^(?:[\s,;:/&()（）.–—-]",
        r"|(?-u:\b)(?:(?:practical|theory|lab|listening|speaking|multiple[\s-]choice|essay)\s+(?:parts?|sections?|half|component)|(?:last\s+names?|surnames?|students?|names?)(?:\s+[a-z](?:\s*[–-]\s*[a-z])?)?",
        r"|and|or|the|is|are|on|at|for|in|of|our|[ap]m|noon|\d{1,2}(?:[:.h]\d{2})?|first|second|third|other|one|parts?|half|sections?|groups?",
        r"|stream|cohort|morning|afternoon|evening|oral|written|[a-z]|[ivx]+|(?:mon|tues|wednes|thurs|fri|satur|sun)day",
        r"|et|ou|la|le|les|de|du|partie|[ée]crite?|orale?|groupe|premi[èe]re?|deuxi[èe]me|seconde?|(?:lun|mar|mercre|jeu|vendre|same)di|dimanche",
        r"|und|oder|der|die|das|am|teil|schriftliche[rn]?|m[üu]ndliche[rn]?|gruppe|erste[rn]?|zweite[rn]?|(?:mon|diens|donners|frei|sams|sonn)tag|mittwoch)(?-u:\b)",
        r"|[和与與及或、，；]|笔试|筆試|口试|口試|部分|[组組班]|第|[一二三]|在)*$",
    ))
});

/// A word that joins the days of two parts, or names a part. ("Final exam: December 14, December 20
/// grades" has one day of it.)
static JOINS: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[&/和与與及或、]|[组組班]|部分|[笔筆口][试試]|(?-u:\b)(?:and|or|et|ou|und|oder|parts?|half|sections?|groups?|stream|cohort|oral|written|students?|names?|surnames?",
        r"|partie|[ée]crite?|orale?|groupe|teil|schriftliche[rn]?|m[üu]ndliche[rn]?|gruppe)(?-u:\b)",
    ))
});

/// The days of one exam around `at` (an index into `dates`): itself, and those beside it that are
/// days of its other parts.
pub(super) fn days_of_parts(text: &str, dates: &[DateMention], at: usize) -> Range<usize> {
    // "Quiz on December 4 and December 14: final exam": only a list that begins its statement.
    static BEGINS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:^|[.!?:;,|，。：；\n])\s*(?:(?:on|le|am|[在于於])\s*)?(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?\s*)?$",
        )
    });
    let goes_on = |pair: &&[DateMention]| {
        let between = text.get(pair[0].range.end..pair[1].range.start);
        let joins = |between: &str| PARTS.is_match(between) && JOINS.is_match(between);
        pair.iter().all(|date| date.end.is_none()) && between.is_some_and(joins)
    };
    let after = dates[at..].windows(2).take_while(goes_on).count();
    let before = dates[..=at].windows(2).rev().take_while(goes_on).count();
    let first = at - before;
    let begins = BEGINS.is_match(&text[..dates[first].range.start]);
    let has_name = FINAL_EXAM.is_match(&text[..dates[first].range.start]);
    let first = if begins || has_name { first } else { at };
    first..at + after + 1
}

/// Whether the words right after a day make it that of a later exam, or of something else: "and March
/// 30 (make-up)", "and December 21 is when grades are posted".
pub(super) fn is_anothers(after: &str) -> bool {
    static LATER: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^[\s(（:：,–—-]*(?:(?:for|the|as|f[üu]r|die|als|pour|la)\s+)*(?:make-?\s?up|deferr(?:ed|al)|resits?|retakes?|supplement\w*|alternat(?:e|ive)|conflicts?|backup",
            r"|nach(?:hol|schreib)\w*|nachklausur\w*|wiederhol\w*|ersatz\w*|zweittermin|rattrapage|reprise|diff[ée]r[ée]e?|[补補缓緩重][考])",
        ))
    });
    LATER.is_match(after) || is_something(after)
}

/// "December 10 is our review session", "December 21 is when grades are posted", "12月10日复习课".
fn is_something(after: &str) -> bool {
    static IS: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:,?\s*20\d\d(?-u:\b))?[\s,:–—-]*(?:(?:is|are|was|will\s+be)\s+(?:only\s+)?(?:our|your|the|an?|when|for|reserved|free|no)(?-u:\b)|(?:est|sera)\s+(?:notre|la|le|une?)(?-u:\b)|ist\s+(?:die|der|das|unsere?|eine?)(?-u:\b))",
            r"|^(?:日|号|號)?\s*(?:是|为|為)?(?:[复複][习習]|答疑|模[拟擬]|成[绩績]|[报報]名|[补補]考|截止)",
        ))
    });
    IS.is_match(after)
}

/// Words beside the exam's name or its day that are about something else: "(grades posted)", "final
/// exam help session".
fn names_something_else(words: &str) -> bool {
    static ELSE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:reviews?|revision|help|q\s?&\s?a|questions?|practice|mock|sample|prep(?:aration)?|grades|marks|results?|solutions?|posted|released?|returned|registration|sign-?up|deadline|due|office\s+hours|viewing|feedback|seating|walk\s+through|for\s+[a-z]{2,5}\s?-?\d{2,4}",
            r"|r[ée]visions?|notes|inscription|corrig[ée]|anmeldung|einsicht\w*|noten|ergebnisse|fragestunde|[üu]bung\w*)(?-u:\b)|[复複][习習]|答疑|模[拟擬]|成[绩績]|分[数數]|[查阅閱評评][卷分]|[讲講][评評]|[报報]名",
        ))
    });
    ELSE.is_match(words)
}

/// Words without the names of an exam's parts: "has two parts: the oral part is on".
fn without_parts(words: &str) -> String {
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?:has|in)\s+(?:two|2)\s+(?:parts?|sections?|halves|sittings|groups?)|(?:(?:practical|theory|lab|listening|speaking|multiple[\s-]choice|essay|oral|written|first|second|morning|afternoon|evening)\s+)?(?:parts?|sections?|groups?|half)(?:\s+(?:[a-z]|\d{1,2}|[ivx]+))?",
            r"|(?:last\s+names?|surnames?|students?)(?:\s+[a-z](?:\s*[–-]\s*[a-z])?)?|oral|[ée]crite?|orale?|partie|groupe|teil|gruppe|schriftliche[rn]?|m[üu]ndliche[rn]?|erste[rn]?|premi[èe]re?)(?-u:\b)|笔试|筆試|口试|口試|部分|[组組班]|第",
        ))
    });
    PART.replace_all(words, " ").into_owned()
}

/// What stands before the exam's name in its sentence: nothing, a mark, or words after which a new
/// statement begins, or that say that it is held or when; perhaps with words for the exam itself.
/// Not "Office hours before the final exam", "Topics of the final exam".
fn is_its_subject(before: &str, between: &str) -> bool {
    static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?:^|[|\n\t:：,，;；.!?。()（）–—*_#>•·]|\s-",
            r"|(?-u:\b)(?:that|and|but|so|because|since|as|while|now|also|then|however|reminder|note|update|correction|news|notice|finally|yes|today)",
            r"|(?-u:\b)(?:write|writes|writing|hold|holds|holding|have|has|having|sit|sits|take|takes|is|are|be|run|give|schedul(?:e|es|ed|ing)|reschedul(?:e|es|ed|ing)|mov(?:e|es|ed|ing)|postpon(?:e|es|ed|ing)|set|fix(?:es|ed)?|chang(?:e|es|ed|ing)|confirm(?:s|ed)?|announce[sd]?)",
            r"|(?-u:\b)(?:date|dates|day|time|place|schedule|details|information|info)\s+(?:of|for|and\s+place\s+(?:of|for))",
            r"|(?:^|[.:!?\n])\s*(?:about|regarding|concerning|re|as\s+for)",
            r"|(?-u:\b)(?:que|et|mais|donc|car|aura|avons|aurons|date\s+d(?:e|u)|dass|und|aber|schreiben|haben|termin)",
            r"|的|是|了|为|為|日期|通知|提醒|更正|本[课課]程?|我们|我們|今年|[学學]期",
            r")[\s*_]*",
            r"(?:(?:the|our|your|this|a|an|one|course['’]?s?|class['’]?s?|upcoming|written|oral|cumulative|comprehensive|in-person|online|official|actual|new|only|fall|autumn|winter|spring|summer|term|semester|\d{4}|(?:two|three|\d)-hour|\d{1,3}\s*%|l|d|un|une|le|notre|votre|cet|die|der|eine|unsere|diese)(?-u:\b)['’]?[\s*_]*)*$",
        ))
    });
    // "See you at the final exam on December 14": its own day, whatever comes before.
    static AT: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:at|in|to|during)\s+(?:the|our|your|this)[\s*_]*$"));
    static ON: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^[\s*_]*on\s+(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?\s+)?$")
    });
    // "The schedule for the final exam is out on December 2."
    static ABOUT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:schedule|details|information|info|place|room)\s+(?:of|for)\s+(?:(?:the|our|your|this)\s+)?$",
        )
    });
    static MARK: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\s*_]*(?:[:：–—-]|$)"));
    if ABOUT.is_match(before) && !MARK.is_match(between) {
        return false;
    }
    SUBJECT.is_match(before) || AT.is_match(before) && ON.is_match(between)
}

/// Whether the words between the exam's name and its day only say that it is held then.
fn says_it_is_on(between: &str) -> bool {
    // "in the Demo Hall", "in room 204", "in DH 110"; and "after all"
    static PLACE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)after\s+all(?-u:\b)|(?-u:\b)(?:in|at)\s+(?:(?:the|our)\s+)?(?:(?:[\w'’-]+\s+){0,3}(?:halls?|gym(?:nasium)?|cent(?:re|er)|theat(?:re|er)|auditorium|building|library|classrooms?)",
            r"|(?:(?:lecture|usual|same|our|class)\s+)*rooms?(?:\s+[a-z]{0,3}\s?-?\d{1,4}[a-z]?)?|[A-Z]{2,4}\s?-?\d{1,4}[a-z]?)(?-u:\b)",
        ))
    });
    static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:[a-zàéü]|is|are|was|will|be|being|has|have|been|it|its|which|that|this|and|the|our|your|a|an|on|at|for|to|as|in|of|from|by|with|out",
            r"|held|hold|takes?|taking|place|written|happens?|starts?|begins?|runs?|falls?|remains?|stays?|given|assigned|conducted|administered|slot|sitting|scheduled|set|fixed|planned|confirmed|official(?:ly)?|final(?:ly)?|finali[sz]ed|announced",
            r"|(?:re-?)?scheduled|moved|changed|shifted|pushed|postponed|brought|forward|back|up|ahead|earlier|later|new|instead|now|again|still|already|just|also|only|still|actually|therefore",
            r"|dates?|days?|times?|room|location|details|schedule|exam|course|class|term|semester|year|person|online|campus|worth|grade|mark|marks|cumulative|comprehensive|closed|open|book|hours?|minutes?|long",
            r"|one|two|three|noon|[ap]m|morning|afternoon|evening|week|finals|registrar|university|school|faculty|department|(?:mon|tues|wednes|thurs|fri|satur|sun)days?|mon|tues?|wed|thurs?|fri|sat|sun",
            r"|est|sera|aura|[ée]t[ée]|lieu|se|tient|tiendra|d[ée]roulera|le|la|les|du|de|des|au|en|et|une?|notre|pr[ée]vue?|pour|confirm[ée]e?|fix[ée]e?|d[ée]plac[ée]e?|report[ée]e?|maintenant|salle|heures?|date|personne|(?:lun|mar|mercre|jeu|vendre|same)di|dimanche",
            r"|ist|wird|wurde|findet|am|um|der|die|das|den|auf|im|und|jetzt|nun|neuer|termin|verschoben|verlegt|geschrieben|geplant|angesetzt|datum|uhr|raum|statt|(?:mon|diens|donners|frei|sams|sonn)tag|mittwoch)$",
        ))
    });
    // "will be held after December 10", "is in the week of"; "was announced on December 2".
    static NOT_THEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:after|by|before|since|until|till|around|near|about|from|nach|vor|bis|seit|apr[èe]s|avant|vers)\s+(?:(?:the|le|dem)\s+)?(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?\s*)?$",
            r"|(?-u:\b)(?:will|to)\s+(?:\w+\s+)?be\s+(?:\w+\s+)?(?:announced|confirmed|posted|published|released|shared|out|known|available|decided|finali[sz]ed)(?-u:\b)",
            r"|(?-u:\b)(?:announced|confirmed|posted|published|released|shared|decided|finali[sz]ed|out|available|known)(?:\s+by\s+(?:[\w'’]+\s+){1,3})?\s*on\s+(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?\s*)?$",
            r"|(?-u:\b)weeks?\s+(?:of|before|after)(?-u:\b)",
            r"|^\s*(?:schedule|room|location|details|grades?|marks?|seating)(?-u:\b)[^:]*$",
        ))
    });
    static KNOWN_ZH: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"本?[课課]程|本?[学學]期|本[课課]|[时時][间間]|日期|地[点點]|星期|[周週]|上午|下午|[晚]上|[举舉]行|[进進]行|安排|[将將]|改到|改[为為]|改在|[调調]整到|(?:推[迟遲]|[顺順]延|延期|延[后後]|提前)[到至]|[现現]在|已|[经經]|[确確]定|定于|定於|定在|教室|在|于|於|是|[为為]|的|[点點]|分|日|[一二三四五六]",
        )
    });
    if NOT_THEN.is_match(between) {
        return false;
    }
    let words = without_asides(between);
    let words = PLACE.replace_all(&words, " ");
    let words = KNOWN_ZH.replace_all(&words, " ");
    let mut words = words.split(|c: char| !c.is_alphabetic());
    words.all(|word| word.is_empty() || KNOWN.is_match(word))
}

/// `between` without a day that the exam isn't on (any more): "isn't on December 14, but on",
/// "was on December 14 and is now on". None, if another day stands there in another way, or if it is
/// the next one that is meant so ("isn't on", "was on", "moved from").
fn without_old_day(between: &str) -> Option<String> {
    static NOT: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?:(?-u:\b)(?:is|was|will|are)(?:\s+not|n['’]t)|(?-u:\b)(?:not|no\s+longer|instead\s+of|rather\s+than|nicht(?:\s+mehr)?|statt|au\s+lieu|n['’]est\s+(?:pas|plus)|pas)|不是|不在|不再)",
            r"(?:\s*(?-u:\b)(?:be|held|taking|take|place|scheduled|on|for|am|le|du|d[eu])(?-u:\b))*[\s,]*$",
        ))
    });
    static FROM: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:moved|changed|rescheduled|postponed|shifted|pushed|brought\s+forward|back|d[ée]plac[ée]e?|report[ée]e?|verschoben|verlegt)\s+(?:from|du|vom)\s*$|[从從由]\s*$",
            r"|(?-u:\b)was\s+(?:(?:originally|first|scheduled|planned|set|held|to\s+be|supposed\s+to\s+be)\s+)*(?:(?:on|for)\s+)?(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?\s*)?$",
        ))
    });
    static TO: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s,;，；–—-]*(?:but|to|rather|(?:and\s+|but\s+)?(?:it\s+)?is|it['’]s|sondern|mais|au|auf(?:\s+den)?|而是|改到|到)(?-u:\b|[\s\d]|$)",
        )
    });
    static BUT: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:but|sondern|mais|rather|it['’]s)(?-u:\b)|而是"));
    let between = &*without_asides(between);
    let old = |before: &str| {
        NOT.find(before)
            .or_else(|| FROM.find(before))
            .map(|old| old.start())
    };
    let dates = dates_of(between);
    let Some(first) = dates.first() else {
        let is_old = has_not(between) || old(between).is_some();
        return (!is_old).then(|| between.to_string());
    };
    let (before, after) = (&between[..first.range.start], &between[first.range.end..]);
    let rest = format!("{} {}", &before[..old(before)?], BUT.replace(after, " "));
    let is_one = dates.len() == 1 && TO.is_match(after);
    (is_one && !has_not(&rest) && old(after).is_none()).then_some(rest)
}

/// What stands in closed brackets: "(not cumulative)", "(moved from December 14)".
static ASIDE: LazyLock<Regex> = LazyLock::new(|| regex(r"[(（][^()（）]{0,80}[)）]"));

fn asides(words: &str) -> impl Iterator<Item = &str> {
    ASIDE.find_iter(words).map(|aside| aside.as_str())
}

fn without_asides(words: &str) -> std::borrow::Cow<'_, str> {
    ASIDE.replace_all(words, " ")
}

fn has_not(words: &str) -> bool {
    static NOT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:not|never|no|nor|neither|without|nicht|kein\w*|ohne|pas|sans|aucune?)(?-u:\b)|n['’]t(?-u:\b)|[不没沒无無未]",
        )
    });
    NOT.is_match(words)
}

/// Words anywhere in the sentence with which the day isn't fixed, or isn't that of the regular exam:
/// "tentatively", "please vote", "for those with a conflict", a question.
fn is_open(sentence: &str) -> bool {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:conflicts?|deferr(?:ed|al)|make-?\s?up|resits?|accommodat\w+|alternat(?:e|ive)|backup|miss(?:ed|ing)?|absent|if|unless|whether|perhaps|maybe|might|may\s+(?:be|sit|take|write|change|still|also|have|move)|could|would|should|probabl[ey]|likely|proposed|propose|suggest\w*",
            r"|provided|assuming|depend(?:s|ing)",
            r"|last\s+year(?:['’]s)?|students?\s+(?:who|with|in|from|of)|those\s+(?:who|with|in|of)|anyone|everyone\s+who|some\s+of",
            r"|si|s['’]il|peut-[êe]tre|wenn|falls|vielleicht|voraussichtlich)(?-u:\b)|如果|可能|[补補缓緩]考|部分同[学學]|去年|[?？]",
        ))
    });
    OPEN.is_match(sentence)
}

/// Words anywhere after the name, also in the next statement, with which the day isn't fixed:
/// "December 15; this date is tentative".
fn is_unsure(text: &str) -> bool {
    static UNSURE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:tentative(?:ly)?|provisional(?:ly)?|unconfirmed|subject\s+to|pending|awaiting|approval|withdrawn|vote|poll|tb[acd]|to\s+be\s+(?:confirmed|announced|determined|decided)",
            r"|(?:not|n['’]t)\s+(?:yet\s+)?(?:been\s+)?(?:yet\s+)?(?:confirmed|fixed|final|decided|certain|sure)",
            r"|vorl[äa]ufig|unter\s+vorbehalt|provisoire(?:ment)?|sous\s+r[ée]serve|[àa]\s+confirmer)(?-u:\b)|[暂暫]定|待定|待[通确確]|[尚还還]未[确確]定",
        ))
    });
    // "Final exam: December 12; for section 3 only."
    static ONLY: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)[;；]\s*(?:(?:for|pour|f[üu]r)(?-u:\b)|(?:only|nur)(?-u:\b)|[仅僅只])")
    });
    UNSURE.is_match(text) || ONLY.is_match(text)
}

/// Whether the words after the day take it back, or are about something else then: "… on December 14
/// is cancelled", "… on December 14 will not take place", "Final exam: December 21 (grades posted)".
/// `between`: the words from the exam's name to the day, as German ends with its verb ("wurde am 15.
/// Dezember abgesagt").
fn is_taken_back(after: &str, between: &str) -> bool {
    static OFF: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^[^.;!?\n]{0,40}?(?:(?-u:\b)(?:is|are|was|has\s+been|will\s+be|gets?)\s+(?:(?:now|therefore|hereby|also)\s+)*(?:cancell?ed|called\s+off|postponed|moved|rescheduled|changed|no\s+longer)",
            r"|(?-u:\b)(?:est|sera|a\s+[ée]t[ée])\s+(?:annul|report|d[ée]plac)|(?-u:\b)(?:entf[äa]llt|f[äa]llt\s+aus|wurde\s+(?:abgesagt|verschoben|verlegt)))|^[^。；！？\n]{0,20}?(?:取消|推[迟遲]|改期|作[废廢])",
        ))
    });
    // Right after it: "(postponed)", "moved to a later slot", "nicht statt", "or later", "之后".
    static AT_ONCE: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:,?\s*20\d\d(?-u:\b))?年?[\s(（,:–—-]*(?:(?:cancell?ed|called\s+off|abgesagt|gestrichen|annul[ée]e?|bekannt\w*|ver[öo]ffentlicht|mitgeteilt|festgelegt|nicht|no\s+longer|onwards?)(?-u:\b)",
            r"|(?:moved|postponed|rescheduled|shifted)\s*(?:(?:to|until|indefinitely|again)(?-u:\b)|[)）.,;!]|$)|or\s+(?:later|earlier|after)(?-u:\b)|at\s+the\s+(?:earliest|latest)(?-u:\b))",
            r"|^(?:日|号|號)?\s*(?:之?[前后後]|以[前后後]|左右|起|公布|[发發]布|通知|不|未|没|沒|取消|改期)",
        ))
    });
    // "… on December 18 for odd student numbers", not "for two hours", "for all of you".
    static FOR_SOME: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?i)^(?:,?\s*20\d\d(?-u:\b))?,?\s+(?:for|pour|f[üu]r)\s+(?P<whom>\w+)")
    });
    static FOR_ALL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:all|everyone|everybody|both|\d+|one|two|three|the|a|our|this|tous|toutes|alle)$",
        )
    });
    static NOT: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^[^.;!?\n]{0,40}?(?-u:\b)(?:(?:is|are|was|will|does|do|did|can|has|have|had)(?:\s+(?:now|also|unfortunately))?\s+not|(?:is|are|was|wo|does|do|did|ca|has|have)n['’]t|n['’](?:aura|est|a)\s+(?:pas|plus)|findet\s+nicht)(?-u:\b)",
            r"|^(?:日|号|號)?\s*[将將]?(?:不|未|没|沒)",
        ))
    });
    // After "Final exam: December 14": a mark, a time, a place, or what it is like.
    static GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:,?\s*20\d\d(?-u:\b))?[\s*_]*(?:$|[.,;!?|:/&(（)）。，；：！？\n–—-]|\d|\p{Han}",
            r"|(?:in|at|from|on|and|but|as|will|is|starts?|begins?|takes?|has|was|runs?|covers?|counts?|lasts?|between|for|pour|f[üu]r|noon|morning|afternoon|evening|room|hall|with|which|because|since|instead|due\s+to|after\s+all|online|this|[àa]|au|en|de|dans|salle|est|aura|sera|um|im|ab|von|statt|ist|wird|uhr)(?-u:\b))",
        ))
    });
    // "Final exam: December 10, 2026, review session"
    static THEN_ELSE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"^(?:,?\s*20\d\d(?-u:\b))?\s*[,，:：–—-]\s*(?P<words>(?:[\w&'’]+\s*){1,4})")
    });
    static BESIDE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"^(?:,?\s*20\d\d(?-u:\b))?\s*[(（][^()（）]*[)）]"));
    static WAS_MOVED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)wurde\s+am\s*$"));
    static MOVED: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)^(?:,?\s*20\d\d(?-u:\b))?\s*(?:verschoben|verlegt)(?-u:\b)"));
    let is_beside = BESIDE
        .find(after)
        .is_some_and(|aside| names_something_else(aside.as_str()));
    let is_for_some = FOR_SOME
        .captures(after)
        .is_some_and(|whom| !FOR_ALL.is_match(&whom["whom"]));
    let is_then_else = || {
        let words = THEN_ELSE.captures(after);
        words.is_some_and(|words| names_something_else(&words["words"]))
    };
    let is_off = OFF.is_match(after)
        || AT_ONCE.is_match(after)
        || WAS_MOVED.is_match(between) && MOVED.is_match(after);
    is_off
        || is_beside
        || is_for_some
        || is_bare(between)
            && (NOT.is_match(after)
                || is_something(after)
                || is_then_else()
                || !GOES_ON.is_match(after))
}

/// Whether the words between the name and the day say nothing of it: "Final exam: December 14", "The
/// final exam on December 14".
fn is_bare(between: &str) -> bool {
    static BARE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s*_:：,，–—-]*(?:(?:on|at|am|du|le|de|of|scheduled\s+for|planned\s+for|set\s+for|于|於|在)\s*)?(?:the\s+)?(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?)?[\s*_]*$",
        )
    });
    BARE.is_match(&without_asides(between))
}

/// Whether what stands after the exam's name makes it something else: "final exam — grades posted",
/// "期末考试查卷".
fn is_something_beside(after: &str) -> bool {
    static REST: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"^[\s*_]*(?:[(（:：–—,，-]\s*(?P<words>(?:[\w&'’]+\s*){1,4})|(?P<zh>\p{Han}{1,6}))")
    });
    let rest = REST.captures(after);
    let rest = rest.and_then(|rest| rest.name("words").or(rest.name("zh")));
    rest.is_some_and(|rest| names_something_else(rest.as_str()))
}

const ORDERS: [Option<NumericOrder>; 4] = [
    None,
    Some(NumericOrder::MonthFirst),
    Some(NumericOrder::DayFirst),
    Some(NumericOrder::German),
];

/// The days of a text in whatever order its numbers are.
fn dates_of(text: &str) -> Vec<DateMention> {
    let found = ORDERS.iter().map(|order| dates_in(text, *order));
    found.max_by_key(Vec::len).unwrap_or_default()
}

/// The statements of a text as a student reads them: lines that belong together are one, what a
/// semicolon parts too, and "This date is tentative." stands with the sentence before it.
fn statements(text: &str) -> Vec<String> {
    static OF_IT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^[\s(（]*(?:(?:this|the|these|both|all)\s+(?:dates?|days?|times?)|(?:it|this|that)\s+(?:is|may|might|will)|cette\s+date|la\s+date|(?:der|dieser)\s+termin|[该該此][时時]间|[时時]间|日期)",
        )
    });
    let goes_on = |line: &str, next: &str| {
        let (line, starts) = (line.trim_end(), next.trim_start().chars().next());
        let is_open = line.ends_with([',', '，', '、'])
            || starts.is_some_and(|c| c.is_lowercase() || matches!(c, '(' | '（'));
        let is_ended = line.ends_with(['.', '!', '?', '。', '！', '？']);
        wording::wrapped(&[line, next], |_| false) > 1
            || is_open && !is_ended && !line.is_empty() && !wording::starts_anew(next)
    };
    let mut lines: Vec<String> = Vec::new();
    let mut last = "";
    for line in text.lines() {
        match lines.last_mut().filter(|_| goes_on(last, line)) {
            Some(whole) => *whole = format!("{} {}", whole.trim_end(), line.trim_start()),
            None => lines.push(line.to_string()),
        }
        last = line;
    }
    let mut all: Vec<String> = Vec::new();
    for line in &lines {
        let mut whole = String::new();
        for sentence in wording::sentences(line) {
            let is_one = whole.ends_with([';', '；'])
                || !whole.is_empty() && OF_IT.is_match(sentence) && is_unsure(sentence);
            if is_one {
                whole = format!("{whole} {sentence}");
            } else {
                all.push(std::mem::replace(&mut whole, sentence.to_string()));
            }
        }
        all.push(whole);
    }
    all.retain(|statement| !statement.is_empty());
    all
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The statement of `text` that has this quote, or the quote alone.
pub(super) fn statement_with(text: &str, quote: &str) -> String {
    let quote = one_line(quote);
    let all = statements(text).into_iter().map(|said| one_line(&said));
    let mut with = all.filter(|said| said.contains(&quote));
    with.next().unwrap_or(quote)
}

/// Whether the words of a text that there is no final exam are of this course, and of all of it: not
/// "In DEMO205, there is no final exam", "Evening section: no final exam".
pub(super) fn is_of_this_course(
    text: &str,
    quote: &str,
    is_own_code: impl Fn(&str) -> bool,
) -> bool {
    let said = statement_with(text, quote);
    forms::is_of_the_course(&said) && !names_another_course(&said, &is_own_code)
}

/// Whether a text with this quote says plainly that the final exam is on `on` (`says_its_day`), in
/// the quote's statement or in another one.
pub(super) fn says_day_in(
    text: &str,
    quote: &str,
    on: NaiveDate,
    is_own_code: impl Fn(&str) -> bool,
) -> bool {
    let mut all = statements(text);
    all.push(statement_with(text, quote));
    all.extend(new_days(text).into_iter().filter_map(|new| {
        let is_anothers = names_another_course(&new.words, &is_own_code);
        (!is_anothers).then_some(new.said)
    }));
    all.iter().any(|said| says_its_day(said, on, &is_own_code))
}

/// Whether a sentence says plainly that the final exam is on this day: the day stands with the
/// exam's name, and only words that say so stand between the two ("is on", "has been moved to",
/// "Final exam: December 14"). Not a day about it ("covers everything up to December 4"), a day that
/// it isn't on, or the exam of some of the students or of another course (`is_own_code`).
pub(super) fn says_its_day(
    sentence: &str,
    on: NaiveDate,
    is_own_code: impl Fn(&str) -> bool,
) -> bool {
    // "We will confirm the date of the final exam on December 2."
    static WILL_TELL: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:will|shall|to)|['’]ll)\s+(?:\w+\s+){0,2}?(?:announce|confirm|post|publish|release|share|finali[sz]e|decide|tell|discuss|send|upload|know)(?-u:\b)[^.;:!?]*$",
        )
    });
    // "December 14 or 16" is not decided.
    static OR: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:or|ou|oder)(?-u:\b)|或"));
    // "The oral part of the final exam is on December 14 and the written part on December 16."
    static PART_OF: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:^|[.,;:!?\n])\s*(?:the\s+)?(?:oral|written|practical|theory|lab|listening|speaking|first)\s+(?:part|half|section|component)\s+of\s+(?:(?:the|our|your|this)\s+)?$",
        )
    });
    let text = &*with_bars(sentence);
    if names_another_course(text, &is_own_code) {
        return false;
    }
    let code = without_own_codes(text, &is_own_code);
    let text = &*code;
    let names: Vec<Range<usize>> = FINAL_EXAM
        .find_iter(text)
        .map(|name| name.range())
        .collect();
    ORDERS.iter().any(|order| {
        let dates = dates_in(text, *order);
        let mut days = (0..dates.len()).filter(|at| {
            let date = &dates[*at];
            date.end.is_none() && (date.start.month, date.start.day) == (on.month(), on.day())
        });
        days.any(|at| {
            let parts = days_of_parts(text, &dates, at);
            let has_parts = parts.len() > 1;
            let day = dates[parts.start].range.start..dates[parts.end - 1].range.end;
            let first = &dates[parts.start].range;
            // (What comes after a semicolon is another statement.)
            let end = text[day.end..].find([';', '；']);
            let sentence = &text[..end.map_or(text.len(), |end| day.end + end)];
            let is_of_some = |name: &Range<usize>| {
                // (Of two days each can be of a part.)
                let before = &text[..name.start];
                forms::is_of_a_part(if has_parts { before } else { sentence })
            };
            let is_so = |name: &Range<usize>| match text.get(name.end..first.start) {
                Some(between) => {
                    let plain = match has_parts {
                        true => without_old_day(&without_parts(between)),
                        false => without_old_day(between),
                    };
                    let is_only_told = is_bare(between) && WILL_TELL.is_match(&text[..name.start]);
                    !is_only_told
                        && !asides(between).any(names_something_else)
                        && (is_its_subject(&text[..name.start], between)
                            || has_parts && PART_OF.is_match(&text[..name.start]))
                        && plain.is_some_and(|between| says_it_is_on(&between))
                        && !is_taken_back(&text[day.end..], between)
                }
                None => {
                    let after = &text[name.end..];
                    let ends = ['.', '!', '?', '\n', ';', '。', '！', '？', '；'];
                    let before = text[..day.start].rsplit(ends).next().unwrap_or_default();
                    let before = before.trim_start_matches(|c: char| !c.is_alphanumeric());
                    !names_something_else(before)
                        && (forms::is_exams_day(text, name, &day) || is_day_of_it(text, name, &day))
                        && !is_something_beside(after)
                        && !is_taken_back(after, "")
                }
            };
            let is_or = || OR.is_match(&text[day.clone()]);
            !is_open(sentence)
                && !is_unsure(text)
                && !is_or()
                && names.iter().any(|name| !is_of_some(name) && is_so(name))
        })
    })
}

/// "On December 16 we write the final exam", "December 16 is the day of the final exam".
fn is_day_of_it(text: &str, name: &Range<usize>, date: &Range<usize>) -> bool {
    static WITH: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:,?\s*20\d\d(?-u:\b))?[\s,:：–—-]*(?:(?:from\s+)?\d{1,2}(?:[:.h]\d{2})?\s*(?:[ap]m|to|-|–)?\s*)*(?:(?:is|will\s+be|there\s+(?:is|will\s+be)|we\s+(?:will\s+)?(?:have|write|hold)|you\s+(?:will\s+)?(?:have|write)|schreiben\s+wir|findet|a(?:ura)?\s+lieu|nous\s+(?:avons|aurons))[\s,]+)?",
            r"(?:the\s+(?:day|date)\s+of\s+)?(?:(?:the|our|your|a|l|un|notre|die|eine|unsere)(?-u:\b)['’]?\s*)?$",
        ))
    });
    static START: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:.*[.!?:;,，。：；！？\n])?\s*(?:on|le|am|[在于於])?\s*(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day,?\s*)?$",
        )
    });
    let between = text.get(date.end..name.start);
    between.is_some_and(|between| WITH.is_match(between)) && START.is_match(&text[..date.start])
}

/// The words of a sentence that say that the final exam is cancelled, with the day it was on: "final
/// exam on December 14 in Room 204 is cancelled", "原定12月14日的期末考试已取消".
pub(super) fn cancelled_in(sentence: &str) -> Option<Range<usize>> {
    if !cancels(sentence) {
        return None;
    }
    static CANCELLED: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?P<name>(?-u:\b)final\s+exam(?:ination)?)(?:\s+(?:on|of|in|at|for|from|scheduled\s+for|planned\s+for)\s+(?:[^.;:!?\n]|:\d|[ap]\.m\.){3,60}?)?",
            r"\s*(?::|(?-u:\b)(?:is|was|has\s+been|had\s+to\s+be|will\s+be)(?:\s+(?:now|hereby|therefore|unfortunately))?)?\s+(?:cancell?ed|called\s+off)(?-u:\b)",
            r"|(?P<zh>[^。；，！？,;!?\n]{0,24}?期末考[试試])[^。；，！？,;!?\n]{0,12}?取消了?",
        ))
    });
    let mut found = CANCELLED.captures_iter(sentence).filter_map(|found| {
        let words = found.get(0)?;
        let is_whole = match found.name("name") {
            Some(name) => is_its_subject(&sentence[..name.start()], ""),
            None => true,
        };
        (is_whole && !has_not(words.as_str())).then_some(words.range())
    });
    let is_whole = || !forms::is_of_a_part(sentence) && !is_open(sentence);
    found.next().filter(|_| is_whole())
}

/// Whether a text has a word for it at all. (An outline is long.)
fn cancels(text: &str) -> bool {
    static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)cancel|called\s+off|取消"));
    WORD.is_match(text)
}

/// Whether an announcement says that the course has no final exam, and not only that another time
/// or place is meant (`is_moved`).
pub(super) fn says_none(text: &str) -> bool {
    forms::says_no_final_exam(text) && !is_moved(text)
}

/// Whether an announcement cancels the final exam and also says when or where it is: "It will be
/// held on December 16 instead", "We will reschedule it", "we are now in Room 310". The course has
/// one then. What is plainly about something else isn't meant ("The final paper is due on December
/// 16"); any other statement with a day or a place is.
pub(super) fn is_moved(text: &str) -> bool {
    if !forms::only_cancels_final_exam(text) {
        return false;
    }
    let all = statements(text);
    let cancelled = all
        .iter()
        .filter_map(|said| Some(&said[cancelled_in(said)?]));
    let days: Vec<DateMention> = cancelled.flat_map(dates_of).collect();
    let mut rest = all.iter().flat_map(|said| around_cancelled(said));
    rest.any(|words| clauses(words).iter().any(|clause| says_when(clause, &days)))
}

/// What stands before and after the words of a statement that cancel the exam (`cancelled_in`).
fn around_cancelled(said: &str) -> [&str; 2] {
    let words = cancelled_in(said).unwrap_or(0..0);
    [&said[..words.start], &said[words.end..]]
}

/// The clauses of a statement that have a subject of their own: "it is cancelled, and we write on".
fn clauses(words: &str) -> Vec<&str> {
    static NEXT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:[,，]\s*|(?-u:\b)(?:and|but|so|while|whereas|as|because|since)\s+)(?:and\s+|but\s+|so\s+)?(?:we|you|it|there|the|our|this)(?-u:\b)|[:–—-]\s|[—;!?，：；！？]",
        )
    });
    let mut out = Vec::new();
    let mut from = 0;
    for next in NEXT.find_iter(words) {
        out.push(&words[from..next.start()]);
        from = next.start();
    }
    out.push(&words[from..]);
    out
}

/// Whether a clause says when or where the exam is, or that it is moved. `days`: those on which it
/// is cancelled, which say nothing new.
fn says_when(clause: &str, days: &[DateMention]) -> bool {
    static MOVES: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:re-?schedul\w*|postpon\w*|delay\w*|shift(?:ed|s)?|mov(?:e|ed|es|ing)|make-?\s?up|until\s+further\s+notice",
            r"|later|earlier|more\s+(?:time|days?|weeks?)|take-?\s?home",
            r"|(?:new|an?other|other|different|bigger|revised|updated|same|alternat(?:e|ive))\s+(?:\w+\s+)?(?:dates?|days?|times?|rooms?|places?|locations?|venues?|halls?|slots?|buildings?|schedules?|timetables?)",
            r"|(?:dates?|times?|rooms?|places?|locations?|venues?)(?:\s+and\s+\w+)?\s+(?:is|are|will|tb[acd]|to\s+be)",
            r"|the\s+(?:dates?|times?|rooms?|places?|locations?|venues?)",
            // "It will take place, but not then", "We will do it orally", "We switch to an oral exam"
            r"|an?\s+(?:[\w-]+\s+){0,3}?(?:exam(?:ination)?|test)",
            r"|takes?\s+place|be\s+held|(?:do|hold|give|run|offer|write|sit|take)\s+(?:it|the\s+exam)|(?:it|the\s+exam)(?:\s+(?:will|is\s+going\s+to)|['’]ll)\s+(?:(?:now|still|also|instead)\s+)?(?:be|count|cover|start|begin|last|have|take)|(?:it|the\s+exam)\s+is\s+now|after\s+all|as\s+(?:planned|scheduled))(?-u:\b)",
            r"|照常|[顺順]延|延期|延[后後]|推[迟遲]|提前|改[到至在期]|另行|另定|重新安排|新的?(?:考[试試])?安排|[补補緩缓]考|[时時][间間]|日期|地[点點]|教室|[开開闭閉]卷|作答|[笔筆口][试試]|居家|考[场場]|[监監]考",
        ))
    });
    static WHEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day|january|february|march|april|june|july|august|september|october|november|december|in\s+may|tomorrow|tonight|noon|(?:next|this|following|coming|same)\s+(?:week|month|day|morning|afternoon|evening)|finals\s+week|exam\s+period|the\s+\d{1,2}(?:st|nd|rd|th)",
            r"|\d{1,2}(?::\d{2})?\s*(?:[ap]\.?m|o['’]clock)|\d{1,2}:\d{2}|online|zoom|in\s+person|(?:room|rm|hall|gym(?:nasium)?|auditorium|theat(?:re|er)|building|classroom)(?-u:\b)|[a-z]{2,4}\s?\d{3,4}(?-u:\b))",
            r"|[上下]午|[晚早]上|\d\s*[点點时時]|[下本][周週]|[下本]个?月|星期|[周週][一二三四五六日]|[线線]上|\d{2,4}室",
        ))
    });
    let clause = without_reports(clause);
    if is_of_something_else(&clause) {
        return false;
    }
    let day = |date: &DateMention| (date.start.month, date.start.day);
    let is_new = |date: &DateMention| days.iter().all(|old| day(old) != day(date));
    let dates = dates_of(&clause);
    let mut rest = clause.clone();
    for date in dates.iter().rev() {
        rest.replace_range(date.range.clone(), " ");
    }
    let new = dates.iter().filter(|date| is_new(date));
    let mut marks = new.map(|date| &clause[..date.range.start]).chain(
        [&MOVES, &WHEN]
            .into_iter()
            .flat_map(|marks| marks.find_iter(&rest).map(|mark| &rest[..mark.start()])),
    );
    marks.any(|before| !is_denied(before, &clause))
}

/// Whether what follows `before` in a clause is said not to be so: "It will not be rescheduled",
/// "没有补考". Not if it is only open: "We don't have a new date yet".
fn is_denied(before: &str, clause: &str) -> bool {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:yet|so\s+far|at\s+the\s+moment|for\s+now|until|before|currently|still|know|sure|decided)(?-u:\b)|知道|尚|[还還][没沒未]|[暂暫]",
        )
    });
    static NOT: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:(?-u:\b)(?:not|never|no|nor|neither|without)(?-u:\b)|n['’]t(?-u:\b))[^,;]{0,40}$|[不没沒无無未][^，。；]{0,4}$",
        )
    });
    static THEN: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:but|and|so|therefore|instead)(?-u:\b)|而是"));
    let from = THEN.find_iter(before).last().map_or(0, |then| then.end());
    !OPEN.is_match(clause) && NOT.is_match(&before[from..])
}

/// A clause without words that tell no day of the exam: "as announced on December 9", "see you in
/// January", "was planned for December 14".
fn without_reports(clause: &str) -> String {
    static REPORT: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)as\s+(?:\w+\s+){0,3}?(?:announced|told|said|wrote|written|mentioned|discussed|posted|e-?mailed)(?:\s+(?:you|to\s+you|in\s+class|by\s+e-?mail))*(?:\s+(?:on|last|this)\s+(?:(?:mon|tues|wednes|thurs|fri|satur|sun)day|week|\w+\s+\d{1,2}(?:,\s*\d{4})?))?",
            r"|(?-u:\b)see\s+you\s+(?:all\s+)?(?:again\s+)?(?:in\s+(?:january|the\s+new\s+year|the\s+(?:winter|spring|fall)(?:\s+term)?)|next\s+(?:year|term|semester))",
        ))
    });
    static WAS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)was\s+(?:(?:originally|first|initially)\s+)?(?:scheduled|planned|set|supposed\s+to\s+be|to\s+be|on)\s.*",
        )
    });
    static NOW: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?-u:\b)(?:now|and|but|then|instead|new|an?other|replacement|make-?\s?up)(?-u:\b)",
        )
    });
    let clause = REPORT.replace_all(clause, " ");
    match NOW.is_match(&clause) {
        true => clause.into_owned(),
        false => WAS.replace(&clause, " ").into_owned(),
    }
}

/// Whether a clause is about other work or another hour of the course: "The final paper is due",
/// "Office hours are", "Instead, submit a portfolio by", "Your grade is based on". Not with the exam
/// in it, nor "it" ("The review is on Tuesday, and it will be held on Friday").
fn is_of_something_else(clause: &str) -> bool {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^[\s,;:.!?–—-]*(?:(?:and|but|so|also|then|as|if|instead|because|since|while|please|however|of|the|exam)[\s,]+)*",
            r"(?:(?:there\s+(?:is|are|will\s+be)|(?:we|you|i|everyone)(?:\s+(?:will|must|should|can|shall|all|still|now|have\s+to|need\s+to))*\s+(?:have|hold|give|submit|hand\s+in|upload|write|do|finish|send)",
            r"|submit|hand\s+in|upload|send|finish|enjoy|have|happy|use|bring|come\s+to|visit|read|check|see)\s+)?",
            r"(?:(?:the|our|your|my|all|an?|any|this|these|no|final|last|next|first|second|remaining|other|group|team|individual|short|long|research|course|class|term|lab|take-home|project|great|good|\d+)\s+)*",
            r"(?:papers?|essays?|projects?|portfolios?|reports?|assignments?|homework|quiz(?:zes)?|presentations?|mid-?\s?terms?|grades?|marks|reviews?|office\s+hours|tutorials?|labs?|lectures?|classes|(?:last|final|next|regular)\s+(?:class|seminar|session|meeting)|deadlines?|discussions?|posters?|reflections?|submissions?|slides|solutions?|evaluations?|surveys?|feedback|break|holidays?)(?-u:\b)",
            r"|^[\s,;:.!?–—-]*(?:(?:if\s+you\s+have|for|any)\s+(?:any\s+)?questions?|(?:come\s+to|visit|(?:see|find)\s+me\s+in|i\s+am\s+in)\s+my\s+office)(?-u:\b)",
            r"|^[\s，。；：]*[^。；，\n]{0,10}?(?:[论論]文|作[业業]|[报報]告|[项項]目|展示|[复複][习習]|答疑|成[绩績]|最[后後]一[次节節堂]?[课課]|[课課]程|小[测測]|期中|提交|截止|[办辦]公)",
        ))
    });
    static DUE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:due|submit(?:ted)?|hand(?:ed)?\s+in)(?-u:\b)"));
    static IT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)it(?-u:\b)"));
    static EXAM: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:exam(?:ination)?s?|finals|tests?|(?:new|the|revised|updated)\s+(?:dates?|days?|times?|rooms?|places?|schedules?|timetables?)|(?:write|writes|sit|sits)\s+(?:on|at|in|then|with))(?-u:\b)",
            r"|(?-u:\b)the\s+final\s*(?:$|[.,;:!?)]|(?:is|will|has|on|at|in)(?-u:\b))|考[试試]",
        ))
    });
    // "Instead of the exam", "The review for the exam", "考试成绩"; "due to the storm"
    static ITS: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?-u:\b)(?:instead\s+of|in\s+place\s+of|for|before|after|replac(?:es?|ing))\s+(?:(?:the|our|this)\s+)?(?:final\s+)?exam(?:ination)?(?-u:\b)",
            r"|(?-u:\b)(?:it|(?:the\s+)?(?:final\s+)?exam(?:ination)?)\s+(?:(?:is|was|will\s+be|has\s+been)\s+replaced\s+(?:by|with)|(?P<of>reviews?|grades?|results?|marks?))(?-u:\b)",
            r"|(?:期末)?考[试試](?P<zh>成[绩績]|[复複][习習]|答疑)|(?-u:\b)due\s+to(?-u:\b)",
            // "In the lecture hall" is a place.
            r"|(?-u:\b)(?:lecture|class|seminar|lab|campus|university)\s?(?P<place>halls?|rooms?|theat(?:re|er)s?|buildings?)(?-u:\b)",
        ))
    });
    let clause = ITS.replace_all(clause, " $of$zh$place ");
    let is_due = DUE.is_match(&clause);
    (OTHER.is_match(&clause) && !IT.is_match(&clause) || is_due) && !EXAM.is_match(&clause)
}

/// A new day that a text gives for a final exam that it cancels, in words that don't name it:
/// "It will be held on December 16 instead", "New date: December 16", "考试顺延至12月16日".
pub(super) struct NewDay {
    /// What is said, with the exam's name.
    pub(super) said: String,
    /// The text's own words from the cancelled exam on, as one line.
    pub(super) words: String,
}

/// The statements that may give a new day right after the one that cancels the exam, before any
/// about something else.
pub(super) fn new_days(text: &str) -> Vec<NewDay> {
    if !cancels(text) {
        return Vec::new();
    }
    let line = one_line(text);
    let all: Vec<String> = statements(text).iter().map(|said| one_line(said)).collect();
    let mut out = Vec::new();
    let mut from = 0;
    for (at, said) in all.iter().enumerate() {
        let Some(start) = line[from..].find(said.as_str()).map(|start| from + start) else {
            continue;
        };
        from = start + said.len();
        let Some(cancelled) = cancelled_in(said) else {
            continue;
        };
        let mut end = from;
        let after = [&said[cancelled.end..]].into_iter();
        let after = after.chain(all[at + 1..].iter().map(String::as_str));
        for (index, next) in after.enumerate() {
            if index > 0 {
                let Some(start) = line[end..].find(next) else {
                    break;
                };
                end += start + next.len();
            }
            if is_of_something_else(next) || cancelled_in(next).is_some() {
                break;
            }
            let named = with_its_name(next);
            out.extend(named.map(|said| NewDay {
                said,
                words: line[start..end].to_string(),
            }));
        }
    }
    out
}

/// `words` about the exam with its name for "it", "the exam", "the new date".
fn with_its_name(words: &str) -> Option<String> {
    static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^(?:(?:the|our|its)\s+)?new\s+(?:(?:final\s+)?exam(?:ination)?\s+)?(?:date|day|time)(?:\s+and\s+(?:time|place|room))?(?:\s+(?:of|for)\s+(?:it|(?:the|our)\s+(?:final\s+)?exam(?:ination)?))?",
            r"|^(?:it|(?:the|this|our)\s+(?:exam(?:ination)?|final|test))(?-u:\b)",
            r"|^(?:(?:本次|[该該此])?考[试試])?(?:的)?新的?(?:考[试試])?(?:[时時][间間]|日期)|^(?:本次|[该該此])?考[试試]",
        ))
    });
    // "We will write it on", "You write on"
    static WE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?P<we>(?:we|you)(?:\s+(?:will|shall|now|instead|are\s+going\s+to)|['’]ll)*\s+(?:write|hold|have|sit|take))\s+(?:(?:it|the\s+exam)\s+)?",
        )
    });
    // "… is cancelled and will be held on", "取消。改到"
    static GOES_ON: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:will|is|has\s+been)(?-u:\b)|^(?:[将將现現]?已?)?(?:改[到至为為在]|[顺順]延|延[期后後]|推[迟遲]|提前)",
        )
    });
    static LEAD: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:[\s,;:.!?，；：。！？–—*_-]|(?:and|but|so|now|instead|please\s+note\s+that|note\s+that|however|unfortunately)(?-u:\b))*",
        )
    });
    let words = &words[LEAD.find(words).map_or(0, |lead| lead.end())..];
    if FINAL_EXAM.is_match(words) && !SUBJECT.is_match(words) {
        return None;
    }
    let is_chinese = words.starts_with(|c: char| matches!(c, '\u{4e00}'..='\u{9fff}'));
    let name = if is_chinese {
        "期末考试"
    } else {
        "The final exam"
    };
    if SUBJECT.is_match(words) {
        return Some(SUBJECT.replace(words, name).into_owned());
    }
    if WE.is_match(words) {
        return Some(WE.replace(words, "$we the final exam ").into_owned());
    }
    let space = if is_chinese { "" } else { " " };
    GOES_ON
        .is_match(words)
        .then(|| format!("{name}{space}{words}"))
}

/// "DEMO 205", "Demo 205".
static CODE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?-u:\b)(?:[A-Z]{2,5}\s?-?\d{2,4}|[A-Z][a-z]{2,4}\s?\d{3,4})(?:[A-Z]\d?)?(?-u:\b)")
});

/// Whether a sentence has the code of another course. After the exam's name one after "in" or "at",
/// or after a comma, is a room ("in DH 110").
pub(super) fn names_another_course(sentence: &str, is_own: &impl Fn(&str) -> bool) -> bool {
    static ROOM: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)(?:\S\s*(?-u:\b)(?:in|at|im|en|au|[àa])|(?-u:\b)(?:rooms?|rm\.?|hall|salle|local|raum|hs|h[öo]rsaal|building)|,|，|在|教室)\s*$",
        )
    });
    static NO_CODE: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"^(?i:jan|feb|mar|apr|may|june?|july?|aug|sept?|oct|nov|dec|fall|term|week|year|rooms?|rm|hall|salle|raum|saal|gym|bldg|floor|level|unit|page|exam|part|pages?|pp|ch|est|edt|utc|gmt|[ap]m|from|until|till|is|on|at|in|to|by)(?-u:\b|\d)",
        )
    });
    // "The final exam in DEMO205"
    static ITS_COURSE: LazyLock<Regex> =
        LazyLock::new(|| regex(r"(?i)(?:exam(?:ination)?|examen\s+final|klausur)\s+(?:in|en)\s*$"));
    let dates = dates_of(sentence);
    let is_date = |code: &Range<usize>| {
        let mut dates = dates.iter();
        dates.any(|date| date.range.start < code.end && code.start < date.range.end)
    };
    let name = FINAL_EXAM.find(sentence).map_or(0, |name| name.start());
    let mut codes = CODE.find_iter(sentence);
    codes.any(|code| {
        !is_own(code.as_str()) && !is_date(&code.range()) && !NO_CODE.is_match(code.as_str()) && {
            let before = &sentence[..code.start()];
            code.start() < name || !ROOM.is_match(before) || ITS_COURSE.is_match(before)
        }
    })
}

/// `text` with the course's own code blanked: "The final exam for DEMO101 is on".
fn without_own_codes(text: &str, is_own: &impl Fn(&str) -> bool) -> String {
    static FOR: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?-u:\b)(?:for|in|of)\s+$"));
    let mut plain = text.to_string();
    for code in CODE.find_iter(text).filter(|code| is_own(code.as_str())) {
        let start = FOR
            .find(&text[..code.start()])
            .map_or(code.start(), |words| words.start());
        plain.replace_range(start..code.end(), &" ".repeat(code.end() - start));
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The days that a sentence plainly gives, for a course with the code DEMO101.
    fn plain(sentence: &str) -> Vec<u32> {
        let is_own = |code: &str| code.replace([' ', '-'], "").starts_with("DEMO101");
        let days = (1..=31).filter_map(|day| NaiveDate::from_ymd_opt(2026, 12, day));
        days.filter(|day| says_its_day(sentence, *day, is_own))
            .map(|day| day.day())
            .collect()
    }

    /// Those of these sentences that give other days than `days`.
    fn wrong<'a>(lines: &[&'a str], days: &[u32]) -> Vec<(&'a str, Vec<u32>)> {
        let found = lines.iter().map(|line| (*line, plain(line)));
        found.filter(|(_, found)| found != days).collect()
    }

    #[test]
    fn a_day_that_stands_with_the_exam_is_its_day() {
        let lines = [
            "Our final exam is on December 16, 2026.",
            "The final exam is on December 16, 2026 after all.",
            "Final exam: December 16",
            "Final exam: Wednesday, December 16, 2026, 9-12, Demo Hall.",
            "Final exam – December 16, 2026, 2 pm",
            "**Final exam**: December 16, 2026",
            "Final exam (2 hours, closed book): December 16, 2026",
            "The final exam will be held on December 16, 2026.",
            "The final exam will take place on Wednesday, December 16, 2026 in the Demo Hall.",
            "The final exam will take place in the Demo Hall on December 16, 2026.",
            "The university has scheduled our final exam for December 16, 2026.",
            "The registrar has confirmed our final exam for December 16, 2026.",
            "The final exam is scheduled for December 16, 2026.",
            "The final exam date is out: December 16, 2026.",
            "The date of the final exam is December 16, 2026.",
            "The time and place of the final exam: December 16, 2026, 9 am, Demo Hall",
            "Good news: the final exam is now on December 16, 2026!",
            "Please note that the final exam is on December 16, 2026.",
            "We will write the final exam on December 16, 2026.",
            "See you at the final exam on December 16, 2026.",
            "The final exam has been moved to December 16, 2026.",
            "The final exam was moved to Wednesday, December 16, 2026.",
            "The final exam isn't on December 14, but on December 16, 2026.",
            "The final exam is not on December 14 but on December 16, 2026.",
            "The final exam will be on December 16, 2026, not on December 14.",
            "The final exam will be on December 16, 2026 instead of December 14.",
            "The final exam for DEMO101 is on December 16, 2026.",
            "The DEMO101 final exam is on December 16, 2026.",
            "DEMO 101: final exam on December 16, 2026",
            "The final exam is on December 16, 2026 in DH 110.",
            "The final exam is in DH 110 on December 16, 2026.",
            "On December 16, 2026 we write the final exam.",
            "December 16, 2026: final exam",
            "Wednesday, December 16, 2026, 2-5 pm: Final exam",
            "December 16, 2026 is the day of the final exam.",
            "The final exam, which is worth 40%, is on December 16, 2026.",
            "The final exam is on December 16, 2026 and covers everything.",
            "The final exam is on December 16, 2026; office hours before it are on December 11.",
            "The final exam is on December 16, 2026; if you have a conflict, tell me by December 1.",
            "Final exam (not cumulative): December 16, 2026 (no study aids)",
            "The final exam (moved from December 14) is on December 16, 2026.",
            "The final exam was on December 14 and is now on December 16, 2026.",
            "The final exam has been moved up to December 16, 2026.",
            "The final exam will be held from 9 to 12 on Wednesday, December 16, 2026.",
            "Save the date: December 16, 2026, final exam in the Demo Hall",
            "FALL 2026 FINAL EXAM: DEC 16, 2026, 2 PM",
            "Final exam: December 16, 2026, 2 pm, DH 110",
            "Final exam schedule: December 16, 2026, 2 pm",
            "Remember that you have your final exam on December 16, 2026.",
            "The final exam on December 16, 2026 will be held in the Demo Hall.",
            "The final exam on December 16, 2026 is worth 40%.",
            "The final exam is on December 16, 2026; it will not be open book.",
            "L'examen final aura lieu le 16 décembre 2026.",
            "L'examen final est le 16 décembre 2026.",
            "Examen final : 16 décembre 2026, 13 h",
            "L'examen final a été déplacé au 16 décembre 2026.",
            "Die Abschlussklausur findet am 16. Dezember 2026 statt.",
            "Die Abschlussklausur wurde auf den 16. Dezember 2026 verschoben.",
            "Abschlussklausur: 16.12.2026",
            "期末考试：2026年12月16日。",
            "期末考试时间：2026年12月16日下午2点",
            "期末考试改到2026年12月16日。",
            "期末考试将于2026年12月16日举行。",
            "期末考试不是12月14日，而是12月16日。",
            "Final exam: December 16, 2026 for everyone.",
            "The final exam is on December 16, 2026; bring a calculator.",
            "The final exam runs on December 16, 2026 for three hours.",
            "The schedule for the final exam: December 16, 2026, 9 am",
            "Die Abschlussklausur wird am 16. Dezember 2026 geschrieben.",
            "L'examen final est reporté au 16 décembre 2026.",
        ];
        assert_eq!(wrong(&lines, &[16]), []);
    }

    #[test]
    fn a_day_about_the_exam_is_not_its_day() {
        let lines = [
            "The final exam covers everything up to December 4, 2026.",
            "Office hours before the final exam: December 11, 2026.",
            "Office hours before the final exam are on December 11, 2026.",
            "Final exam topics were discussed on December 3, 2026.",
            "The topics of the final exam were discussed on December 3, 2026.",
            "The final exam will not be on December 15, 2026.",
            "The final exam isn't on December 14.",
            "The final exam is no longer on December 14.",
            "The final exam was on December 14.",
            "The final exam was originally scheduled for December 14.",
            "The final exam (moved from December 14) is in the Demo Hall.",
            "Final exam: December 14 (tentative)",
            "Final exam: December 14 (section 2)",
            "The final exam is tentatively on December 15, 2026.",
            "The final exam may be on December 15, 2026.",
            "The final exam for DEMO205 is on December 15, 2026.",
            "DEMO205 final exam: December 15, 2026",
            "DEMO205: the final exam is on December 15, 2026.",
            "The final exam will be between December 10 and December 22, 2026.",
            "The final exam review session is on December 10, 2026.",
            "Review for the final exam: December 10, 2026.",
            "Practice final exam posted December 9, 2026.",
            "The practice final exam is due December 9, 2026.",
            "Registration for the final exam closes on December 1, 2026.",
            "Sign up for the final exam by December 1, 2026.",
            "The final exam schedule will be posted on December 2, 2026.",
            "Final exam conflicts: fill in the form by December 5, 2026.",
            "The deferred final exam is on December 22, 2026.",
            "Questions about the final exam? Come on December 9, 2026.",
            "Grades for the final exam will be out on December 21, 2026.",
            "I will talk about the final exam on December 2, 2026.",
            "We talk about the final exam in class on December 2, 2026.",
            "The last class before the final exam is on December 2, 2026.",
            "The final exam on December 14 is cancelled.",
            "The final exam on December 14, 2026 has been moved.",
            "The final exam is on December 14 if the hall is free.",
            "Students with a conflict write the final exam on December 12, 2026.",
            "The final exam for section 2 is on December 12, 2026.",
            "Bring your questions about the final exam on December 9, 2026.",
            "The final exam will be posted on December 10, 2026.",
            "The final exam is worth 40% and the project is due on December 3, 2026.",
            "Die Anmeldung zur Abschlussklausur endet am 1. Dezember 2026.",
            "Die Abschlussklausur findet nicht am 14. Dezember 2026 statt.",
            "L'examen final n'aura pas lieu le 14 décembre 2026.",
            "L'inscription à l'examen final se termine le 1er décembre 2026.",
            "期末考试报名截止：2026年12月1日",
            "期末考试复习课：2026年12月8日",
            "期末考试不在12月14日。",
            "The quiz is on December 3 and December 14 is our last meeting before the final exam.",
            "The final exam will be held after December 10, 2026.",
            "The final exam has been moved from December 14, 2026.",
            "The final exam is on December 14 or December 16, 2026.",
            "The final exam is on December 16, 2026 (to be confirmed by the faculty).",
            "Is the final exam on December 14, 2026?",
            "The final exam on December 14, 2026 will not take place.",
            "The final exam on December 14 and December 16, 2026 has been postponed.",
            "We will confirm the date of the final exam on December 2, 2026.",
            "The final exam date will be announced by the registrar on December 2, 2026.",
            "The final exam schedule is out on December 2, 2026.",
            "December 2, 2026: final exam schedule released.",
            "December 14, 2026: final exam – TBA",
            "December 14, 2026: final exam will not take place",
            "December 14, 2026: the final exam has been moved",
            "December 21, 2026: final exam (grades posted)",
            "2026年12月10日期末考试复习课",
            "Final exam: December 10, 2026 is our review session.",
            "Final exam (grades posted): December 21, 2026.",
            "Final exam: December 21, 2026 (grades posted).",
            "In DEMO205, the final exam is on December 15, 2026.",
            "The final exam in DEMO205 is on December 15, 2026.",
            "The final exam is on December 15, 2026 for DEMO205.",
            "Final exam (for DEMO205): December 15, 2026.",
            "Office hours for the final exam are on December 10 and December 11, 2026.",
            "Students with a conflict may sit the final exam on December 12 or December 13, 2026.",
            "期末考试：2026年12月9日复习课。",
            "期末考试2026年12月14日不举行。",
            "DEMO205的期末考试：2026年12月15日。",
            // Another statement about the day, or another course's.
            "The final exam is on December 15, 2026; this date is tentative.",
            "Final exam: December 12, 2026; for section 3 only.",
            "期末考试时间：2026年12月15日；暂定，以学校通知为准。",
            "Our final exam on December 16, 2026 is still awaiting approval.",
            "L'examen final aura lieu le 17 décembre 2026, sous réserve de disponibilité.",
            "Update: in DEMO205, the final exam is on December 15, 2026.",
            "Hi everyone, DEMO205: the final exam is on December 16, 2026.",
            "Demo 205: the final exam is on December 15, 2026.",
            "各位同学，DEMO205的期末考试在2026年12月15日举行。",
            // The day of something about it.
            "The final exam is in the week of December 14, 2026.",
            "The final exam is one week after our final class on December 7, 2026.",
            "The schedule for the final exam is out on December 2, 2026.",
            "Details of the final exam will be given on December 2, 2026.",
            "The final exam date was announced by the registrar on December 2, 2026.",
            "Final exam: on December 10, 2026 we will hold a review session in the Demo Hall.",
            "Final exam: on December 1, 2026 registration closes.",
            "Final exam: December 10, 2026, review session",
            "Regarding the final exam, on December 9, 2026 I will walk through the format.",
            "Office hours: December 11, 2026 — final exam.",
            "December 21, 2026: final exam — grades posted.",
            "期末考试前在2026年12月10日答疑。",
            "期末考试分数于2026年12月21日公布。",
            "2026年12月18日：期末考试查卷。",
            "December 10, 2026: final exam workshop in the Demo Hall",
            "On December 10, 2026 the final exam tutoring begins.",
            "Der Termin der Abschlussklausur wird am 2. Dezember 2026 bekannt gegeben.",
            // Taken back after the day, or no day yet.
            "Final exam: December 14, 2026 (postponed).",
            "The final exam on December 14, 2026 moved to a later slot.",
            "The final exam is on December 14, 2026 or later.",
            "Die Abschlussklausur findet am 14. Dezember 2026 nicht statt.",
            "Die Abschlussklausur wurde am 15. Dezember 2026 abgesagt.",
            "Die Abschlussklausur wurde am 15. Dezember 2026 verschoben.",
            "L'examen final du 14 décembre 2026 sera reporté.",
            "期末考试将于2026年12月10日之后举行。",
            // Of some.
            "Final exam: December 15, 2026 for auditors.",
            "The oral part of the final exam is on December 14, 2026.",
            "The final exam runs on December 18, 2026 for odd student numbers and December 19, 2026 for even ones.",
            "For the evening section, the final exam is on December 14 and December 16, 2026.",
            "Lab: final exam on December 14 and December 16, 2026.",
            "The final exam was on December 14 and December 16, 2026.",
        ];
        assert_eq!(wrong(&lines, &[]), []);
    }

    /// The mark before the day, or before the sentence, can be any (a full-width one has more bytes).
    #[test]
    fn any_mark_can_stand_before_the_day() {
        let marks = ".!?\n;:,()|/–—-。！？；：，、（）【】《》“”…·\u{a0}\u{3000}";
        for mark in marks.chars() {
            for day in ["December 16, 2026", "16. Dezember 2026", "2026年12月16日"] {
                for name in ["final exam", "Abschlussklausur", "期末考试"] {
                    plain(&format!("教室已确定{mark}{day}{name}{mark}"));
                    plain(&format!("Room set{mark} {day}: {name}{mark}"));
                }
            }
            for line in [
                "Our final exam is on December 16, 2026.",
                "On December 16, 2026 we write the final exam.",
                "L'examen final est le 16 décembre 2026.",
                "Die Abschlussklausur findet am 16. Dezember 2026 statt.",
                "期末考试：2026年12月16日。",
                "12月16日期末考试。",
            ] {
                plain(&format!("{mark}{line}"));
                plain(&format!("教室已确定{mark}{line}"));
                plain(&line.replace([',', ':', '：'], &mark.to_string()));
            }
        }
        let lines = [
            "教室已确定；12月16日期末考试。",
            "教室已确定。12月16日期末考试。",
            "教室已确定！12月16日期末考试。",
            "Raum steht fest；16. Dezember 2026: Abschlussklausur",
            "The room is set; December 16, 2026: final exam",
        ];
        assert_eq!(wrong(&lines, &[16]), []);
    }

    /// What belongs to a sentence stands on the next line, or after it.
    #[test]
    fn a_statement_goes_on_over_the_line() {
        let is_own = |code: &str| code == "DEMO101";
        let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let quote = "he final exam is on December 15, 2026";
        for (text, says) in [
            (
                "Hello.\nThe final exam is on December 15, 2026.\nBye.",
                true,
            ),
            (
                "The final exam is on December 15, 2026\nBring a pencil.",
                true,
            ),
            ("In DEMO101,\nthe final exam is on December 15, 2026.", true),
            (
                "In DEMO205,\nthe final exam is on December 15, 2026.",
                false,
            ),
            (
                "If the hall is free,\nthe final exam is on December 15, 2026.",
                false,
            ),
            (
                "The final exam is on December 15, 2026\n(tentative).",
                false,
            ),
            (
                "The final exam is on December 15, 2026. This date is tentative.",
                false,
            ),
            (
                "The final exam is on December 15, 2026. It is worth 40%.",
                true,
            ),
            (
                "The final exam is on December 15, 2026; this date may change, it is provisional.",
                false,
            ),
            (
                "The final exam is on December 15, 2026. The project's date is tentative.",
                true,
            ),
            (
                "The final exam is on December 15, 2026; for section 3 only.",
                false,
            ),
            (
                "DEMO205 is over.\nthe final exam is on December 15, 2026.",
                true,
            ),
            // Said twice, and plainly once.
            (
                "DEMO205: final exam on December 15, 2026. Our final exam is on December 15, 2026, too.",
                true,
            ),
        ] {
            assert_eq!(says_day_in(text, quote, day, is_own), says, "{text}");
        }
        // (A quote of two lines that are no statement together.)
        let (text, quote) = (
            "Final exam\nDecember 15, 2026",
            "Final exam December 15, 2026",
        );
        assert!(says_day_in(text, quote, day, is_own));
        let said = statement_with(
            "We meet in Hall A.\nIn DEMO205,\nthere is no exam.",
            "there is no exam.",
        );
        assert_eq!(said, "In DEMO205, there is no exam.");
        assert_eq!(statement_with("Something else.", "no\nexam"), "no exam");
    }

    /// Each part has its day.
    #[test]
    fn the_parts_of_an_exam_have_their_days() {
        let lines = [
            "The final exam has two parts: the oral part is on December 14, 2026 and the written part on December 16, 2026.",
            "Final exam: section 1 on December 14, 2026, section 2 on December 16, 2026.",
            "The oral part of the final exam is on December 14, 2026 and the written part on December 16, 2026.",
            "The final exam is on December 14 and December 16, 2026.",
            "Final exam: December 14 (oral part), December 16 (written part)",
            "December 14 and 16, 2026: final exam",
            "期末考试：笔试12月14日，口试12月16日。",
        ];
        assert_eq!(wrong(&lines, &[14, 16]), []);
    }

    /// Whether a text says that there is none, and the days that it gives.
    fn told(text: &str) -> (bool, Vec<u32>) {
        let is_own = |code: &str| code == "DEMO101";
        let days = (1..=31).filter_map(|day| NaiveDate::from_ymd_opt(2026, 12, day));
        let days = days.filter(|day| says_day_in(text, "", *day, is_own));
        (says_none(text), days.map(|day| day.day()).collect())
    }

    #[test]
    fn an_exam_that_is_cancelled_can_have_another_day() {
        let lines = [
            "The final exam on December 14 is cancelled. It will be held on December 16, 2026 instead.",
            "The final exam on December 14 is cancelled; it will be held on December 16, 2026 instead.",
            "The final exam on December 14 is cancelled and will be held on December 16, 2026 instead.",
            "The final exam on December 14 is cancelled, and it will take place on December 16, 2026.",
            "The final exam has been cancelled due to the storm. The new date is December 16, 2026.",
            "The final exam on December 14 at 9:00 am is cancelled. The new date is Wednesday, December 16, 2026, at 9 am.",
            "The final exam on December 14 is cancelled. Sorry for the short notice! The exam will be held on December 16, 2026 at 2 pm in DH 110.",
            "The final exam on December 14 is cancelled. Instead, we will write it on December 16, 2026.",
            "The final exam on December 14 is cancelled. You will now write on December 16, 2026.",
            "The final exam on December 14 is cancelled. The final exam is on December 16, 2026.",
            "FINAL EXAM CANCELLED\nNew date: December 16, 2026",
            "Because of the storm, our final exam on December 14 has been\ncancelled. It will now be held in the Demo Hall on Wednesday,\nDecember 16, 2026.",
            "原定12月14日的期末考试已取消。考试顺延至2026年12月16日。",
            "原定12月14日的期末考试已取消。改到2026年12月16日。",
            "The final exam on December 14 is cancelled. Will be held on December 16, 2026.",
            "12月14日的期末考试取消，改到2026年12月16日举行。",
            "12月14日的期末考试已取消，新的考试日期是2026年12月16日。",
        ];
        let others = lines.map(|line| (line, told(line))).into_iter();
        let others: Vec<_> = others
            .filter(|(_, told)| *told != (false, vec![16]))
            .collect();
        assert_eq!(others, []);
    }

    /// It has one, and its day isn't plain: a sync is silent.
    /// Only words without the exam's name get it, and each once.
    #[test]
    fn a_new_day_is_said_once() {
        let off = "The final exam on December 14 is cancelled.";
        for (next, said) in [
            ("It will be held on December 16.", 1),
            (
                "The final exam on December 15 is cancelled. It will be held on December 16.",
                1,
            ),
            ("We will hold the final exam on December 16.", 0),
        ] {
            assert_eq!(new_days(&format!("{off} {next}")).len(), said, "{next}");
        }
    }

    #[test]
    fn an_exam_that_is_cancelled_can_be_moved() {
        let lines = [
            "The final exam on December 14 is cancelled. We will reschedule it for later this week.",
            "The final exam on December 14 is cancelled. A new date will be announced.",
            "The final exam on December 14 is cancelled. We don't have a new date yet.",
            "The final exam on December 14 is cancelled. The registrar will find another day.",
            "The final exam on December 14 is cancelled. You will write it in January.",
            "The final exam on December 14 is cancelled. You will all write on the 16th.",
            "The final exam on December 14 is cancelled. It will probably be held on December 16.",
            "The final exam on December 14 is cancelled. It will be held on December 16; this date is tentative.",
            "The final exam on December 14 is cancelled. Our class will write on December 16 instead.",
            "The final exam on December 14 is cancelled. Because the campus is closed, all finals are moved to December 16.",
            "The final exam on December 14 is cancelled. See you in class on December 16 for the final.",
            "The final exam on December 14 is cancelled. There is no need to worry – we meet on December 16.",
            "The final exam on December 14 is cancelled. The room was flooded on December 13.",
            "The final exam on December 14 is cancelled. The exam will take place, but not on that day.",
            "The final exam on December 14 is cancelled, but the exam is not: we write online.",
            "The final exam on December 14 is cancelled. We will do it orally.",
            "The final exam on December 14 is cancelled. The exam will still count 40%.",
            "The final exam on December 14 is cancelled. Correction: we write on December 14 after all.",
            "We write on December 16, and the final exam on December 14 is cancelled.",
            "The final exam on December 14 is cancelled. It was planned for Room 204 and is now in Room 310.",
            "The final exam on December 14 is cancelled. Bring your project to the exam on December 16.",
            "The final exam on December 14 is cancelled. Will December 16 work for you?",
            "The final exam on December 14 is cancelled. The university has scheduled us for December 16.",
            "The final exam on December 14 is cancelled. We switch to an open-book exam.",
            "The final exam on December 14 is cancelled. Same time, other building.",
            "The final exam on December 14 is cancelled. You get two more days to study.",
            "The final exam on December 14 is cancelled; the review is as planned; we write on December 16.",
            "The final exam on December 14 is cancelled. We could not get a room and will write on December 16.",
            "The final exam on December 14 is cancelled. A new exam was scheduled for December 16.",
            "The final exam on December 14 is cancelled. The deadline that the registrar gave us for it is December 16.",
            // The room or the hour.
            "The final exam on December 14 in Room 204 is cancelled; we are now in Room 310 at the same time.",
            "The final exam on December 14 is cancelled. On Wednesday in the lecture hall, then.",
            "The final exam on December 14 is cancelled. It is in DH 110.",
            "The final exam on December 14 is cancelled; it starts at 2 pm.",
            "The final exam on December 14 is cancelled. See the course page for the time and room.",
            "期末考试已取消，时间另行通知。",
            "期末考试取消。改在线上进行。",
            "期末考试取消，现改为居家开卷作答。",
            "期末考试取消，新的日期尚未确定。",
            "期末考试已取消，下周三上午补考。",
        ];
        let others = lines.map(|line| (line, told(line))).into_iter();
        let others: Vec<_> = others
            .filter(|(_, told)| *told != (false, vec![]))
            .collect();
        assert_eq!(others, []);
    }

    /// The other days and places are not the exam's.
    #[test]
    fn an_exam_that_is_cancelled_is_none_beside_other_work() {
        let lines = [
            "The final exam on December 14 is cancelled.",
            "FINAL EXAM CANCELLED\nThe final exam on December 14 is cancelled. Have a good break!",
            "The final exam is cancelled; the essay counts 60% instead.",
            "The final exam is cancelled. The final paper is due on December 16, 2026.",
            "The final exam is cancelled. Instead, submit a portfolio by December 16, 2026. It is due at 5 pm.",
            "The final exam is cancelled. There will be a take-home essay instead, posted on December 10.",
            "The final exam is cancelled. Project presentations will be held on December 14, 2026 in Room 204.",
            "The final exam is cancelled. Instead of the exam, there will be a presentation on December 8, 2026.",
            "The final exam is cancelled. The exam is replaced by a project on December 16, 2026.",
            "The final exam is cancelled. The last lecture will be held on December 8, 2026 in DH 110.",
            "The final exam is cancelled. Your grade will be based on the midterm (October 20) and the project (December 4).",
            "The final exam is cancelled. If you have questions, come to my office on Friday.",
            "The final exam is cancelled. As I told you in class on Tuesday, the essay counts 60%.",
            "The final exam is cancelled. Enjoy the break and see you in January!",
            "The final exam was planned for December 14. The final exam has been cancelled.",
            "The final exam on December 14 is cancelled. There is nothing to bring on December 14.",
            "The final exam is cancelled. It will not be rescheduled.",
            "The final exam is cancelled. There will be no make-up exam.",
            "The final exam is cancelled. You do not have to come to DH 110.",
            "期末考试取消。期末论文请于2026年12月16日前提交。",
            "期末考试取消，课程论文12月16日截止。",
            "期末考试取消。考试成绩于12月20日公布。",
            "期末考试取消，不再补考。",
            // "There is none" needs no such look.
            "There is no final exam in this course. We meet on December 16, 2026 in Room 204.",
            "The final exam on December 14 is cancelled: there is no final exam. We meet on December 16.",
        ];
        let others = lines.map(|line| (line, told(line))).into_iter();
        let others: Vec<_> = others.filter(|(_, told)| *told != (true, vec![])).collect();
        assert_eq!(others, []);
    }

    /// Only the whole exam of this course has a new day so.
    #[test]
    fn only_a_cancelled_final_exam_gives_the_next_words_its_name() {
        for text in [
            "The final exam review on December 10 is cancelled. It will be held on December 16, 2026.",
            "The office hours before the final exam on December 14 are cancelled. They will be held on December 16, 2026.",
            "The review for the final exam on December 10 is cancelled. It will be held on December 16, 2026.",
            "The final exam for section 2 is cancelled. It will be held on December 16, 2026.",
            "The final exam on December 14 is cancelled if nobody registers. It will be held on December 16, 2026.",
            "If the final exam on December 14 is cancelled, it will be held on December 16, 2026.",
            "The final exam on December 14 is not cancelled. It will be held on December 16, 2026.",
            "The final exam in DEMO205 is cancelled. It will be held on December 16, 2026.",
            "The final exam on December 14 is cancelled. The review stays. It will be held on December 16, 2026.",
            "The lecture is cancelled. It will be held on December 16, 2026.",
            "The final exam is worth 40%. It will be held on December 16, 2026.",
        ] {
            assert_eq!(told(text).1, Vec::<u32>::new(), "{text}");
        }
    }
}
