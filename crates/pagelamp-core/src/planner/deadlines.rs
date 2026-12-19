//! Which deadlines of a study plan no task is for.
//!
//! The model doesn't say which deadline a task is for, so it is worked out from titles, kinds and
//! days. A hint that is wrong next to a task that is there does more harm than a missing one: in
//! doubt a deadline has a task. It has one if
//! - a task's title may name it (`Title`): what two titles name is compared, in English and
//!   Chinese, with the numbers ("A2" is "Assignment 2", "期中考试" the midterm). Of several
//!   deadlines a title names those that no other one fits better: "Work on Problem Set 1" isn't for
//!   Problem Set 2, but "Review for the quiz" may be for both quizzes;
//! - or a task that names none is done in its days, or may have been meant for it (`may_be_for`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::{Captures, Regex};
use unicode_normalization::UnicodeNormalization;

use super::{OF_ANY_BLOCK, PlanDeadline, TaskKind, Word, in_clauses};
use crate::graded::regex;
use crate::model::EventKind;

/// A task of the plan, as far as it tells what it is for.
pub(super) struct Planned<'a> {
    pub(super) title: &'a str,
    pub(super) kind: TaskKind,
    /// `None`: it has none, or one that isn't known.
    pub(super) course: Option<&'a str>,
    /// Its first and last day. `None`: it found no place and has no latest day.
    pub(super) days: Option<(NaiveDate, NaiveDate)>,
    /// It reads what has no material yet, so it is for no deadline.
    pub(super) is_new: bool,
}

/// The deadlines that no task is for, soonest first.
pub(super) fn without_a_task(
    deadlines: &[PlanDeadline],
    tasks: &[Planned<'_>],
) -> Vec<PlanDeadline> {
    let titles: Vec<Title> = deadlines.iter().map(Title::of_deadline).collect();
    let meant: Vec<Meant> = tasks
        .iter()
        .map(|task| Meant::by(task, deadlines, &titles))
        .collect();
    let mut has_one: Vec<bool> = (0..deadlines.len())
        .map(|at| meant.iter().any(|meant| meant.names.contains(&at)))
        .collect();
    let is_named = has_one.clone();
    for (task, meant) in tasks.iter().zip(&meant) {
        for at in may_be_for(task, meant, deadlines, &titles, &is_named) {
            has_one[at] = true;
        }
    }
    let without = deadlines
        .iter()
        .zip(has_one)
        .filter(|(_, has_one)| !has_one);
    let mut without: Vec<PlanDeadline> = without.map(|(deadline, _)| deadline.clone()).collect();
    without.sort_by_key(|deadline| deadline.due);
    without
}

/// Tests so close together that one review may be for all of them, in days.
const CLOSE: i64 = 4;

/// The deadlines that `task` may be for though it doesn't name them, unless it is plain what it is
/// for. One without a course may be for any course's.
fn may_be_for(
    task: &Planned<'_>,
    meant: &Meant,
    deadlines: &[PlanDeadline],
    titles: &[Title],
    is_named: &[bool],
) -> Vec<usize> {
    if task.is_new {
        return Vec::new();
    }
    let ends = task.days.map(|(_, ends)| ends);
    let is_ahead = |at: &usize| ends.is_none_or(|ends| ends <= deadlines[*at].due);
    let mut ahead: Vec<usize> = (0..deadlines.len()).filter(is_ahead).collect();
    ahead.sort_by_key(|&at| deadlines[at].due);
    let perhaps = ahead.iter().filter(|at| meant.perhaps.contains(at));
    let mut may: Vec<usize> = perhaps.copied().collect();
    if meant.is_plain || task.course.is_none() && task.kind.is_reading() {
        return may;
    }
    let is_test = |at: &usize| titles[*at].is_test;
    let of = |course: Option<&str>| -> Vec<usize> {
        let ahead = ahead.iter().copied();
        let of_course = ahead.filter(|&at| deadlines[at].course_id.as_deref() == course);
        of_course.collect()
    };
    // The first that fits, and what is due within `days` of it.
    let next = |ahead: &[usize], days: i64, fits: &dyn Fn(&usize) -> bool| -> Vec<usize> {
        let mut fitting = ahead.iter().copied().filter(|at| fits(at)).peekable();
        let first = fitting.peek().map(|&at| deadlines[at].due);
        let is_close =
            |at: &usize| first.is_some_and(|first| (deadlines[*at].due - first).num_days() <= days);
        fitting.filter(is_close).collect()
    };
    let mut courses: Vec<Option<&str>> = match task.course {
        Some(course) => vec![Some(course)],
        None => ahead
            .iter()
            .map(|&at| deadlines[at].course_id.as_deref())
            .collect(),
    };
    courses.sort_unstable();
    courses.dedup();
    for course in courses {
        let ahead = of(course);
        let tests = next(&ahead, CLOSE, &is_test);
        let has_test = !tests.is_empty();
        match task.kind {
            // The last look at some work is for the next that is handed in.
            _ if meant.hands_in => {
                may.extend(next(&ahead, 0, &|_| true));
                may.extend(next(&ahead, 0, &|at| !is_test(at)));
            }
            // Who goes over a lecture prepares for the quiz on it, but does no work on a problem
            // set. (On "Week 5 reflection" they may.)
            TaskKind::Read | TaskKind::CatchUp => {
                let next = next(&ahead, 0, &|_| true);
                let fits = |at: &usize| is_test(at) || meant.alike.contains(at);
                may.extend(next.into_iter().filter(fits));
            }
            TaskKind::Review => {
                let next = next(&ahead, 0, &|_| true);
                let fits = |at: &usize| !has_test || meant.alike.contains(at);
                may.extend(next.into_iter().filter(fits));
                may.extend(tests);
            }
            TaskKind::Practice => {
                may.extend(next(&ahead, 0, &|_| true));
                may.extend(tests);
            }
            TaskKind::PrepareDeadline => {
                may.extend(next(&ahead, 0, &|_| true));
                // Another one may lie between, and long work begins weeks before.
                if meant.others.is_empty() && meant.names.is_empty() {
                    may.extend(next(&ahead, 0, &|at| !is_named[*at]));
                    may.extend(ahead.iter().filter(|at| titles[**at].is_long()));
                }
            }
        }
        // Who reviews for a course that has no test may do it for one that no course is linked to.
        if !has_test && matches!(task.kind, TaskKind::Review | TaskKind::Practice) {
            let fits = |at: &usize| is_test(at) && !meant.others.contains(at);
            may.extend(next(&of(None), CLOSE, &fits));
        }
        // A title that names nothing can't be named either.
        may.extend(ahead.iter().filter(|at| titles[**at].is_blank()));
    }
    // "Work on Problem Set 1" isn't for Problem Set 2, whatever is listed.
    if matches!(task.kind, TaskKind::PrepareDeadline | TaskKind::Practice) {
        may.retain(|at| !meant.others.contains(at));
    }
    may
}

/// What a task's title says it is for.
struct Meant {
    /// The deadlines it may name.
    names: Vec<usize>,
    /// The deadlines of its course that have another number: "Work on Problem Set 1" says it isn't
    /// for Problem Set 2.
    others: Vec<usize>,
    /// The deadlines that name the same week, chapter or lecture.
    alike: Vec<usize>,
    /// The deadlines of its course that it may be for, whatever else it names: those in the other language, where each title has words that the table of kinds
    /// doesn't know ("小组作业" may be the "Group project"), and the steps on the way to what it
    /// names ("Choose your essay topic" for "Topic choice").
    perhaps: Vec<usize>,
    /// Whether it ends some work: "Check your answers and hand in".
    hands_in: bool,
    /// Whether it is plain that it is for those it names. "Review the Genetics lectures" may be
    /// for the next quiz though a Genetics essay is due some day.
    is_plain: bool,
}

impl Meant {
    fn by(task: &Planned<'_>, deadlines: &[PlanDeadline], titles: &[Title]) -> Meant {
        let is_work = task.kind == TaskKind::PrepareDeadline;
        let title = match task.kind {
            // In "期中前写完书目" the midterm only tells when.
            TaskKind::PrepareDeadline => Title::of(&BEFORE_ZH.replace_all(task.title, " ")),
            TaskKind::Practice => Title::of(task.title),
            // Who goes over "L4 to L6" has lectures, no labs.
            _ => Title::of(&L_OF_LECTURE.replace_all(task.title, "lecture $1")),
        };
        let begins = task.days.map(|(begins, _)| begins);
        let (mut others, mut alike) = (Vec::new(), Vec::new());
        let mut linked: Vec<(usize, BTreeSet<String>)> = Vec::new();
        let mut unlinked: Vec<(usize, BTreeSet<String>)> = Vec::new();
        for (at, deadline) in deadlines.iter().enumerate() {
            let course = deadline.course_id.as_deref();
            if course.is_some() && task.course.is_some() && course != task.course
                || begins.is_some_and(|day| day > deadline.due)
            {
                continue;
            }
            match title.shares(&titles[at]) {
                Shared::OtherNumber => others.push(at),
                Shared::These(mut shared) if course.is_some() => {
                    // Every title of a course can have its code.
                    shared.retain(|one| !one.starts_with(CODE));
                    if shared.iter().any(|one| one.starts_with(PLACE)) {
                        alike.push(at);
                    }
                    linked.push((at, shared));
                }
                Shared::These(shared) => unlinked.push((at, shared)),
            }
        }
        let tells = |at: usize, shared: &BTreeSet<String>| {
            !shared.is_empty()
                && (titles[at].is_blank() || shared.iter().any(|one| is_telling(one)))
        };
        let fits_less = |shared: &BTreeSet<String>| {
            let mut all = linked.iter();
            all.any(|(_, more)| more.len() > shared.len() && more.is_superset(shared))
        };
        let named = linked
            .iter()
            .filter(|(at, shared)| tells(*at, shared) && !fits_less(shared));
        let named: Vec<&(usize, BTreeSet<String>)> = named.collect();
        let has_number = |shared: &BTreeSet<String>| {
            let mut each = shared.iter();
            each.any(|one| one.contains('#') && is_telling(one))
        };
        let is_plain = named.iter().any(|(at, shared)| {
            let is_kind = |one: &str| one.starts_with("kind:") && is_work;
            let mut each = shared.iter();
            has_number(shared)
                || each.any(|one| one == TEST || is_kind(one))
                // "A cheat sheet on enzymes" isn't plainly for the "Enzyme lab report".
                || is_work && titles[*at].has_half(shared)
        });
        let has_one = named.iter().any(|(_, shared)| has_number(shared));
        // ("阅读第3章，写阅读回应" is work too.)
        let is_any_work = is_work || task.title.contains('写');
        let is_of_course = |at: &usize| {
            task.course.is_some() && deadlines[*at].course_id.as_deref() == task.course
        };
        // "The midterm" may be an essay where the course has no test of that name.
        let is_called = |test: &str, more: &str, at: &usize| {
            let has = |title: &Title, one: &str| title.named.contains_key(one);
            let mut of_course = (0..deadlines.len()).filter(is_of_course);
            has(&title, test)
                && has(&titles[*at], more)
                && of_course.all(|at| !has(&titles[at], test))
        };
        let perhaps = |at: &usize| {
            let theirs = &titles[*at];
            let is_foreign = theirs.is_chinese != title.is_chinese
                && theirs.has_own_words()
                && title.has_own_words()
                && !theirs.is_test;
            let mut later = named.iter().map(|(at, _)| deadlines[*at].due);
            let is_step = theirs.is_step && later.any(|due| due > deadlines[*at].due);
            is_any_work && !has_one && (is_foreign || is_step)
                || is_called(MIDTERM, "more:midterm", at)
                || is_called(FINAL, "more:final", at)
        };
        let of_course = (0..deadlines.len()).filter(is_of_course);
        let perhaps = of_course.filter(perhaps).collect();
        let mut names: Vec<usize> = named.iter().map(|(at, _)| *at).collect();
        // What a deadline of the task's own course has too doesn't tell one without a course:
        // "Work on the essay" is for that course's essay, not for "DEMO205 essay". But the two may
        // be one deadline in two calendars, and "the quiz" may be the one that comes first.
        for (at, mut shared) in unlinked {
            for (own, theirs) in &linked {
                let days = (deadlines[at].due - deadlines[*own].due).num_days();
                let is_of_another = days > 1 || !titles[*own].has_codes_of(&titles[at]);
                if task.course.is_some() && days != 0 && is_of_another {
                    shared.retain(|one| !theirs.contains(one));
                }
            }
            if tells(at, &shared) {
                names.push(at);
            }
        }
        Meant {
            names,
            others,
            alike,
            perhaps,
            hands_in: HANDS_IN.is_match(task.title),
            is_plain,
        }
    }
}

/// What a title names, each with its numbers.
#[derive(Default)]
struct Title {
    named: BTreeMap<String, BTreeSet<u32>>,
    /// "a2" for "Assignment 2", "cr1" for "Case report 1".
    initials: BTreeSet<String>,
    /// The words that may be initials: "A2", "CR1".
    short: BTreeSet<String>,
    /// For a deadline: a quiz or an exam.
    is_test: bool,
    /// For a deadline: a step on the way to a work that it doesn't name, as "Rough draft".
    is_step: bool,
    /// Whether any of it is Chinese.
    is_chinese: bool,
}

/// What two titles share.
enum Shared {
    These(BTreeSet<String>),
    /// They name the same with another number, and nothing with the same one.
    OtherNumber,
}

/// Any quiz or exam, or the one a title doesn't say more of: "the test".
const TEST: &str = "test";
const MIDTERM: &str = "test:midterm";
const FINAL: &str = "test:final";
const QUIZ: &str = "test:quiz";
const HOMEWORK: &str = "kind:homework";
const ESSAY: &str = "kind:essay";
const REPORT: &str = "kind:report";
const LAB: &str = "kind:lab";
const PROJECT: &str = "kind:project";
const PRESENTATION: &str = "kind:presentation";
/// Where something is in the course, and what only tells two works of one name apart: these name
/// no deadline by themselves.
const PLACE: &str = "place:";
const MORE: &str = "more:";
const CODE: &str = "code:";

fn is_telling(one: &str) -> bool {
    ![PLACE, MORE].iter().any(|kind| one.starts_with(kind))
}

/// The words for a kind of work, each in the singular.
const KINDS: [(&str, &str); 24] = [
    ("quiz", QUIZ),
    ("quizze", QUIZ),
    ("exam", TEST),
    ("examination", TEST),
    ("test", TEST),
    ("assignment", HOMEWORK),
    ("assign", HOMEWORK),
    ("assgn", HOMEWORK),
    ("homework", HOMEWORK),
    ("hw", HOMEWORK),
    ("ps", HOMEWORK),
    ("pset", HOMEWORK),
    ("essay", ESSAY),
    ("paper", ESSAY),
    ("report", REPORT),
    ("writeup", REPORT),
    ("lab", LAB),
    ("laboratory", LAB),
    ("project", PROJECT),
    ("presentation", PRESENTATION),
    ("presenting", PRESENTATION),
    ("present", PRESENTATION),
    ("talk", PRESENTATION),
    ("midterm", MIDTERM),
];

/// What a letter or two stand for before a number: "A2", "L4", "MT 1".
const SHORT_KINDS: [(&str, &str); 7] = [
    ("a", HOMEWORK),
    ("asst", HOMEWORK),
    ("l", LAB),
    ("q", QUIZ),
    ("qz", QUIZ),
    ("mt", MIDTERM),
    ("tt", TEST),
];

const PLACES: &str = "week wk chapter ch lecture lec module mod unit section part page session topic \
    day block";
/// What has its own numbers within a work.
const PARTS: &str = "exercise question problem section entry task step item figure attempt";
const MORE_WORDS: &str = "outline draft proposal plan summary online group reading note slide";
/// Words of study that don't tell what it is for.
const OF_STUDY: &str = "the for own all any its due new old get use per not but you our out off from \
    this that these those your their each both some more most other another into over under than \
    material content concept course class idea term textbook example key list time day today \
    tomorrow weekend remaining upcoming past work working take taking taken going done make sure \
    monday tuesday wednesday thursday friday saturday sunday \
    january february march april may june july august september october november december \
    jan feb mar apr jun jul aug sep sept oct nov dec";

/// Kinds of work in Chinese, the longer before the shorter.
const KINDS_ZH: [(&str, &[&str]); 50] = [
    ("期中论文", &["more:midterm", ESSAY]),
    ("期中报告", &["more:midterm", REPORT]),
    ("期中项目", &["more:midterm", PROJECT]),
    ("期中作业", &["more:midterm", HOMEWORK]),
    ("期中展示", &["more:midterm", PRESENTATION]),
    ("期中汇报", &["more:midterm", PRESENTATION]),
    ("期末论文", &["more:final", ESSAY]),
    ("期末报告", &["more:final", REPORT]),
    ("期末项目", &["more:final", PROJECT]),
    ("期末大作业", &["more:final", HOMEWORK, PROJECT]),
    ("期末作业", &["more:final", HOMEWORK]),
    ("期末展示", &["more:final", PRESENTATION]),
    ("期末汇报", &["more:final", PRESENTATION]),
    ("期中考试", &[MIDTERM]),
    ("期中测验", &[MIDTERM]),
    ("期中考", &[MIDTERM]),
    ("期中", &[MIDTERM]),
    ("期末考试", &[FINAL]),
    ("期末考", &[FINAL]),
    ("期末", &[FINAL]),
    ("小测验", &[QUIZ]),
    ("小测", &[QUIZ]),
    ("测验", &[QUIZ]),
    ("小考", &[QUIZ]),
    ("随堂测", &[QUIZ]),
    ("往年试题", &[TEST]),
    ("往年试卷", &[TEST]),
    ("历年真题", &[TEST]),
    ("模拟题", &[TEST]),
    ("模拟卷", &[TEST]),
    ("考试", &[TEST]),
    ("测试", &[TEST]),
    ("备考", &[TEST]),
    ("大作业", &[HOMEWORK, PROJECT]),
    ("作业", &[HOMEWORK]),
    ("习题集", &[HOMEWORK]),
    ("论文大纲", &[ESSAY, "more:outline"]),
    ("论文提纲", &[ESSAY, "more:outline"]),
    ("论文初稿", &[ESSAY, "more:draft"]),
    ("论文", &[ESSAY]),
    ("实验报告", &[LAB, REPORT]),
    ("口头报告", &[PRESENTATION, REPORT]),
    ("课堂报告", &[PRESENTATION, REPORT]),
    ("报告", &[REPORT]),
    ("实验", &[LAB]),
    ("项目", &[PROJECT]),
    ("汇报", &[PRESENTATION]),
    ("展示", &[PRESENTATION]),
    ("演讲", &[PRESENTATION]),
    ("演示", &[PRESENTATION]),
];

/// The end of some work that is handed in.
static HANDS_IN: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:hand|turn)(?:ing|ed)?[- ]in\b|\bsub(?:mit|mission)|\bupload|\bproofread|",
        "提交|上交|交上"
    ))
});

static STEP: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:draft|outline|proposal|topic|plan|review|bibliography|abstract|summary|",
        r"sources|pitch|prospectus)\b|初稿|提纲|大纲|开题|选题|摘要|互评|书目"
    ))
});

/// What says nothing of the work: dates, times, shares of the mark, the parts of a long task, and
/// words that are no work here ("finish and test", "Q1 to Q3", "from 1945 to the present").
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"\(\s*[0-9]+\s*/\s*[0-9]+\s*\)|[0-9]+(?:\.[0-9]+)?\s*%|[0-9]{1,2}:[0-9]{2}|",
        r"\b[0-9]{1,2}(?:st|nd|rd|th)?\s+(?:of\s+)?(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|",
        r"may|june?|july?|aug(?:ust)?|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\b|",
        r"\b(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|",
        r"sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.?\s+[0-9]{1,2}(?:st|nd|rd|th)?\b|",
        r"\bessay questions?\b|",
        r"\b[0-9]+(?:[-–,][0-9]+)*[-\s]*",
        r"(?:am|pm|points?|pts|marks?|words?|pages?|min|minutes?|h|hours?|hrs?|times)\b|",
        r"\b[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}\b|\b[0-9]{1,2}/[0-9]{1,2}\b|",
        r"\bto the present\b|\bq[0-9]+\s*(?:to|and|through|until|[-–—,&])\s*q?[0-9]+|",
        r"\b(?:finish|write|code|build|run|debug|implement)(?:ing)? and test(?:ing)?\b|",
        r"第?\s*[0-9一二三四五六七八九十]+(?:\s*[到至~、,和—–-]\s*第?\s*[0-9一二三四五六七八九十]+)*\s*[题问]|",
        "(?:编写|实现|调试|运行|编译|开发|完善|修改)?(?:并|和|、)测试|测试(?:代码|程序|用例)|",
        r"[0-9]+\s*月(?:\s*[0-9]+\s*[日号])?|[0-9]+\s*(?:分钟|小时|分|字|页)|",
        r"(?:周|星期|礼拜)[一二三四五六日天末]"
    ))
});
const NUMBER_ZH: &str = "[0-9]{1,2}|[一二三四五六七八九十]{1,3}";
/// "Assign. 3": the full stop ends nothing.
static SHORTENED: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"\b(assign|asst|assgn|ch|chap|lec|no|ex|pt|wk|sec|proj|pres|rep)\.\s*")
});
/// The second practice test isn't Test 2.
static TO_PRACTISE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"\b(practi[cs]e|mock|sample|old|past|previous)\s+(tests?|exams?|midterms?|finals?|quiz(?:zes)?)",
        r"\s*#?[0-9]{1,2}(?:\s*(?:to|and|,|&|-|–)\s*[0-9]{1,2})*\b"
    ))
});
static L_OF_LECTURE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\bl\s?([0-9]{1,2})\b"));
/// (Not "DEMO2010".)
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(^|[^a-z0-9])(?:19|20)[0-9]{2}(?:\s*[-–—/]\s*(?:19|20)?[0-9]{2}\b)?"));
static BEFORE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex("(?:期中|期末|考试|测验|小测|考)(?:考试|考)?\\s*(?:之前|以前|前|之后|以后|后)")
});
static PLACE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        "第?\\s*((?:(?:{NUMBER_ZH})\\s*[到至~、,和—–-]\\s*第?\\s*)*(?:{NUMBER_ZH}))\\s*\
         (周|章|讲|节|课|单元|部分|段|稿|版)"
    ))
});
static KIND_ZH: LazyLock<Regex> = LazyLock::new(|| {
    let kinds: Vec<&str> = KINDS_ZH.iter().map(|(word, _)| *word).collect();
    regex(&format!(
        "((?:第\\s*(?:{NUMBER_ZH})\\s*[次份个篇组场轮回套]?\\s*[和与及、到至]?\\s*)*)({})\
         (\\s*第?(?:{NUMBER_ZH})(?:\\s*[到至~、,和—–-]\\s*第?(?:{NUMBER_ZH}))*)?",
        kinds.join("|")
    ))
});
static A_NUMBER_ZH: LazyLock<Regex> = LazyLock::new(|| regex(NUMBER_ZH));
/// What any task can say: none of it names a deadline.
static OF_STUDY_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "第?[0-9一二三四五六七八九十]+[次份个篇组场轮回套遍]|\
         复习|温习|预习|学习|自习|练习|巩固|准备|完成|自己|独立|自行|继续|开始|检查|提交|整理|\
         阅读|通读|重读|精读|浏览|回顾|梳理|总结|撰写|写作|修改|打磨|动手|\
         资料|材料|内容|讲义|课件|课堂|课程|教材|重点|要点|概念|知识|例题|题目|\
         本周|下周|上周|每周|最后|全部|所有|剩余|相关|之前|之后|今天|明天|时间|部分|并且|以及|新的",
    )
});

impl Title {
    fn of_deadline(deadline: &PlanDeadline) -> Title {
        let mut title = Title::of(&deadline.title);
        let has = |title: &Title, kind: &str| title.named.keys().any(|one| one.starts_with(kind));
        let is_sat = matches!(deadline.kind, EventKind::QuizDue | EventKind::Exam);
        if is_sat && !has(&title, TEST) {
            title.named.insert(TEST.into(), BTreeSet::new());
        }
        let is_kind = has(&title, "kind:");
        title.is_test = is_sat || has(&title, TEST) && !is_kind;
        title.is_step = !title.is_test && !is_kind && STEP.is_match(&deadline.title);
        title
    }

    fn of(title: &str) -> Title {
        let mut this = Title::default();
        let text = title.nfkc().collect::<String>().to_lowercase();
        this.is_chinese = text.contains(is_chinese);
        let text = SHORTENED.replace_all(&text, "$1 ");
        let text = TO_PRACTISE.replace_all(&text, "$1 $2 , ");
        let text = YEAR.replace_all(&text, "$1 , ");
        let text = NOISE.replace_all(&text, " , ");
        let text = PLACE_ZH.replace_all(&text, |found: &Captures| {
            let place = match &found[2] {
                "周" => "week",
                "章" => "chapter",
                "讲" | "节" | "课" => "lecture",
                "单元" => "unit",
                _ => "part",
            };
            this.add(&format!("{PLACE}{place}"), &numbers_zh(&found[1]));
            " , "
        });
        let text = KIND_ZH.replace_all(&text, |found: &Captures| {
            let before = found
                .get(1)
                .map_or(BTreeSet::new(), |n| numbers_zh(n.as_str()));
            let after = found
                .get(3)
                .map_or(BTreeSet::new(), |n| numbers_zh(n.as_str()));
            let kinds = KINDS_ZH.iter().find(|(word, _)| *word == &found[2]);
            for kind in kinds.map_or(&[][..], |(_, kinds)| kinds) {
                this.add(kind, &before);
                this.add(kind, &after);
            }
            " , "
        });
        let rest = OF_STUDY_ZH.replace_all(&text, " ");
        let chars: Vec<char> = rest.chars().collect();
        for two in chars
            .windows(2)
            .filter(|two| two.iter().all(|c| is_chinese(*c)))
        {
            this.add(&format!("pair:{}{}", two[0], two[1]), &BTreeSet::new());
        }
        let rest: String = text
            .chars()
            .map(|c| if is_chinese(c) { ',' } else { c })
            .collect();
        this.add_words(&in_clauses(&rest));
        this
    }

    fn add(&mut self, one: &str, numbers: &BTreeSet<u32>) {
        self.named.entry(one.into()).or_default().extend(numbers);
    }

    /// What the words that aren't Chinese name. A number belongs to the words right before it.
    fn add_words(&mut self, words: &[Word]) {
        // The things named without a word of any block between them, and the words they are.
        let mut run: Vec<Vec<String>> = Vec::new();
        let mut run_words: Vec<&str> = Vec::new();
        let mut at = 0;
        while at < words.len() {
            if at > 0 && words[at - 1].clause != words[at].clause {
                run.clear();
                run_words.clear();
            }
            let text = words[at].text.as_str();
            let next = words
                .get(at + 1)
                .filter(|next| next.clause == words[at].clause);
            let next = next.map_or("", |next| next.text.as_str());
            if !run.is_empty() && ["no", "nr", "number"].contains(&text) && number(next).is_some() {
                at += 1;
                continue;
            }
            let (mut numbers, after) = numbers_at(words, at);
            // "Part A"
            let is_place = run.last().is_some_and(|one| one[0].starts_with(PLACE));
            if is_place && let [letter @ b'a'..=b'h'] = text.as_bytes() {
                numbers.insert(u32::from(letter - b'a') + 1);
            }
            if !numbers.is_empty() {
                // "the quiz (lectures 3 and 4)", "the problem set (part 2)", "the presentation
                // (group 4)": of the last one only.
                let is_own = |one: &Vec<String>| !is_telling(&one[0]) || one[0].starts_with(CODE);
                let is_last = run.last().is_some_and(is_own);
                let of = if is_last { run.len() - 1 } else { 0 };
                for one in run[of..].iter().flatten() {
                    self.add(one, &numbers);
                }
                for from in 0..run_words.len() {
                    let letters = run_words[from..]
                        .iter()
                        .filter_map(|word| word.chars().next());
                    let letters: String = letters.collect();
                    let with = numbers.iter().map(|number| format!("{letters}{number}"));
                    self.initials.extend(with);
                }
                run.clear();
                run_words.clear();
                at = after.max(at + 1);
                continue;
            }
            let (mut named, taken) = named_at(text, next);
            // "Homework exercises 1 to 4", "journal entry 2". (But "Exercise 4" is the work.)
            let part = singular(text);
            if !run.is_empty() && PARTS.split_whitespace().any(|one| one == part) {
                named = vec![format!("{PLACE}{part}")];
            }
            if named.is_empty() {
                run.clear();
                run_words.clear();
                at += 1;
                continue;
            }
            let ordinal = at.checked_sub(1).and_then(|at| ordinal(&words[at].text));
            let is_kind = named
                .iter()
                .any(|one| is_telling(one) && !one.starts_with("word:"));
            let mut numbers = BTreeSet::from_iter(ordinal.filter(|_| is_kind));
            if let Some((_, number)) = letters_and_number(text) {
                numbers.insert(number);
                self.short.insert(text.to_string());
            }
            for one in &named {
                self.add(one, &numbers);
            }
            run.push(named);
            run_words.extend(words[at..at + taken].iter().map(|word| word.text.as_str()));
            at += taken;
        }
    }

    /// Whether it names nothing that tells it from others: "Practice".
    fn is_blank(&self) -> bool {
        let mut named = self.named.keys();
        !named.any(|one| is_telling(one) && !one.starts_with(CODE))
    }

    /// Whether it has words of its language that aren't in the table of kinds.
    fn has_own_words(&self) -> bool {
        self.named.keys().any(|one| match one.split_once(':') {
            Some(("pair", _)) => self.is_chinese,
            Some(("more", _)) => !self.is_chinese,
            Some(("word", word)) => {
                let is_kind = KINDS.iter().any(|(kind, _)| *kind == word);
                !self.is_chinese && !is_kind && word != "problemset"
            }
            _ => false,
        })
    }

    /// Whether work on it begins long before it is due.
    fn is_long(&self) -> bool {
        let long = [ESSAY, PROJECT, PRESENTATION];
        long.iter().any(|kind| self.named.contains_key(*kind))
    }

    /// Whether `shared` is at least half of its words.
    fn has_half(&self, shared: &BTreeSet<String>) -> bool {
        let is_word = |one: &&String| one.starts_with("word:") || one.starts_with("pair:");
        let words: Vec<&String> = self.named.keys().filter(is_word).collect();
        let both = words.iter().filter(|one| shared.contains(**one)).count();
        both > 0 && both * 2 >= words.len()
    }

    /// Whether it has each course code that `other` has.
    fn has_codes_of(&self, other: &Title) -> bool {
        let mut codes = other.named.keys().filter(|one| one.starts_with(CODE));
        codes.all(|one| self.named.contains_key(one))
    }

    fn shares(&self, other: &Title) -> Shared {
        let mut shared = BTreeSet::new();
        let (mut has_number, mut is_other) = (false, false);
        for (one, numbers) in &self.named {
            let Some(theirs) = other.named.get(one) else {
                continue;
            };
            if let Some(number) = numbers.intersection(theirs).next() {
                shared.insert(format!("{one}#{number}"));
                has_number |= is_telling(one);
            } else if !numbers.is_empty() && !theirs.is_empty() {
                is_other |= is_telling(one);
                continue;
            } else if one.starts_with(PLACE) {
                continue;
            }
            shared.insert(one.clone());
        }
        for short in self.short.intersection(&other.initials) {
            shared.insert(format!("short:#{short}"));
            has_number = true;
        }
        for short in other.short.intersection(&self.initials) {
            shared.insert(format!("short:#{short}"));
            has_number = true;
        }
        if is_other && !has_number {
            return Shared::OtherNumber;
        }
        // "The test" may be any quiz or exam.
        let tests = |title: &Title| -> Vec<(bool, BTreeSet<u32>)> {
            let tests = title.named.iter().filter(|(one, _)| one.starts_with(TEST));
            tests
                .map(|(one, numbers)| (one == TEST, numbers.clone()))
                .collect()
        };
        let is_one = |(any, numbers): &(bool, BTreeSet<u32>), other: &(bool, BTreeSet<u32>)| {
            let one_number =
                numbers.is_empty() || other.1.is_empty() || !numbers.is_disjoint(&other.1);
            (*any || other.0) && one_number
        };
        let theirs = tests(other);
        if shared.iter().any(|one| one.starts_with(TEST))
            || tests(self)
                .iter()
                .any(|one| theirs.iter().any(|other| is_one(one, other)))
        {
            shared.insert(TEST.into());
        }
        Shared::These(shared)
    }
}

fn is_chinese(c: char) -> bool {
    c >= '\u{2E80}' && c.is_alphabetic()
}

/// What the word `text` names, and how many words that takes. Nothing for a word of any block.
fn named_at(text: &str, next: &str) -> (Vec<String>, usize) {
    let in_list = |list: &str, word: &str| list.split_whitespace().any(|one| one == word);
    let one = singular(text);
    let then = singular(next);
    let kind = |word: &str| {
        KINDS
            .iter()
            .find(|(one, _)| *one == word)
            .map(|(_, kind)| *kind)
    };
    let is_handed_in = kind(&then).is_some_and(|kind| !kind.starts_with(TEST));
    if let Some((letters, _)) = letters_and_number(text) {
        let short = SHORT_KINDS.iter().find(|(one, _)| *one == letters);
        let named = match short.map(|(_, kind)| *kind).or_else(|| kind(letters)) {
            Some(kind) => kind.to_string(),
            None if in_list(PLACES, letters) => format!("{PLACE}{}", place(letters)),
            None => format!("word:{letters}"),
        };
        return (vec![named], 1);
    }
    if text.starts_with(char::is_alphabetic) && text.contains(|c: char| c.is_ascii_digit()) {
        return (vec![format!("{CODE}{text}")], 1);
    }
    let is_number = |word: &str| !word.is_empty() && word.chars().all(|c| c.is_ascii_digit());
    if number(next).is_some()
        && let Some((_, kind)) = SHORT_KINDS.iter().find(|(one, _)| *one == text)
    {
        return (vec![kind.to_string()], 1);
    }
    match (one.as_str(), then.as_str()) {
        ("problem" | "prob", "set") => return (vec![HOMEWORK.into(), "word:problemset".into()], 2),
        ("write", "up") => return (vec![REPORT.into()], 2),
        // Old exams are there to practise for one.
        ("past" | "old", "paper") => return (vec![TEST.into()], 2),
        ("final" | "midterm", then) => {
            let (test, more) = match one.as_str() {
                "final" => (FINAL, "more:final"),
                _ => (MIDTERM, "more:midterm"),
            };
            return if kind(then) == Some(TEST) || then == "assessment" {
                (vec![test.into()], 2)
            } else if is_handed_in {
                (vec![more.into()], 1)
            } else if one == "midterm"
                || text == "finals"
                || then.is_empty()
                || then.len() < 3
                || number(next).is_some()
                || in_list(OF_STUDY, then)
                || ["before", "and", "with"].contains(&then)
            {
                (vec![test.into()], 1)
            } else if in_list(OF_ANY_BLOCK, next) || in_list(OF_ANY_BLOCK, then) {
                (Vec::new(), 1)
            } else {
                (vec![more.into()], 1)
            };
        }
        _ => {}
    }
    if let Some(kind) = kind(&one) {
        // ("the homework" and "the essay" are the words of one course too.)
        let mut named = vec![kind.to_string()];
        if !kind.starts_with(TEST) {
            named.push(format!("word:{one}"));
        }
        return (named, 1);
    }
    if in_list(PLACES, &one) {
        return (vec![format!("{PLACE}{}", place(&one))], 1);
    }
    if in_list(MORE_WORDS, &one) {
        return (vec![format!("{MORE}{one}")], 1);
    }
    let letters = text.chars().count();
    if letters <= 4 && is_number(next) && next.len() > 2 {
        return (vec![format!("{CODE}{text}{next}")], 2);
    }
    if letters < 3
        || !text.starts_with(char::is_alphabetic)
        || [text, one.as_str()]
            .iter()
            .any(|word| in_list(OF_ANY_BLOCK, word) || in_list(OF_STUDY, word))
    {
        return (Vec::new(), 1);
    }
    (vec![format!("word:{one}")], 1)
}

/// One name for a place with two.
fn place(word: &str) -> &str {
    match word {
        "wk" => "week",
        "ch" => "chapter",
        "lec" => "lecture",
        "mod" => "module",
        word => word,
    }
}

fn singular(word: &str) -> String {
    if word.len() > 4 && word.ends_with("ies") {
        return format!("{}y", &word[..word.len() - 3]);
    }
    let is_es = ["ches", "shes", "xes", "sses"]
        .iter()
        .any(|end| word.ends_with(end));
    if word.len() > 4 && is_es {
        return word[..word.len() - 2].to_string();
    }
    if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") {
        return word[..word.len() - 1].to_string();
    }
    word.to_string()
}

/// "A2", "week5", "ps3": the letters and the number.
fn letters_and_number(word: &str) -> Option<(&str, u32)> {
    let letters = word.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &word[letters.len()..];
    let is_one = !letters.is_empty()
        && letters.chars().all(|c| c.is_ascii_lowercase())
        && (1..=2).contains(&digits.len());
    is_one.then(|| Some((letters, digits.parse().ok()?)))?
}

/// A number of one or two digits, or in words.
fn number(word: &str) -> Option<u32> {
    let in_words = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let roman = ["", "ii", "iii", "iv"];
    let at = |list: &[&str]| list.iter().position(|one| !word.is_empty() && *one == word);
    match word.len() {
        1 | 2 if word.chars().all(|c| c.is_ascii_digit()) => word.parse().ok(),
        _ => at(&in_words)
            .or_else(|| at(&roman))
            .and_then(|at| u32::try_from(at + 1).ok()),
    }
}

fn ordinal(word: &str) -> Option<u32> {
    let words = ["first", "second", "third", "fourth", "fifth"];
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|end| word.strip_suffix(end));
    match words.iter().position(|one| *one == word) {
        Some(at) => u32::try_from(at + 1).ok(),
        None => digits.filter(|digits| digits.len() < 3)?.parse().ok(),
    }
}

/// The numbers that begin at `at`, and where they end: "3", "3 and 4", "3-5".
fn numbers_at(words: &[Word], at: usize) -> (BTreeSet<u32>, usize) {
    let number_at = |at: usize| words.get(at).and_then(|word| number(&word.text));
    let mut numbers = BTreeSet::new();
    let mut at = at;
    let mut last: Option<u32> = None;
    while let Some(number) = number_at(at) {
        add_range(&mut numbers, last, number);
        last = Some(number);
        let goes_on = words.get(at + 1).is_some_and(|word| {
            ["and", "or", "to", "through", "until"].contains(&word.text.as_str())
        });
        at += if goes_on && number_at(at + 2).is_some() {
            2
        } else {
            1
        };
    }
    (numbers, at)
}

/// "3-5" and "3 to 5" are 3, 4 and 5. ("3, 5" may be read so too: a number more only makes two
/// titles differ less.)
fn add_range(numbers: &mut BTreeSet<u32>, from: Option<u32>, to: u32) {
    let from = from.filter(|from| *from < to && to - from <= 20);
    numbers.extend(from.unwrap_or(to)..=to);
}

fn numbers_zh(text: &str) -> BTreeSet<u32> {
    let digit = |c: char| "一二三四五六七八九".chars().position(|one| one == c);
    let digit = |c: char| digit(c).and_then(|at| u32::try_from(at + 1).ok());
    let mut numbers = BTreeSet::new();
    let mut last = None;
    for found in A_NUMBER_ZH.find_iter(text) {
        let found = found.as_str();
        // "十二", "二十", "二十一"
        let number = found.parse().ok().or_else(|| match found.split_once('十') {
            Some((tens, ones)) => {
                let tens = tens.chars().next().map_or(Some(1), digit)?;
                Some(tens * 10 + ones.chars().next().map_or(Some(0), digit)?)
            }
            None => found.chars().next().and_then(digit),
        });
        if let Some(number) = number {
            add_range(&mut numbers, last, number);
            last = Some(number);
        }
    }
    numbers
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `task` shares with a deadline's title that tells what it is for: `None` if it says it is
    /// for another one.
    fn shared(task: &str, deadline: &str) -> Option<Vec<String>> {
        match Title::of(task).shares(&Title::of(deadline)) {
            Shared::OtherNumber => None,
            Shared::These(shared) => Some(shared.into_iter().filter(|s| is_telling(s)).collect()),
        }
    }

    #[test]
    fn a_title_names_a_deadline_in_its_own_words() {
        for (task, deadline) in [
            ("Work on A2 on your own", "Assignment 2"),
            ("Work on Assignment 2 on your own", "A2"),
            ("Finish PS3", "Problem Set 3"),
            ("Finish HW#2 on your own", "Homework 2"),
            ("Write up Lab 4", "L4 report"),
            ("Work on CR2", "Case report 2"),
            ("Work on Case Report 2 on your own", "CR2 (10%)"),
            ("Review for Quizzes 3 and 4", "Quiz 4"),
            ("Work on Labs 2-4", "Lab 3"),
            ("Work on the second essay", "Essay 2"),
            ("Review for the quiz", "Quiz (online)"),
            ("Review for the test", "Midterm"),
            ("Revise weeks 1-6 for the final", "Final exam"),
            ("Practise past papers", "Final exam"),
            ("Practise for the midterm (1/2)", "Midterm 2"),
            ("Review for the mid-term", "Midterm test, 20%"),
            ("Prepare for the seminar", "Seminar on chapter 4"),
            ("Write your reflections", "Reflection"),
            ("复习第1到6周，准备期中考试", "Midterm"),
            ("复习全部内容，准备期末", "Final exam"),
            ("准备测验", "Quiz 3"),
            ("完成作业二", "第二次作业"),
            ("独立完成第 2 次作业", "A2"),
            ("独立完成Problem Set 2", "习题集2"),
            ("写论文", "Term paper"),
            ("撰写实验报告2", "Lab report 2"),
            ("写影评", "影评（第一稿）"),
            ("准备课堂展示", "Presentation"),
            ("准备期末汇报", "Final presentation"),
            ("写第一次和第二次实验报告", "实验报告1"),
            ("Finish Assignment 3 on your own", "Assign. 3"),
            ("Draw the first sketch", "Sketches"),
            (
                "Rehearse the presentation 2-3 times",
                "Presentation (Group 4)",
            ),
            ("Do homework exercises 1 to 4", "Homework 5"),
            ("Work on the problem set (part 2)", "Problem Set 4"),
            ("Review for the quiz (Lectures 5 to 7)", "Quiz 2"),
            (
                "Work on the research essay (part 1)",
                "Research essay (3,000 words)",
            ),
            ("Take practice test 2", "Test 1"),
            ("Write journal entry 2", "Journal (16 October)"),
            ("完成作业第1到3题", "作业六"),
            ("小论文第二稿", "Short Essay 3"),
            ("做往年试题2022", "Term Test 1"),
        ] {
            let told = shared(task, deadline);
            assert!(
                told.is_some_and(|told| !told.is_empty()),
                "{task} / {deadline}"
            );
        }
        // Another number, or nothing in common but words of any course.
        for (task, deadline) in [
            ("Work on Problem Set 1 on your own", "Problem Set 2"),
            ("Work on A1", "Assignment 2"),
            ("Work on Assignment 2", "Assign. 3"),
            ("Work on Lab report 1 on your own", "Lab report 2"),
            ("Work on Labs 2 and 3", "Lab 4"),
            ("完成第二次作业", "作业三"),
            ("复习小测十二", "小测十一"),
        ] {
            assert_eq!(shared(task, deadline), None, "{task} / {deadline}");
        }
        for (task, deadline) in [
            ("Read Lecture 2 - Output gaps", "Policy brief"),
            ("Go through the week 7 materials", "Course materials quiz"),
            ("Review Lectures 4 to 6", "Lecture 5 quiz"),
            ("Final review of Genetics", "Final exam"),
            ("Start the final project", "Final exam"),
            ("Review for the final exam", "Midterm exam"),
            ("Read chapters 4 and 5", "Chapter 4 summary"),
            ("阅读第5周的材料", "第5周小测"),
            ("复习课程内容", "课程论文"),
            ("准备期末论文", "期末考试"),
            (
                "Read Lecture 6 - Japan from 1945 to the present",
                "Group presentation",
            ),
            ("编写并测试哈希表", "Midterm"),
        ] {
            assert_eq!(shared(task, deadline), Some(vec![]), "{task} / {deadline}");
        }
    }

    type Due = (&'static str, &'static str, EventKind, u32);
    type Task = (TaskKind, &'static str, &'static str, u32);

    const WORK: TaskKind = TaskKind::PrepareDeadline;
    const REVIEW: TaskKind = TaskKind::Review;
    const DUE: EventKind = EventKind::AssignmentDue;
    const QUIZ_DAY: EventKind = EventKind::QuizDue;
    const EXAM: EventKind = EventKind::Exam;

    /// The titles listed for deadlines and tasks of one course (or of `course`, "" for none).
    fn listed(deadlines: &[Due], tasks: &[Task]) -> Vec<String> {
        let day = |d: u32| NaiveDate::from_ymd_opt(2026, 10, d).unwrap();
        let course = |id: &str| Some(id.to_string()).filter(|id| !id.is_empty());
        let deadlines: Vec<PlanDeadline> = deadlines
            .iter()
            .map(|(id, title, kind, due)| PlanDeadline {
                course_id: course(id),
                title: (*title).into(),
                kind: *kind,
                due: day(*due),
            })
            .collect();
        let tasks: Vec<Planned> = tasks
            .iter()
            .map(|(kind, id, title, on)| Planned {
                title,
                kind: *kind,
                course: Some(*id).filter(|id| !id.is_empty()),
                days: Some((day(*on), day(*on))),
                is_new: false,
            })
            .collect();
        let without = without_a_task(&deadlines, &tasks);
        without.into_iter().map(|deadline| deadline.title).collect()
    }

    /// Several deadlines close together, as at the end of a term: a task is often done before
    /// another deadline of its course.
    #[test]
    fn a_task_may_be_done_before_another_deadline() {
        let none: [&str; 0] = [];
        for (deadlines, tasks) in [
            (
                &[
                    ("c1", "Midterm", EXAM, 20),
                    ("c1", "Problem Set 2", DUE, 18),
                ][..],
                &[
                    (WORK, "c1", "Work on Problem Set 2 on your own", 16),
                    (REVIEW, "c1", "Review for the midterm", 17),
                ][..],
            ),
            (
                &[
                    ("c1", "Assignment 2", DUE, 20),
                    ("c1", "Quiz 1", QUIZ_DAY, 18),
                ],
                &[
                    (REVIEW, "c1", "Review for Quiz 1", 16),
                    (WORK, "c1", "Work on A2 on your own", 17),
                ],
            ),
            (
                &[("c1", "期中考试", EXAM, 20), ("c1", "第二次作业", DUE, 18)],
                &[
                    (WORK, "c1", "自己完成作业二", 16),
                    (REVIEW, "c1", "复习第1到6周，准备期中", 17),
                ],
            ),
            // The review names no exam, and the write-up no report: each is for what is left.
            (
                &[("c1", "Final exam", EXAM, 20), ("c1", "Essay", DUE, 19)],
                &[
                    (WORK, "c1", "Write the essay on your own", 15),
                    (REVIEW, "c1", "Go over weeks 1 to 6", 16),
                ],
            ),
            (
                &[("c1", "Policy brief", DUE, 20), ("c1", "Lab 3", DUE, 19)],
                &[
                    (WORK, "c1", "Work on Lab 3 on your own", 16),
                    (WORK, "c1", "Put your argument in writing", 17),
                ],
            ),
        ] {
            assert_eq!(listed(deadlines, tasks), none, "{tasks:?}");
        }
    }

    #[test]
    fn a_task_that_is_for_another_deadline_counts_for_that_one() {
        for (deadlines, tasks, left) in [
            (
                &[
                    ("c1", "Midterm exam", EXAM, 12),
                    ("c1", "Final exam", EXAM, 30),
                ][..],
                &[(REVIEW, "c1", "Review for the midterm exam", 10)][..],
                &["Final exam"][..],
            ),
            (
                &[
                    ("c1", "Problem Set 3", DUE, 18),
                    ("c1", "Midterm", EXAM, 20),
                ],
                &[(REVIEW, "c1", "Review for the midterm", 17)],
                &["Problem Set 3"],
            ),
            (
                &[("c1", "第一次作业", DUE, 18), ("c1", "期中考试", EXAM, 20)],
                &[(REVIEW, "c1", "复习期中考试", 17)],
                &["第一次作业"],
            ),
            (
                &[("c1", "Problem Set 2", DUE, 18)],
                &[(WORK, "c1", "Work on Problem Set 1 on your own", 10)],
                &["Problem Set 2"],
            ),
            (
                &[
                    ("c1", "Module 3 quiz", QUIZ_DAY, 10),
                    ("c1", "Module 4 quiz", QUIZ_DAY, 17),
                ],
                &[(REVIEW, "c1", "Review for the Module 3 quiz", 9)],
                &["Module 4 quiz"],
            ),
            (
                &[
                    ("c1", "Assignment 2 - Part A", DUE, 9),
                    ("c1", "Assignment 2 - Part B", DUE, 23),
                ],
                &[(WORK, "c1", "Finish Assignment 2 Part A on your own", 8)],
                &["Assignment 2 - Part B"],
            ),
            // Reading and reviewing is no work on what is handed in.
            (
                &[("c1", "Essay", DUE, 18)],
                &[(TaskKind::Read, "c1", "Read Lecture 5", 10)],
                &["Essay"],
            ),
            (
                &[("c1", "Lab report 1", DUE, 16), ("c1", "Midterm", EXAM, 28)],
                &[(REVIEW, "c1", "Review Lecture 5", 13)],
                &["Lab report 1"],
            ),
            // A review is for the next test, not for the one a week later.
            (
                &[
                    ("c1", "Quiz 2", QUIZ_DAY, 12),
                    ("c1", "Quiz 3", QUIZ_DAY, 19),
                ],
                &[(REVIEW, "c1", "Review Lectures 3 and 4", 10)],
                &["Quiz 3"],
            ),
            (
                &[("c1", "Essay", DUE, 12), ("c1", "Lab 3", DUE, 19)],
                &[(WORK, "c1", "Work on the essay on your own", 10)],
                &["Lab 3"],
            ),
            // The last look is for the next one, not also for the one after it.
            (
                &[
                    ("c1", "Problem Set 3", DUE, 9),
                    ("c1", "Data exercise 2", DUE, 20),
                ],
                &[
                    (WORK, "c1", "Work on Problem Set 3 on your own", 6),
                    (WORK, "c1", "Check your answers and hand in", 8),
                ],
                &["Data exercise 2"],
            ),
            // Work on one that the table of kinds doesn't know.
            (
                &[("c1", "Lab 3", DUE, 12), ("c1", "Tasting sheet", DUE, 19)],
                &[(WORK, "c1", "Work on the tasting sheet on your own", 10)],
                &["Lab 3"],
            ),
            // No step on the way to an essay that is done before it.
            (
                &[("c1", "Essay", DUE, 9), ("c1", "Peer review", DUE, 20)],
                &[(WORK, "c1", "Finish the essay on your own", 8)],
                &["Peer review"],
            ),
            (
                &[
                    ("c1", "Midterm", EXAM, 12),
                    ("c1", "Midterm essay", DUE, 23),
                ],
                &[(REVIEW, "c1", "Review for the midterm", 10)],
                &["Midterm essay"],
            ),
            // In the other language, but plain, or without a word of its own.
            (
                &[
                    ("c1", "Assignment 3", DUE, 12),
                    ("c1", "Case brief", DUE, 20),
                ],
                &[(WORK, "c1", "独立完成作业三：递归", 10)],
                &["Case brief"],
            ),
            (
                &[
                    ("c1", "Case note 1", DUE, 16),
                    ("c1", "Case note 2", DUE, 30),
                ],
                &[(WORK, "c1", "写 Case note 1（第一段）", 15)],
                &["Case note 2"],
            ),
            // Every title of a course can have its code.
            (
                &[
                    ("c1", "DEMO101 Quiz 1", QUIZ_DAY, 12),
                    ("c1", "DEMO101 Essay", DUE, 20),
                ],
                &[(REVIEW, "c1", "Review DEMO101 Lecture 2", 10)],
                &["DEMO101 Essay"],
            ),
            // Too late for the one, and of another course.
            (
                &[
                    ("c1", "Quiz 2", QUIZ_DAY, 12),
                    ("c2", "Quiz 1", QUIZ_DAY, 19),
                ],
                &[(REVIEW, "c1", "Review for the quiz", 13)],
                &["Quiz 2", "Quiz 1"],
            ),
            // Code that is tested is no test, and questions 1 to 3 aren't Quiz 3.
            (
                &[
                    ("c1", "Assignment 2", DUE, 13),
                    ("c1", "Quiz 3", QUIZ_DAY, 20),
                ],
                &[
                    (WORK, "c1", "Work on Assignment 2: Q1 to Q3", 7),
                    (WORK, "c1", "Work on Assignment 2: finish and test", 12),
                ],
                &["Quiz 3"],
            ),
        ] {
            assert_eq!(listed(deadlines, tasks), left, "{tasks:?}");
        }
    }

    #[test]
    fn a_task_without_a_day_may_be_for_any_day() {
        let deadline = PlanDeadline {
            course_id: Some("c1".into()),
            title: "Quiz 1".into(),
            kind: QUIZ_DAY,
            due: NaiveDate::from_ymd_opt(2026, 10, 12).unwrap(),
        };
        let task = Planned {
            title: "Review weeks 1 to 3",
            kind: REVIEW,
            course: Some("c1"),
            days: None,
            is_new: false,
        };
        assert_eq!(without_a_task(&[deadline], &[task]), []);
    }

    /// "The quiz" may be any of several, and what a title doesn't tell isn't held against a task.
    #[test]
    fn in_doubt_a_deadline_has_a_task() {
        let none: [&str; 0] = [];
        let quizzes = [
            ("c1", "Quiz 1", QUIZ_DAY, 12),
            ("c1", "Quiz 2", QUIZ_DAY, 19),
        ];
        for (deadlines, task) in [
            (&quizzes[..], (REVIEW, "c1", "Review for the quiz", 10)),
            (&quizzes, (REVIEW, "", "Review for the quizzes", 10)),
            // The day of the one is the day before the other, and the review is on it.
            (
                &[("c1", "Quiz 2 (online)", QUIZ_DAY, 9)],
                (REVIEW, "c1", "Review weeks 3 and 4", 8),
            ),
            // Two tests in a few days.
            (
                &[
                    ("c1", "Quiz 4", QUIZ_DAY, 14),
                    ("c1", "Midterm exam", EXAM, 16),
                ],
                (REVIEW, "c1", "Go over weeks 1 to 8", 12),
            ),
            // "Practice" names nothing that a title could name again.
            (
                &[("c1", "Practice", DUE, 19), ("c1", "Quiz 1", QUIZ_DAY, 12)],
                (REVIEW, "c1", "Review Lectures 1 and 2", 10),
            ),
            // Not plainly for the report, so it may be for the quiz.
            (
                &[
                    ("c1", "Quiz 2", QUIZ_DAY, 9),
                    ("c1", "Enzyme lab report", DUE, 23),
                ],
                (WORK, "c1", "Make a cheat sheet on enzymes", 8),
            ),
            // Long work begins before other deadlines.
            (
                &[
                    ("c1", "Discussion post 4", DUE, 14),
                    ("c1", "Term paper", DUE, 30),
                ],
                (WORK, "c1", "Pick a topic and find three sources", 7),
            ),
            // A step on the way to the essay.
            (
                &[("c1", "Topic choice", DUE, 9), ("c1", "Essay", DUE, 30)],
                (WORK, "c1", "Choose your essay topic on your own", 7),
            ),
            // The course's "midterm" is an essay.
            (
                &[
                    ("c1", "Quiz 4", QUIZ_DAY, 21),
                    ("c1", "Midterm essay", DUE, 23),
                ],
                (TaskKind::Practice, "c1", "Work on the midterm", 14),
            ),
            // A course without a test, and a test without a course.
            (
                &[
                    ("", "Psych midterm", EXAM, 15),
                    ("c1", "Research log", DUE, 12),
                ],
                (REVIEW, "c1", "Review Lectures 1 to 3", 8),
            ),
            // For both courses.
            (
                &[("c1", "Midterm", EXAM, 14), ("c2", "Term test", EXAM, 16)],
                (REVIEW, "", "Study both courses' notes", 10),
            ),
            (
                &[("c1", "Lab 5", DUE, 14), ("c1", "Quiz 2", QUIZ_DAY, 16)],
                (REVIEW, "c1", "Review L4 to L6 and finish the lab", 13),
            ),
            (
                &[("c1", "Group project", DUE, 20)],
                (WORK, "c1", "小组作业：写自己负责的部分", 15),
            ),
            (
                &[
                    ("c1", "Annotated bibliography", DUE, 22),
                    ("c1", "Midterm", EXAM, 20),
                ],
                (WORK, "c1", "期中前写完注释书目", 14),
            ),
            // The midterm only tells when.
            (
                &[("c1", "期中考试", EXAM, 20), ("c1", "论文", DUE, 30)],
                (WORK, "c1", "期中前写完初稿", 14),
            ),
            (
                &[("c1", "Reading response 3", DUE, 14)],
                (TaskKind::Read, "c1", "阅读选段，写阅读回应", 9),
            ),
            (
                &[
                    ("c1", "Week 5 reflection", DUE, 12),
                    ("c1", "Quiz 2", QUIZ_DAY, 20),
                ],
                (REVIEW, "c1", "Review the week 5 readings", 10),
            ),
        ] {
            assert_eq!(listed(deadlines, &[task]), none, "{task:?}");
        }
    }

    /// No course is linked to a deadline of the student's own calendar.
    #[test]
    fn a_deadline_without_a_course_needs_a_telling_word() {
        for (deadlines, task, left) in [
            (
                &[("", "Final", EXAM, 15)][..],
                (REVIEW, "c1", "Review for the final", 12),
                &[][..],
            ),
            (&[("", "A2", DUE, 10)], (WORK, "c1", "独立完成A2", 8), &[]),
            (
                &[("", "Problem Set 3 due", DUE, 12)],
                (WORK, "c1", "Work on PS3 on your own", 9),
                &[],
            ),
            (
                &[("", "第二次作业", DUE, 12)],
                (WORK, "", "独立完成第一次作业", 8),
                &["第二次作业"],
            ),
            (
                &[("", "Submit the lab report", DUE, 10)],
                (TaskKind::Read, "c1", "Read the week 3 slides", 8),
                &["Submit the lab report"],
            ),
            (
                &[("", "Essay on the novel", DUE, 10)],
                (WORK, "c1", "Work on Assignment 2 on your own", 8),
                &["Essay on the novel"],
            ),
            // The same one in two calendars, a day apart.
            (
                &[
                    ("c1", "DEMO101 Midterm", EXAM, 20),
                    ("", "DEMO101 Midterm, Hall B", EXAM, 21),
                ],
                (REVIEW, "c1", "Review for the midterm", 19),
                &[],
            ),
            // The quiz that comes first may be the one that is meant.
            (
                &[("", "Quiz 3", QUIZ_DAY, 9), ("c1", "Quiz 4", QUIZ_DAY, 23)],
                (REVIEW, "c1", "Review for the quiz", 8),
                &[],
            ),
            (
                &[("c1", "Quiz 3", QUIZ_DAY, 9), ("", "Quiz 4", QUIZ_DAY, 23)],
                (REVIEW, "c1", "Review for the quiz", 8),
                &["Quiz 4"],
            ),
        ] {
            assert_eq!(listed(deadlines, &[task]), left, "{task:?}");
        }
    }
}
