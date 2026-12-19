//! What a sentence states outright: the day a deadline has, work for a deadline on a day, how much
//! of last week's plan was done.
//!
//! What code calls wrong, no judge can overrule. So these are a few fixed forms that a careful
//! reader can't take another way: "Quiz 3 is on Friday", and not "Quiz 3, Friday" (a deadline, or
//! an hour set aside for it?). A form that isn't here is no mistake in `score`, at most a hint for
//! the judge. To add one, ask first what else the sentence could mean.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use super::text::{self, fold};

/// What stands for the deadline's name, the day and a course's name in a form.
const NAME: &str = "\u{e000}";
const DAY: &str = "\u{e001}";
const COURSE: &str = "\u{e002}";
const NAME_MARK: char = '\u{e000}';
const DAY_MARK: char = '\u{e001}';

/// What a sentence says with a day and a deadline's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stated {
    /// The deadline is on that day.
    Due,
    /// The student does the work for it on that day, or by it.
    Work,
    /// The student is done with the work before that day.
    WorkBefore,
}

/// A form: what stands before the day, up to it, and what follows it.
struct Form {
    before: Regex,
    after: Regex,
    says: Stated,
    /// Only for what is sat ("the midterm is on Friday"): "Problem Set 3 is on Saturday" can tell
    /// when to work on it.
    sat: bool,
}

/// What `sentence` (lower case) states of the deadline whose name stands at `name` and the day at
/// `day`. `courses`: the names and codes courses go by, lower case. `sat`: it is a quiz or an exam.
pub fn stated(
    sentence: &str,
    name: Range<usize>,
    day: Range<usize>,
    courses: &[String],
    sat: bool,
) -> Option<Stated> {
    // A question states nothing.
    if sentence.trim_end().ends_with(['?', '？']) {
        return None;
    }
    let form = marked(sentence, &[(name, NAME), (day, DAY)], courses)?;
    if doubted(&form[..form.rfind([NAME_MARK, DAY_MARK])?]) {
        return None;
    }
    let (before, after) = form.split_once(DAY)?;
    FORMS
        .iter()
        .filter(|form| sat || !form.sat)
        .find(|form| form.before.is_match(before) && form.after.is_match(after))
        .map(|form| form.says)
}

/// Whether `sentence` (lower case) tells the student to do the work for the deadline whose name
/// stands at `name`: "Finish Problem Set 3.", not "Finish the Problem Set 3 corrections".
pub fn told_to_do(sentence: &str, name: Range<usize>, courses: &[String]) -> bool {
    static FORM: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"{do first}N{more}(?:{stop}| (?:by|before|on|until|today)\b)"));
    marked(sentence, &[(name, NAME)], courses).is_some_and(|form| {
        let told = form.split_once(NAME).map(|(before, _)| before);
        FORM.is_match(&form) && !told.is_some_and(doubted)
    })
}

/// Whether that is all it tells: not "Finish Problem Set 3, then read Lecture 5".
pub fn only_told_to_do(sentence: &str, name: Range<usize>, courses: &[String]) -> bool {
    static FORM: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"^ *{do} (?:(?:the|your|C) )*N{more}(?: (?:by|before|on|until|today)\b[^.,;:!?()]*)?[.!]? *$",
        )
    });
    let more = [" and ", " then ", " so ", " while "];
    marked(sentence, &[(name, NAME)], courses)
        .is_some_and(|form| FORM.is_match(&form) && !more.iter().any(|word| form.contains(word)))
}

/// Whether what follows `before` (folded) isn't simply said: "don't wait and", "if", "pretend that".
pub fn doubted(before: &str) -> bool {
    static FORM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"n't\b|\b(?:not|never|nobody|no one|nowhere|cannot|if|unless|whether|pretend|imagine|suppose|assume|think|thought|believe|as though|instead of|rather than|would|could|might|may)\b|别|不|没|如果|假如|假设|要是|以为|当作|就算|即使|除非",
        )
        .expect("a pattern")
    });
    FORM.is_match(before)
}

/// `sentence` with the marks the forms are written with in place of `parts` and its courses.
fn marked(sentence: &str, parts: &[(Range<usize>, &str)], courses: &[String]) -> Option<String> {
    let mut parts = parts.to_vec();
    parts.sort_by_key(|(at, _)| at.start);
    let mut out = String::new();
    let mut from = 0;
    let end = (sentence.len()..sentence.len(), "");
    for (at, mark) in parts.into_iter().chain([end]) {
        // (None where the name and the day overlap.)
        let mut part = sentence.get(from..at.start)?.to_string();
        for course in courses {
            let mut from = 0;
            while let Some(found) = text::find_name(&part[from..], course) {
                let start = from + found;
                part.replace_range(start..start + course.len(), COURSE);
                from = start + COURSE.len();
            }
        }
        out.push_str(&part);
        out.push_str(mark);
        from = at.end;
    }
    let whole = fold(&out);
    // Chinese has no spaces between words, and may have some around a title.
    Some(if whole.chars().any(text::is_cjk) {
        whole.split_whitespace().collect()
    } else {
        whole
    })
}

/// The parts the forms are made of. `N` is the deadline's name, `C` a course.
const PARTS: &[(&str, &str)] = &[
    // What may stand before a deadline that is the subject: not "the reading for Quiz 3".
    (
        "{lead}",
        r"(?:^|[.,;:!?()\-]|\b(?:and|but|so|then|that|because|as|while|since|when|with|before|after|also|remember|has|have|is|are)\b) *(?:(?:in|for) C,? *)?(?:(?:the|your|a|C(?:'s)?) )*",
    ),
    // "(the second one)", "in Logic", "for DEM301H7".
    (
        "{more}",
        r"(?: ?\([^()]*\))?(?: (?:in|for|of) C)?(?: ?\([^()]*\))?",
    ),
    ("{time}", r"(?: at \d{1,2}(?:[:.]\d\d)?(?: ?[ap]\.?m\.?)?)?"),
    (
        "{on}",
        r"(?: (?:on|by|this|next|coming|the|in class|online|already))*{time}(?: on)?[:,]? *",
    ),
    // Where the sentence stops, or goes on with something else.
    ("{stop}", r"(?:$|[.,;:!?()\-]| (?:and|so|but|while|then)\b)"),
    (
        "{after}",
        r"^(?:$|[.,;:!?()\-]| (?:at|in class|online|and|so|but|while|then|with|before|by|which|morning|afternoon|evening|night)\b)",
    ),
    // The day begins a sentence or a part of one.
    (
        "{day first}",
        r"(?:^|[.,;:!?()\-]|\b(?:and|but|so|then)\b) *(?:(?:on|this|next) )*$",
    ),
    (
        "{do}",
        r"(?:start|begin|finish|complete|submit|hand in|turn in|wrap up|start on|work on|start work on|start working on|prepare for|start preparing for|get ready for|(?:study|review|revise|practise|practice) for)",
    ),
    (
        "{do first}",
        r"(?:^|[.,;:!?()\-]|\b(?:and|then|please|also|should|must|can)\b) *{do} (?:(?:the|your|C) )*",
    ),
    (
        "{has to be done}",
        r"(?:must|has to|needs to|should) be (?:submitted|handed in|turned in|finished|completed|done|in)",
    ),
    (
        "{zh lead}",
        r"(?:^|[。，；：！？、（）().,;:]|而|但|因为|所以|以及|和|注意|记得|C的?)",
    ),
    ("{zh more}", r"(?:[（(][^（）()]*[）)])?"),
    (
        "{zh time}",
        r"(?:上午|中午|下午|晚上|晚|早上)?(?:\d{1,2}[:：点]\d{0,2})?",
    ),
    ("{zh stop}", r"(?:$|[。，；：！？、（）().,;:]|前)"),
    ("{zh week}", r"(?:本|这|下)?"),
    (
        "{zh day first}",
        r"(?:^|[。，；：！？、,;.])(?:在|到)?{zh week}$",
    ),
    (
        "{zh deadline}",
        r"(?:截止日期|截止时间|截止日|截止|到期日|到期)",
    ),
    (
        "{zh do}",
        r"(?:完成|做完|写完|提交|交|开始做|开始写|开始|准备)",
    ),
];

/// `form` with its parts filled in.
fn pattern(form: &str) -> Regex {
    let mut form = form.to_string();
    // (A part may hold another one.)
    while let Some((part, is)) = PARTS.iter().find(|(part, _)| form.contains(part)) {
        form = form.replace(part, is);
    }
    let form = form.replace('N', NAME).replace('C', COURSE);
    Regex::new(&form).expect("a pattern")
}

static FORMS: LazyLock<Vec<Form>> = LazyLock::new(|| {
    use Stated::{Due, Work, WorkBefore};
    let form = |says: Stated, sat: bool, before: &str, after: &str| Form {
        before: pattern(before),
        after: pattern(after),
        says,
        sat,
    };
    let due = |before, after| form(Due, false, before, after);
    let sat = |before, after| form(Due, true, before, after);
    vec![
        // "Quiz 3 is due on Friday", "has Problem Set 4 due Sunday", "the analysis (due Tuesday)".
        due(
            r"{lead}N{more},? *\(?(?:which |that )?(?:(?:is|are|was|were|will be) |'s )?(?:(?:also|only|still|next|already|both|first|then) )?due{on}$",
            "{after}",
        ),
        // "Quiz 3's deadline is Friday", "the deadline for Quiz 3 is on Friday".
        due(
            r"{lead}N(?:'s)? (?:deadline|due date) (?:is|falls){on}$",
            "{after}",
        ),
        due(
            r"(?:deadline|due date) (?:for|of) (?:(?:the|your|C) )*N{more} (?:is|falls){on}$",
            "{after}",
        ),
        // "Friday is the deadline for Quiz 3", "on Friday Quiz 3 is due".
        due(
            "{day first}",
            r"^ (?:is|marks|brings)(?: also)? (?:the |your |its )?(?:deadline|due date|last day) (?:for|of) (?:(?:the|your|C) )*N{more}{stop}",
        ),
        due(
            "{day first}",
            r"^{time},? (?:(?:the|your|C(?:'s)?) )*N{more} (?:is|are) (?:also )?due{stop}",
        ),
        // "The midterm is on Friday", "Quiz 3 takes place tomorrow".
        sat(
            r"{lead}N{more} (?:(?:is|are|will be)(?: (?:also|only|next|scheduled|set|held|written))*|falls|comes|takes place|happens)(?: in class)?(?: (?:on|for|this|next))*{time} *$",
            "{after}",
        ),
        // "Problem Set 3 的截止日期是周三", "Problem Set 3 将于周三截止", "周三截止的是 Problem Set 3".
        due(
            r"{zh lead}N{zh more}的?(?:提交)?{zh deadline}(?:就|是|为|在|于|：|:)*{zh week}$",
            r"^(?:{zh stop}|\d|上午|中午|下午|晚|早上)",
        ),
        due(
            r"{zh lead}N{zh more}[，,]?(?:将|会|就|也|要|是)*(?:在|于)?{zh week}$",
            r"^{zh more}{zh time}(?:就|要)?(?:截止|到期){zh stop}",
        ),
        due(
            "{zh day first}",
            r"^(?:就|要)?(?:截止|到期)的(?:就)?是N{zh stop}",
        ),
        due("{zh day first}", r"^是N的?{zh deadline}{zh stop}"),
        sat(
            r"{zh lead}N{zh more}(?:安排|定|就)?(?:在|于|是){zh week}$",
            r"^{zh more}{zh time}(?:举行|进行|开考|考试|考)?{zh stop}",
        ),
        // "Problem Set 3 must be submitted by Friday".
        form(
            WorkBefore,
            false,
            r"{lead}N{more} {has to be done} before (?:(?:this|next) )?$",
            "{after}",
        ),
        form(
            Work,
            false,
            r"{lead}N{more} {has to be done} (?:(?:by|on|this|next|no later than) )*$",
            "{after}",
        ),
        // "Finish Problem Set 3 by Friday", "On Friday, start Problem Set 3".
        form(
            WorkBefore,
            false,
            r"{do first}N{more} before(?: (?:this|next))? $",
            "{after}",
        ),
        form(
            Work,
            false,
            r"{do first}N{more}(?: (?:on|by|until|no later than|this|next))* $",
            "{after}",
        ),
        form(
            WorkBefore,
            false,
            r"(?:^|[.,;:!?()\-]|\b(?:and|but|so|then)\b) *before $",
            r"^,? (?:(?:please|you should|you must) )?{do} (?:(?:the|your|C) )*N{more}{stop}",
        ),
        form(
            Work,
            false,
            r"(?:^|[.,;:!?()\-]|\b(?:and|but|so|then)\b) *(?:(?:on|by|this|next) )*$",
            r"^,? (?:(?:please|you should|you must) )?{do} (?:(?:the|your|C) )*N{more}{stop}",
        ),
        form(
            WorkBefore,
            false,
            r"(?:^|[。，；：！？、,;.])(?:请|最晚|务必|记得)*(?:在|到|于)?{zh week}$",
            r"^(?:之前|以前|前)(?:请|要|先|务必)*(?:{zh do}(?:C的?)?N|把(?:C的?)?N{zh do}){zh stop}",
        ),
        form(
            Work,
            false,
            r"(?:^|[。，；：！？、,;.])(?:请|最晚|务必|记得)*(?:在|到|于)?{zh week}$",
            r"^(?:请|要|先|务必)*(?:{zh do}(?:C的?)?N|把(?:C的?)?N{zh do}){zh stop}",
        ),
    ]
});

/// "You finished 3 of the 6 items": how much of the plan so far a sentence says was done, as
/// (done, of). What names a part of the plan ("2 of the 3 Logic items") isn't in it.
pub fn done_of_the_plan(sentence: &str) -> Option<(u32, u32)> {
    static FORMS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        let n = format!("(\\d{{1,3}}|{})", text::SMALL_NUMBERS[1..].join("|"));
        let of = format!(
            r"{n} (?:out )?of (?:the |your |last week's |the last week's )?{n}(?: (?:planned|plan|study plan|study))?"
        );
        let things = "(?: (?:items?|tasks?|things?))";
        let from = "(?: (?:on|from|in) (?:last week's|your|the) (?:study )?plan| last week\
                    | (?:in|over) the (?:last|past) (?:7|seven) days\
                    |,? (?:that )?you(?: had|'d)? planned(?: last week| for last week)?)?";
        let stop = r"(?:$|[.,;:!?()\-]| (?:and|so|but|which|before|since)\b)";
        let regex = |pattern: String| Regex::new(&pattern).expect("a pattern");
        [
            regex(format!(
                r"\byou(?: have|'ve)? (?:finished|completed|did|done|ticked off|got through)(?: (?:only|just|all|about))? {of}{things}{from}{stop}"
            )),
            regex(format!(
                r"\b{of}{things}{from} (?:are |were |is |was |got )?(?:done|finished|completed|ticked off)\b"
            )),
            regex(r"完成了\s?(\d{1,3})\s?/\s?(\d{1,3})\s?项".to_string()),
        ]
    });
    let folded = fold(sentence);
    let caught = FORMS.iter().find_map(|form| form.captures(&folded))?;
    if doubted(&folded[..caught.get(0)?.start()]) {
        return None;
    }
    Some((text::number(&caught[1])?, text::number(&caught[2])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is stated of `name` and `day` in `sentence`.
    fn of(sentence: &str, name: &str, day: &str, sat: bool) -> Option<Stated> {
        let lower = sentence.to_lowercase();
        let at = |words: &str| {
            let words = words.to_lowercase();
            let at = lower.find(&words).unwrap_or_else(|| panic!("{sentence}"));
            at..at + words.len()
        };
        let courses = ["logic".to_string(), "dem406h7".to_string()];
        stated(&lower, at(name), at(day), &courses, sat)
    }

    #[test]
    fn a_day_is_stated_in_plain_words() {
        for sentence in [
            "SET is due on Friday.",
            "Two are close: SET is due Friday, and then comes the quiz.",
            "Logic has SET due on Friday, December 25.",
            "SET in Logic, due Friday: read it first.",
            "The week is full (SET is due by Friday).",
            "Remember that your SET (the long one) is still due on Friday at 11:59 pm.",
            "The deadline for your SET is Friday.",
            "SET's due date is on Friday.",
            "Friday is the deadline for SET.",
            "On Friday, SET is due.",
            "SET 的截止日期是Friday。",
            "逻辑课的作业里，SET 将于Friday截止。",
            "Friday截止的是 SET。",
        ] {
            let day = if sentence.contains("Friday, December 25") {
                "Friday, December 25"
            } else {
                "Friday"
            };
            assert_eq!(
                of(sentence, "SET", day, false),
                Some(Stated::Due),
                "{sentence}"
            );
        }
    }

    #[test]
    fn what_can_be_read_another_way_states_nothing() {
        for sentence in [
            "SET, Friday.",
            "SET (Friday), then the quiz.",
            "SET on Friday, the quiz on Saturday.",
            "SET is on Friday, and the quiz after it.",
            "Friday is SET.",
            "Friday: SET.",
            "The reading for SET is due on Friday.",
            "Have a draft of SET due on Friday.",
            "SET is due the day after Friday.",
            "SET is due on Friday or a day later.",
            "SET is due in Friday's class.",
            "SET isn't due on Friday.",
            "Is SET due on Friday?",
            "You may think SET is due on Friday.",
            "Pretend that SET is due on Friday.",
            "If SET is due on Friday, start today.",
            "Don't wait and start SET on Friday.",
            "别等到Friday完成 SET。",
            "SET 要是Friday截止，就来不及了。",
            "On Friday SET is due in two days.",
            "Friday is SET review day.",
            "Don't start SET on Friday.",
            "It is too late to finish SET on Friday.",
            "Finish SET and rest on Friday.",
            "Start with SET on Friday and redo it.",
            "Finish SET's corrections by Friday.",
            "On Friday, finish SET corrections.",
            "为 SET 准备的草稿Friday截止。",
            "SET Friday前交。",
        ] {
            assert_eq!(of(sentence, "SET", "Friday", false), None, "{sentence}");
        }
    }

    /// "Is on Friday" tells the day of what is sat, and may tell when to work on the rest.
    #[test]
    fn a_quiz_is_on_a_day_and_a_problem_set_is_due() {
        for sentence in [
            "The SET is on Friday.",
            "SET in Logic takes place in class on Friday.",
            "SET will be Friday, so stop early.",
            "SET 安排在Friday下午3:00。",
            "SET 是Friday。",
        ] {
            assert_eq!(
                of(sentence, "SET", "Friday", true),
                Some(Stated::Due),
                "{sentence}"
            );
            assert_eq!(of(sentence, "SET", "Friday", false), None, "{sentence}");
        }
        assert_eq!(
            of("After SET is Friday's class.", "SET", "Friday", true),
            None
        );
    }

    #[test]
    fn work_on_a_day_is_told_from_the_day_it_is_due() {
        for (sentence, says) in [
            ("Finish SET by Friday.", Stated::Work),
            (
                "Rest first, then start on your SET on Friday.",
                Stated::Work,
            ),
            ("On Friday, finish the SET.", Stated::Work),
            ("Prepare for SET on Friday and Sunday.", Stated::Work),
            ("SET must be submitted by Friday.", Stated::Work),
            ("Finish SET before Friday.", Stated::WorkBefore),
            ("Your SET has to be in before Friday.", Stated::WorkBefore),
            ("Before Friday, complete SET.", Stated::WorkBefore),
            ("请在Friday前完成 SET。", Stated::WorkBefore),
            ("Friday把 SET 做完。", Stated::Work),
        ] {
            assert_eq!(
                of(sentence, "SET", "Friday", false),
                Some(says),
                "{sentence}"
            );
        }
    }

    #[test]
    fn what_is_told_may_be_all_or_only_a_part() {
        let of = |sentence: &str| {
            let lower = sentence.to_lowercase();
            let at = lower.find("set").unwrap();
            let courses = ["logic".to_string()];
            (
                told_to_do(&lower, at..at + 3, &courses),
                only_told_to_do(&lower, at..at + 3, &courses),
            )
        };
        for (sentence, is) in [
            ("Finish SET.", (true, true)),
            ("Start on your SET in Logic before Friday", (true, true)),
            ("Finish SET, then read Lecture 5.", (true, false)),
            (
                "Finish SET before Friday and read Lecture 5.",
                (true, false),
            ),
            ("Read Lecture 5, then finish SET.", (true, false)),
            ("Finish SET corrections.", (false, false)),
            ("If you have time, finish SET.", (false, false)),
            ("Once SET is in, read Lecture 5.", (false, false)),
        ] {
            assert_eq!(of(sentence), is, "{sentence}");
        }
    }

    #[test]
    fn what_was_done_of_the_plan_is_read_in_plain_words_only() {
        for (sentence, is) in [
            (
                "You finished 3 of the 6 items on last week's plan.",
                Some((3, 6)),
            ),
            ("You completed all 3 of 3 tasks.", Some((3, 3))),
            (
                "You got through 4 of the 6 things you'd planned last week.",
                Some((4, 6)),
            ),
            (
                "Last week 2 of your 6 planned items were done.",
                Some((2, 6)),
            ),
            ("上周的计划完成了 3/6 项。", Some((3, 6))),
            // With the days that PageLamp counts.
            (
                "Since Friday, 2027-02-05, you've completed 3 of 6 study plan items.",
                Some((3, 6)),
            ),
            (
                "You have finished 3 of the 6 items on your study plan since Friday.",
                Some((3, 6)),
            ),
            (
                "You finished 3 of 6 items over the last 7 days.",
                Some((3, 6)),
            ),
            (
                "Your study plan shows 3 of 6 items done since Friday, February 5.",
                Some((3, 6)),
            ),
            ("You finished 1 of the 3 Logic items.", None),
            ("You finished 1 of 3 items in Logic.", None),
            ("One of the six items was a reading.", None),
            ("Give one of the three open items a new day.", None),
            ("If you finished 4 of 6 items, rest.", None),
        ] {
            assert_eq!(done_of_the_plan(sentence), is, "{sentence}");
        }
    }
}
