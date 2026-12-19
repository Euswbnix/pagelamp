//! What a title calls graded work in French, German, Spanish and Chinese, in the English words that
//! the forms of `calendar_entry` are written for: "Corrigé de l'examen" is read as "review of exam"
//! and is none, "第5课：小测" as a class with "quiz" in it. The same for a few English names that
//! have a plain one: "Essay 2 deadline", "Prelim 1", "Lab practical".
//!
//! It is only read to tell what an entry is, so it isn't a translation: the number of a piece of
//! work can be another, and everything that is only about an exam is a "review".
//!
//! - Only words that say it without doubt are here. One that has other meanings counts where it stands
//!   like a name: "Partiel 1" and "DEMO101 Parcial", but not "équilibre partiel" and "derivada
//!   parcial"; "Contrôle 2", but not "contrôle de gestion".
//! - What else they are part of comes first: "作业系统" is an operating system.
//! - A title without any of them stays as it is.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use super::{DAY, PART, pattern};

/// A pattern and what stands in its place.
struct Term(Regex, &'static str);

fn term(words: impl AsRef<str>, english: &'static str) -> Term {
    Term(pattern(words.as_ref()), english)
}

/// The characters of the words below, and of the Chinese words in `calendar_entry`, in traditional
/// and in simplified writing.
const TRADITIONAL: &str = "專专 與与 業业 個个 舉举 習习 體体 內内 冊册 準准 製制 務务 單单 參参 發发 後后 週周 響响 圍围 國国 備备 復复 複复 學学 導导 總总 戰战 報报 換换 無无 時时 雜杂 標标 匯汇 彙汇 沒没 註注 測测 點点 療疗 筆笔 綱纲 結结 繪绘 絕绝 統统 績绩 編编 繳缴 節节 範范 補补 計计 講讲 論论 設设 評评 試试 說说 課课 調调 談谈 費费 車车 軟软 輔辅 辯辩 選选 錯错 長长 間间 階阶 際际 隨随 項项 須须 題题 饋馈 驗验";

/// Graded work in Chinese, for what stands before or behind it. (`(?-u:\b)` because
/// `\b` makes the regex crate take its slow engine on Chinese text.)
const WORK_ZH: &str = r"(?:(?:期[中末])?考试|期[中末](?:测[验试]|考)|[补口笔月]考|[口笔]试|(?:[随课]堂|单元|章节)?(?:测验|小测试?|小考)|作业|期[中末]|(?-u:\b)(?:quiz|test|exam|midterm|final|homework|hw|assignment)(?-u:\b))";
/// A number in Chinese: "三", "十二".
const NUMBER_ZH: &str = "[一二三四五六七八九十]{1,3}";
/// No more of the same word: "期末论文", "期末论文（初稿）" and "期末论文周五", not "期末论文指导".
const END_ZH: &str = r"($|[^\p{Han}]|周|星期)";

static CHINESE: LazyLock<Vec<Term>> = LazyLock::new(|| {
    vec![
        // What the words are part of.
        term(
            r"作业(?:系统|调度|计划|管理|成本|车间|疗法|研究|排序|测定)|(?:流水|高空)作业|软[件体]测试|单元测试(?:方法|框架)|(?:心理|智力|人格)测验|测验(?:理论|编制)|科举(?:考试)?(?:制度)?|小测[量度绘]|(?:事务|阶段)提交|[学假周长短定同]期[中末]|期[中末]考点",
            " topic ",
        ),
        term(
            r"(?:报名|[选退加]?[选退][课选]|注册|缴费)[^,，;；。]{0,6}截止",
            " topic ",
        ),
        // Which one it is: "第三次测试", "作业三". Only that it has a number matters.
        term(
            format!(r"第\s*(?:\d+|{NUMBER_ZH})\s*[次个份套]\s*测试"),
            " test 1 ",
        ),
        term(
            format!(r"({WORK_ZH}|测试)\s*{NUMBER_ZH}($|[^一二三四五六七八九十周个次天月年节小分])"),
            "${1}1$2",
        ),
        // Only about it, whatever comes then: "考试前答疑", "期末复习周", "作业3讲解"; but "考试后天" is
        // in two days.
        term(
            format!(r"{WORK_ZH}\s*\d*[之以]?(?:前|后($|[^天]))"),
            " before exam $1",
        ),
        term(
            format!(
                r"{WORK_ZH}\s*\d*\s*的?(?:(?:内容)?总?复习|讲解|讲评|答疑|成绩|(?:参考|标准)?答案|解析|解答|批改|辅导|准备|反馈|总结|查[分卷]|制度)"
            ),
            " exam review ",
        ),
        term(
            format!(r"{WORK_ZH}[周月季]($|[^一二三四五六日天末])"),
            " exam review $1",
        ),
        // The same where it says no more: "考试安排", but "考试时间 14:00" is the exam.
        term(
            format!(
                r"{WORK_ZH}\s*\d*\s*的?(?:安排|时间表|大纲|须知|说明|日程|通知|范围|重点|要求|发布|布置|公布|结果|注意事项)+\s*($|[^\w\s:：])"
            ),
            " exam review $1",
        ),
        term(
            format!(r"(?:没有|无|不用交|不)\s*{WORK_ZH}(?:截止)?"),
            " no exam ",
        ),
        term(
            format!(r"(?:准备|备考|复习)\s*{WORK_ZH}(?:内容)?"),
            " prepare for exam ",
        ),
        term(r"已?取消", " cancelled "),
        // What is written or shown at the end of a term.
        term(
            format!(r"(?:期[中末]|结课)\s*(?:报告|论文|项目|专题|设计|作品){END_ZH}"),
            " submission $1",
        ),
        term(
            format!(r"期[中末]\s*(?:展示|汇报|答辩|演讲){END_ZH}"),
            " final presentation $1",
        ),
        // Work that is handed in: "交论文", "上交实验报告", "论文截止"; not "外交报告", "交通报告".
        term(
            r"(^|[^外社成公国邦绝杂性])交(?:[^通流易互响叉替换往际战谈错付界接涉代情融点,，;；。\s][^,，;；。\s]{0,5}?)?(?:论文|报告|稿|作业|项目)",
            "$1 submission ",
        ),
        term("截止|提交|缴交", " submission "),
        // The names themselves.
        term(
            format!(r"期中(?:考试|测[验试]|考)|期中{END_ZH}"),
            " midterm $1",
        ),
        term(
            format!(r"期末(?:考试|测[验试]|考)|期末{END_ZH}"),
            " final exam $1",
        ),
        term(
            r"(?:[随课]堂)?(?:小测[验试]?|测验|小考)|(?:[随课]堂|单元|章节)(?:测试|考)",
            " quiz ",
        ),
        term(r"测试\s*(\d)", " test $1"),
        term(r"考试|[补口笔月]考|[口笔]试", " exam "),
        term(r"作业", " homework "),
        // "复习和小测", "复习、Quiz 3".
        term(r"[和与及、]\s*([a-z]\w*)", " and $1"),
    ]
});

/// A title without Chinese has one of these, or nothing here is for it.
static ANY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"ex[aá]men|partiel|parcial|contr[oô]le|control (?:de lectura|n)|\bintra\b|exercice not|t[pd] not|evaluable|devoir|interro|[eé]preuve|[eé]valua[ct]i|remettre|rendre|remise|date\s+limite|fecha\s+l[ií]mite|klausur|pr(?:ü|ue)fung|abgabe|abgeben|f(?:ä|ae)llig|einreichung|einsendeschluss|haus(?:aufgabe|(?:ü|ue)bung)|testat|(?:vokabel|kurz|zwischen|abschluss)test|vokabelquiz|prueba|certamen|entrega|tarea|deberes|cuestionario|deadline|prelim|lab\s+practical|(?:hand|turn)[ -]in",
    )
});

/// Work of those languages once it is in English.
const WORK: &str = r"((?:(?:exam|midterm|quiz|test|homework|submission)s?\b\s*)+)";
/// What joins it to the word before it: "corrigé de l'examen", "Vorbereitung auf die Klausur".
const OF: &str = r"(?:(?:[dl]['’]|(?:du|des?|del|der|die|das|dem|den|zu[rm]?|f(?:ü|ue)r|auf|pour|para|[àa]|aux?|sur|sobre|les?|la|el|los|las|une?|una)\b)\s*){0,3}";
/// Where a word stands like a name: at the beginning, behind a dash or a course's code, or beside
/// something else: "DEMO101 Partiel", "Révision et contrôle".
const FIRST: &str = r"(^|[^\w\s]\s*|\d\w*\s+|\b(?:et|y|und)\s+)";
const ORAL: &str = r"(?:m(?:ü|ue)ndliche|schriftliche)[nr]?";
const PRUEFUNG: &str =
    r"(?:abschluss|modul|semesterend|teil|zwischen|nachhol|wiederholungs|probe)?pr(?:ü|ue)fung";

static OTHERS: LazyLock<Vec<Term>> = LazyLock::new(|| {
    // It says no more, or its part or its day.
    let last = format!(r"(\s*(?:$|[^\w\s]|{DAY}|{PART}))");
    vec![
        // French, German and Spanish. What the words are part of.
        term(r"\bexamen\s+clinique\s+objectif\b", "exam"),
        term(
            r"\b(?:examen\s+(?:cl[ií]ni(?:que|co)|f[ií]sico|de\s+(?:conscience|conciencia|la\s+vista))|(?:alt|beispiel|muster|(?:ü|ue)bungs)klausur(?:en)?|pr(?:ü|ue)fung(?:en)?\s+(?:der|des|von)|abgabe\s+von\s+(?:w(?:ä|ae)rme|energie|elektronen)|devoirs?\s+de\s+(?:m[eé]moire|r[eé]serve|vigilance)|droits?\s+et\s+devoirs?|derechos?\s+y\s+deberes|prueba\s+(?:de\s+(?:hip[oó]tesis|concepto|software|normalidad|bondad|independencia)|del\s+teorema|por|[tfz]\b)|entregas?\s+de\s+(?:l[oa]s\s+)?(?:notas|calificaciones|premios|diplomas|resultados)|(?:[eé]quilibr(?:e|io)|derivada|temps|tiempo|ordre|orden|correlaci[oó]n)\s+(?:partiel|parcial))\b",
            "topic",
        ),
        // The names themselves.
        term(
            r"\b(?:contr[oô]le\s+(?:final|terminal)|[eé]preuve\s+(?:finale|[eé]crite|orale)|[eé]valuation\s+(?:finale|sommative)|evaluaci[oó]n\s+(?:final|parcial)|prueba\s+(?:final|parcial|solemne))\b",
            "exam",
        ),
        term(
            format!(r"\b(?:ex[aá]menes|examens|\w*klausuren|{PRUEFUNG}en)\b"),
            "exams",
        ),
        // "Oral exams" are held in a class, "exams" can be its topic.
        term(
            r"\bexams\s+(?:finaux|finales|oraux|orales|[eé]crits|escritos|pratiques|pr[aá]cticos)\b",
            "oral exams",
        ),
        term(
            format!(
                r"\b(?:{ORAL}\s+)?(?:examen|\w*klausur|{PRUEFUNG}|(?:klausur|pr(?:ü|ue)fungs)termin)(\d*)\b"
            ),
            "exam$1",
        ),
        term(
            r"\b(?:[eé]preuve|certamen)\s*(?:n\s*[°ºo]\s*)?(\d{1,2}[a-z]?\b)",
            "exam $1",
        ),
        term(
            r"\b(?:(?:exam|premier|deuxi[eè]me|second|dernier|primer|segundo|tercer|[uú]ltimo)\s+(?:partiel|parcial)|exam\s+intra)\b",
            "midterm",
        ),
        term(
            r"\b(le|du|el|del|les|los)\s+(?:partiels?|parcial(?:es)?)\b",
            "$1 midterm",
        ),
        term(
            r"\b(?:partiel|parcial)\s*(?:n\s*[°ºo]\s*)?(\d{1,2}[a-z]?\b)",
            "midterm $1",
        ),
        term(
            format!(r"{FIRST}(?:partiels?|parcial(?:es)?)\b"),
            "${1}midterm",
        ),
        term(format!(r"{FIRST}intra(\s*(?:$|[:(]|\d))"), "${1}midterm$2"),
        term(
            r"\b(?:prueba\s+(?:corta|escrita)|interros?|interrogation\s+(?:[eé]crite|surprise)|vokabelquiz|control\s+de\s+lectura|(?:petit|mini)[ -]contr[oô]les?|contr[oô]les?\s+(?:not[eé]s?|d(?:e\s+|['’])(?:lecture|vocabulaire|grammaire|maths?|math[eé]matiques|physique|chimie|biologie|fran[cç]ais|anglais|compr[eé]hension)))\b",
            "quiz",
        ),
        term(
            r"\b(?:contr[oô]les?\s+(?:continu|de\s+connaissances)|devoirs?\s+(?:surveill[eé]s?|sur\s+table)|(?:tp|td|exercice)\s+not[eé]|(?:vokabel|kurz|zwischen|abschluss)tests?|prueba)(\d*)\b",
            "test$1",
        ),
        term(
            r"\b(?:contr[oô]le|évaluation|testat)\s*(?:n\s*[°ºo]\s*)?(\d{1,2}[a-z]?\b)",
            "test $1",
        ),
        term(r"\bcontr[oô]le\s+sur\b", "quiz on"),
        term(r"\bcontrol\s+n\s*[°º]\s*(\d)", "test $1"),
        term(
            format!(r"{FIRST}(?:contr[oô]le|testat){last}"),
            "${1}test$2",
        ),
        term(r"\bcuestionario\s*(\d{1,2}\b)", "quiz $1"),
        term(r"\brien\s+[àa]\s+rendre\b", "no homework"),
        term(
            r"\b(?:devoirs?\s+(?:maison|de)|hausaufgaben?|haus(?:ü|ue)bung(?:en)?|tarea|(?:pr[aá]ctica|actividad|ejercicio|trabajo)\s+evaluable)(\d*)\b",
            "homework$1",
        ),
        term(
            r"\b(?:devoirs?|tareas)\s*(?:n\s*[°ºo]\s*)?(\d{1,2}[a-z]?\b)",
            "homework $1",
        ),
        term(
            format!(r"{FIRST}(?:devoirs?|tareas|deberes){last}"),
            "${1}homework$2",
        ),
        term(
            r"\b(?:[àa]\s+(?:rendre|remettre)|rendre\s+l[ea]|remise\s+(?:du|des?)\s*(?:l['’])?(?:rapport|trava(?:il|ux)|essai|projet|tp|m[eé]moire)|(?:projekt|blatt|end)?abgabe(?:frist|termin|schluss)?|einsendeschluss|einreichung|f(?:ä|ae)llig|entrega(?:r|ble|s)?)\b",
            "submission",
        ),
        term(r"\babgeben(\s*(?:$|[^\w\s]))", "submission$1"),
        term(
            r"\b(?:date\s+limite|fecha\s+l[ií]mite)\s+(?:d['’]|(?:de|pour|para)\s+)(?:inscri|abandon|annul|retir|paiement|pago|matr[ií]cula)\w*",
            "topic",
        ),
        term(r"\b(?:date|fecha)\s+l[ií]mite\b", "submission"),
        // What is only about it.
        term(
            format!(
                r"\b(?:questions|infos?|informations|hinweise|fragen|tipps|preguntas|dudas|informaci[oó]n|conseils|consejos)\s+{OF}{WORK}"
            ),
            "questions about the $1",
        ),
        term(
            format!(
                r"\b(?:semaines?|p[eé]riodes?|sessions?|d[eé]but|fin|horaires?|calendrier|dates|modalit[eé]s|semanas?|per[ií]odos?|inicio|horarios?|calendario|fechas|beginn|ende|termine)\s+{OF}(?:exams?|midterms?)\b"
            ),
            "exam review",
        ),
        term(
            format!(
                r"\b(?:corrig[eé]s?|corrections?|r[eé]sultats?|pr[eé]parations?|pr[eé]parer|repaso|soluci(?:[oó]n|ones)|correcci[oó]n|revisi[oó]n|resultados|notas|preparaci[oó]n|preparar|gu[ií]a\s+de\s+estudio|wiederholung|ergebnisse|besprechung|vorbereitung|einsicht|l(?:ö|oe)sung(?:en)?)\s+{OF}{WORK}"
            ),
            "review of $1",
        ),
        term(
            r"\b(?:soluciones|resuelto|calificaciones|notas|l(?:ö|oe)sung(?:en)?|einsicht)\b",
            "solutions",
        ),
        term(format!(r"\b(?:avant|antes|vor)\s+{OF}"), "before "),
        term(format!(r"\b(?:apr[eè]s|despu[eé]s|nach)\s+{OF}"), "after "),
        term(
            format!(
                r"\b(?:pas\s+(?:de\s+|d['’])|aucune?\s+|sans\s+|keine?\s+|ohne\s+|no\s+hay\s+|sin\s+){WORK}"
            ),
            "no $1",
        ),
        // "Pas de devoir à rendre", "Fragestunde vor der Abgabe": no work of its own.
        term(
            r"\b(before|after|no|of)\s+(?:homework\s+)?submissions?\b",
            "$1 homework",
        ),
        term(
            r"\b(?:annul[eé]e?s?|cancelad[oa]s?|suspendid[oa]s?|abgesagt|entf(?:ä|ae)llt|f(?:ä|ae)llt\s+aus)\b",
            "cancelled",
        ),
        // English. With an exam in the same breath the title stays as it is, the exam is what it is
        // about: "Exam accommodations deadline", "Deadline to schedule final exams".
        term(
            r"\b((?:exams?|midterms?)\b[^,;.]*)\bdeadline",
            "${1}dead-line",
        ),
        term(
            r"\bdeadline([^,;.]*\b(?:exams?|midterms?)\b)",
            "dead-line$1",
        ),
        // Nothing is handed in, or it is a word of scheduling.
        term(
            r"\b(?:(?:add|drop|swap|audit|pass/fail|section\s+change|course\s+selection|enrol(?:l|ment|lment)?|registration|withdraw(?:al)?|wait-?list|fees?|payment|tuition|refund|housing)\s+deadline|deadline\s+(?:to|for)\s+(?:(?:late|course)\s+)?(?:add|drop|swap|switch|chang|audit|enrol|regist|withdraw|refund|pay|fees?\b|tuition)\w*|(?:no|before|after)\s+(?:the\s+)?(?:[\w#]+\s+){0,3}deadline|(?:a|meet(?:ing)?\s+the|earliest)\s+deadline|deadline[\s-]+(?:schedul\w+|management|day|driven))\b",
            "topic",
        ),
        term(r"\bdeadline\b", "submission"),
        term(
            r"\bhand[ -]in[ -]hand\b|\bno\s+(?:hand|turn)[ -]in\b",
            "topic",
        ),
        term(r"\b(?:hand|turn)[ -]in\b", "submit"),
        term(r"\blab\s+practical\b", "exam"),
        term(r"\blab\s+practicals\b", "lab exams"),
        // An exam in many places. "Prelim data" is short for preliminary.
        term(
            r"\bprelims?\s+(?:data|analys[ie]s|designs?|findings|research|reports?|drafts?|proposals?|elections?)\b",
            "topic",
        ),
        term(r"\bprelim(s?)\b", "midterm$1"),
        term("dead-line", "deadline"),
    ]
});

/// No title is longer. What comes behind is left as it is, so that a file can't keep the app busy.
const LONGEST: usize = 500;

/// `title` with the words above in English.
pub(super) fn in_english(title: &str) -> Cow<'_, str> {
    let end = title
        .char_indices()
        .nth(LONGEST)
        .map_or(title.len(), |(at, _)| at);
    let (start, rest) = title.split_at(end);
    // An "é" can be two characters, "e" and the accent.
    let mut text: String = start.nfc().collect();
    let chinese = text.chars().any(is_han);
    let others = ANY.is_match(&text);
    if !chinese && !others {
        return title.into();
    }
    if chinese {
        text = in_simplified(&text);
    }
    let terms = chinese.then_some(&*CHINESE).into_iter();
    for Term(words, english) in terms.chain(others.then_some(&*OTHERS)).flatten() {
        if let Cow::Owned(changed) = words.replace_all(&text, *english) {
            text = changed;
        }
    }
    text.push_str(rest);
    text.into()
}

/// In simplified characters, and with a space where Chinese meets letters or digits, which are one
/// word for a pattern: "復習和Quiz 3".
fn in_simplified(title: &str) -> String {
    static SIMPLIFIED: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
        let pairs = TRADITIONAL.split(' ').map(str::chars);
        pairs
            .filter_map(|mut pair| Some((pair.next()?, pair.next()?)))
            .collect()
    });
    let mut text = String::with_capacity(title.len());
    let mut last = ' ';
    for c in title.chars() {
        let meet = |a: char, b: char| a.is_ascii_alphanumeric() && is_han(b);
        if meet(last, c) || meet(c, last) {
            text.push(' ');
        }
        text.push(*SIMPLIFIED.get(&c).unwrap_or(&c));
        last = c;
    }
    text
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_read_in_english() {
        for (title, english) in [
            ("Corrigé de l'examen", "review of exam"),
            ("Contrôle de gestion", "Contrôle de gestion"),
            ("Vor der Klausur: Fragen", "before exam: Fragen"),
            ("No hay examen", "no exam"),
            ("第5课：小测", "第 5 课： quiz "),
            ("复习和Quiz 3", "复习 and Quiz 3"),
            ("作业系统", " topic "),
            ("第5課：小測", "第 5 课： quiz "),
            ("複習期末考試", " prepare for exam "),
            ("Essay 2 deadline", "Essay 2 submission"),
            ("Prelim 1 results", "midterm 1 results"),
            // With an exam in it, a deadline stays what it was.
            ("Exam 2 deadline", "Exam 2 deadline"),
        ] {
            assert_eq!(in_english(title), english, "{title}");
        }
    }

    #[test]
    fn a_title_without_a_word_of_these_is_left_alone() {
        for title in [
            "Midterm review",
            "Preparation for the final",
            "Séance 4",
            "",
        ] {
            assert!(matches!(in_english(title), Cow::Borrowed(same) if same == title));
        }
    }

    #[test]
    fn each_traditional_character_has_its_simplified_one() {
        for pair in TRADITIONAL.split(' ') {
            assert_eq!(pair.chars().count(), 2, "{pair}");
        }
    }

    /// Calendars of a Mac write "ô" as "o" and the accent.
    #[test]
    fn an_accent_can_be_a_character_of_its_own() {
        assert_eq!(in_english("Contro\u{302}le 2"), "test 2");
        assert_eq!(in_english("Pru\u{308}fung"), "exam");
    }

    #[test]
    fn only_the_beginning_of_a_very_long_title_is_read() {
        let filler = "第".repeat(LONGEST - 10);
        let read = in_english(&format!("{filler} 期中考试")).into_owned();
        assert!(read.ends_with(" midterm "), "{read}");
        let long = format!("Klausur {filler} Klausur {filler} Klausur Midterm");
        let read = in_english(&long);
        assert!(read.starts_with("exam ") && read.ends_with("Klausur Midterm"));
    }
}
