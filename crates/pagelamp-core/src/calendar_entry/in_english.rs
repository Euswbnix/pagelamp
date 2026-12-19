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
//! - What else they are part of comes first: "作业系统" is an operating system, "Audit et contrôle" a
//!   course.
//! - What is short for several things isn't read: "DS 1", "CC1".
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
const TRADITIONAL: &str = "專专 與与 業业 個个 舉举 習习 體体 內内 冊册 準准 製制 務务 單单 參参 發发 後后 週周 響响 圍围 國国 備备 復复 複复 學学 導导 總总 戰战 報报 換换 無无 時时 雜杂 標标 匯汇 彙汇 沒没 註注 測测 點点 療疗 筆笔 綱纲 結结 繪绘 絕绝 統统 績绩 編编 繳缴 節节 範范 補补 計计 講讲 論论 設设 評评 試试 說说 説说 課课 調调 談谈 費费 車车 軟软 輔辅 辯辩 選选 錯错 長长 間间 階阶 際际 隨随 項项 須须 題题 饋馈 驗验 佈布 劃划 畫划 環环 數数 據据 庫库 語语 價价 鑑鉴 鑒鉴 兩两 雙双 這这";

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
            r"作业(?:系统|调度|计划|管理|成本|车间|疗法|治疗|研究|排序|测定|环境|学(?:$|[^\p{Han}]))|[ぁ-ねは-ゖァ-ヺ].*作业|作业.*[ぁ-ねは-ゖァ-ヺ]|(?:流水|高空)作业|软[件体]测试|单元测试(?:方法|框架)|(?:心理|智力|人格|教育|测量[与和及])测验|测验(?:理论|编制|[与和及](?:评[量价鉴]|统计))|科举(?:考试)?(?:制度)?|小测[量度绘]|(?:事务|阶段)提交|[假长短定同]期[中末]|期[中末]考点|月考(?:[古勤察核]|研报名)",
            " topic ",
        ),
        // The end of a term, "本学期末", and the middle of a cycle, "细胞周期中". But "数学期末" is
        // the exam in maths, and "第8周期中考" the one in week 8.
        term(
            r"(^|[^\p{Han}]|[本上下这整每半长短新春夏秋冬季一二三四五六七八])学期[中末]($|[^考测试])",
            "$1 topic $2",
        ),
        term(
            r"(^|[^\d\s本上下这单双每一二三四五六七八九十])周期[中末]",
            "$1 topic ",
        ),
        // "DDL" is a deadline, but not in a title about databases, and "没有DDL" and "DDL前" aren't one.
        term(
            r"(?:没有?|无)\s*ddl(?-u:\b)|(?-u:\b)ddl\s*[之以]?前|((?:数据库|sql|dml|语句|语言).*(?-u:\b))ddl(?-u:\b)|(?-u:\b)ddl((?-u:\b).*(?:数据库|sql|dml|语句|语言))",
            "$1 topic $2",
        ),
        term(r"(?-u:\b)ddl(?-u:\b)", "截止"),
        term(
            r"(?:期[中末])?(?:报名|[选退加]?[选退][课选]|注册|停修|缴费)[^,，;；。]{0,6}截止",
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
        // Homework for the revision, not the revision of it.
        term("复习作业", " homework "),
        // What it covers: "期中考试 前五章". Not a time: "期末考试前一周", "考试前一节课".
        term(
            format!(
                r"({WORK_ZH}\s*\d*)\s*[前后](?:半(?:部|段|本|学期)|\s*(?:\d+|[一两二三四五六七八九十几]+)\s*个?(?:章|讲|单元|题|部分|节(?:$|[^课])))"
            ),
            "$1 covers ",
        ),
        // Only about it, whatever comes then: "考试前答疑", "期末复习周", "作业3讲解"; but "考试后天" is
        // in two days.
        term(
            format!(r"({WORK_ZH})\s*\d*[之以]?(?:前|后($|[^天]))"),
            " before $1 $2",
        ),
        term(
            format!(
                r"({WORK_ZH})\s*\d*\s*的?(?:(?:内容)?总?复习|讲解|讲评|答疑|成绩|(?:参考|标准)?答案|解析|解答|批改|辅导|准备|反馈|总结|查[分卷]|制度)"
            ),
            " $1 review ",
        ),
        term(
            format!(r"({WORK_ZH})[周月季]($|[^一二三四五六日天末])"),
            " $1 review $2",
        ),
        // The same where it says no more: "考试安排", but "考试时间 14:00" is the exam.
        term(
            format!(
                r"({WORK_ZH})\s*\d*\s*的?(?:安排|时间表|大纲|须知|说明|日程|通知|范围|重点|要求|发布|布置|公布|结果|注意事项)+\s*($|[^\w\s:：])"
            ),
            " $1 review $2",
        ),
        term(
            format!(r"(?:没有?|无|不用交|不)\s*({WORK_ZH})(?:截止)?"),
            " no $1 ",
        ),
        term(
            format!(r"(?:准备|备考|复习)\s*({WORK_ZH})(?:内容)?"),
            " prepare for $1 ",
        ),
        term(r"已?取消", " cancelled "),
        // What is written or shown at the end of a term.
        term(
            format!(r"(?:期[中末]|结课)\s*(?:报告|论文|项目|专题|设计|作品){END_ZH}"),
            " submission $1",
        ),
        // "没有期末论文", "准备期末论文".
        term(
            r"(?-u:\b)(no|prepare for)\s+submission(?-u:\b)",
            "$1 homework",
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
            r"(?:[随课]堂|单元|章节)?(?:小测[验试]?|测验|小考)|(?:[随课]堂|单元|章节)(?:测试|考)",
            " quiz ",
        ),
        term(r"测试\s*(\d)", " test $1"),
        term(r"考试|[补口笔月]考|[口笔]试", " exam "),
        term(r"作业", " homework "),
        // "复习和小测", "复习、Quiz 3".
        term(r"[和与及、]\s*([a-z]\w*)", " and $1"),
    ]
});

/// A title has one of these, or the words below aren't in it. (`(?-u:\b)` as above.)
static ANY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"ex[aá]men|partiel|parcial|contr[oô]le|control (?:de lectura|n)|(?-u:\b)intra(?-u:\b)|(?:exercice|(?-u:\b)t[pd])\s*(?:n\s*[°ºo]\s*)?\d*\s*not|evaluable|devoir|interro|[eé]preuve|[eé]valua[ct]i|remettre|rendre|remise|rendu|date\s+limite|fecha\s+l[ií]mite|klausur|pr(?:ü|ue)fung|abgabe|abgeben|einreich(?:en|ung)|f(?:ä|ae)llig|einsendeschluss|haus(?:aufgabe|(?:ü|ue)bung)|testat|(?:vokabel|kurz|zwischen|abschluss)test|vokabelquiz|prueba|certamen|entrega|tarea|deberes|cuestionario|annul[eé]|abgesagt|entf(?:ä|ae)llt|cancelad|corrig[eé]|r[eé]sultats|l(?:ö|oe)sung|(?:pas\s+de|aucun|keine?|no\s+hay|sin|(?:vor|nach)\s+dem)\s+(?:quiz|test|midterm)|deadline|(?-u:\b)ddl(?-u:\b)|prelim|lab\s+practical|(?:hand|turn)[ -]in",
    )
});

/// Work of those languages once it is in English.
const WORK: &str = r"((?:(?:exam|midterm|quiz|test|homework|submission)s?\b\s*)+)";
/// What joins it to the word before it: "corrigé de l'examen", "Vorbereitung auf die Klausur".
const OF: &str = r"(?:(?:[dl]['’]|(?:du|des?|del|der|die|das|dem|den|zu[rm]?|f(?:ü|ue)r|auf|pour|para|[àa]|aux?|sur|sobre|les?|la|el|los|las|une?|una)\b)\s*){0,3}";
/// Where a word stands like a name: at the beginning, behind a dash or a course's code, or beside
/// something else: "DEMO101 Partiel", "Révision et contrôle".
const FIRST: &str = r"(^|[^\w\s]\s*|\d\w*\s+|\b(?:et|y|und)\s+)";
/// Between "date limite" and what must be done: "pour s'inscrire", "de baja".
const TO: &str = r"(?:d['’]|(?:de|pour|para)\s+)(?:s['’])?";
/// What has a "DDL" in English.
const HANDED_IN: &str =
    r"(?:essay|paper|report|proposal|draft|project|thesis|presentation|(?:a|ps|p)\d+)";
const ORAL: &str = r"(?:m(?:ü|ue)ndliche|schriftliche)[nr]?";
const PRUEFUNG: &str = r"(?:abschluss|modul(?:abschluss|teil)?|semester(?:end|abschluss)?|sessions|lehrveranstaltungs|fach|gesamt|teil|zwischen|nach(?:hol)?|wiederholungs|probe|bachelor|master|diplom|staats|online|mathe(?:matik)?|physik|chemie|bio(?:logie)?|anatomie|statistik)?pr(?:ü|ue)fung";

static OTHERS: LazyLock<Vec<Term>> = LazyLock::new(|| {
    // It says no more, or its part or its day.
    let last = format!(r"(\s*(?:$|[^\w\s]|{DAY}|{PART}))");
    vec![
        // French, German and Spanish. What the words are part of.
        term(
            r"\bexamen\s+(?:clinique\s+objectif|cl[ií]nico\s+objetivo)\b",
            "exam",
        ),
        // "Prüfung der Voraussetzungen" is an examination of them, this is the exam.
        term(
            format!(
                r"\b(?:{ORAL}\s+pr(?:ü|ue)fung\b|pr(?:ü|ue)fung(\s+(?:von\s+\d|de[rs]\s+(?:moduls?|vorlesung|lv|vo|kurses|gruppe)\b)))"
            ),
            "exam$1",
        ),
        term(
            r"\b(?:comptes?[ -]rendus?|examen\s+(?:cl[ií]ni(?:que|co)|f[ií]sico|(?:neuro)?psychologique|(?:neuro)?psicol[oó]gico|neurologique|neurol[oó]gico|de\s+(?:conscience|conciencia|la\s+vista))|examens\s+(?:compl[eé]mentaires|paracliniques)|(?:alt|beispiel|muster|(?:ü|ue)bungs)klausur(?:en)?|pr(?:ü|ue)fung(?:en)?\s+(?:der|des|von)|abgabe\s+von\s+(?:w(?:ä|ae)rme|energie|elektronen)|devoirs?\s+de\s+(?:m[eé]moire|r[eé]serve|vigilance)|droits?\s+et\s+devoirs?|derechos?\s+y\s+deberes|prueba\s+(?:de\s+(?:hip[oó]tesis|concepto|software|normalidad|bondad|independencia)|del\s+teorema|por\s+(?:inducci[oó]n|contradicci[oó]n|reducci[oó]n|casos)|[tfz]\b)|entregas?\s+de\s+(?:l[oa]s\s+)?(?:notas|calificaciones|premios|diplomas|resultados|t[ií]tulos|actas)|(?:[eé]quilibr(?:e|io)|derivada|temps|tiempo|ordre|orden|correlaci[oó]n|pr[oó]tesis)\s+(?:partiel|parcial))\b",
            "topic",
        ),
        // Courses that are called so, every week. "Comptabilité - Contrôle" and "TD 5 et contrôle"
        // are tests.
        term(
            r"\b(?:(?:audit|comptabilit[eé]|finance|gestion|mesures?|automatique|instrumentation|r[eé]gulation|commande|qualit[eé]|pilotage|organisation|planification)\s+(?:et|&)\s+contr[oô]le|contr[oô]le(?:[\s/-]+commande|\s*,\s*audit)|(?:sistemas?|engenharia|teoria|syst[eè]mes?|th[eé]orie|interne)\s+(?:d[eu]\s+)?contr[oô]le|(?:[eé]quilibr(?:e|io)\s+g[eé]n[eé]ral|total(?:es)?|m[uú]ltiple)\s+(?:y|et)\s+(?:partiels?|parcial(?:es)?)|(?:teor[ií]a|carga|valoraci[oó]n|derecho|medios?)\s+(?:general\s+)?de\s+(?:la\s+)?prueba|prueba\s+(?:judicial|pericial|testimonial|documental|il[ií]cita|en\s+el\s+(?:proceso|derecho|juicio))|entrega\s+cont[ií]nua|zerst(?:ö|oe)rungsfreie\s+pr(?:ü|ue)fung|(?:rechnungslegung|revision|\w+kunde)\s+und\s+pr(?:ü|ue)fung|\w+(?:kunde|technik|stoffe)\s+und\s+-pr(?:ü|ue)fung|klausur(?:en)?-kurs)\b",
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
        // "Oral exams" are held in a class, "exams" can be its topic. Only where they stand like a
        // name: "Semaine des examens finaux" is about them.
        term(
            r"([^\w\s'’]\s*|\b(?:et|y)\s+)exams\s+(?:finaux|finales|oraux|orales|[eé]crits|escritos|pratiques|pr[aá]cticos)\b",
            "${1}oral exams",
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
            r"\b(?:(?:exam|premier|deuxi[eè]me|second|dernier|primer|segundo|tercer|[uú]ltimo|troisi[eè]me|cuarto|quinto|i{1,3}|iv)\s+(?:partiel|parcial)|exam\s+intra)\b",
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
        term(
            format!(
                r"{FIRST}intra(\s*(?:$|[:(,;.]|\d|#\d|{DAY})|\s+(?:[–-]\s|[a-z]{{2,5}}[ -]?\d{{2,4}}|[a-z]\d{{2,4}}|le\s+\d|(?:salle|local)\b))"
            ),
            "${1}midterm$2",
        ),
        term(
            r"\b(?:prueba\s+(?:corta|escrita)|interros?|interrogation\s+(?:[eé]crite|surprise)|vokabelquiz|control\s+de\s+lectura|(?:petit|mini)[ -]contr[oô]les?|contr[oô]les?\s+(?:not[eé]s?|surprise|en\s+classe|(?:d(?:e\s+|['’]))?(?:maths?|fran[cç]ais|anglais|espagnol|allemand|histoire|g[eé]ographie|svt|philo|[eé]conomie)|de\s+(?:lecture|vocabulaire|grammaire|math[eé]matiques|physique|chimie|biologie|compr[eé]hension)))\b",
            "quiz",
        ),
        term(
            r"\b(?:contr[oô]les?\s+(?:continu|de\s+connaissances)|devoirs?\s+(?:surveill[eé]s?|sur\s+table)|(?:tp|td|exercice)\s*(?:n\s*[°ºo]\s*)?\d*\s*not[eé]|(?:vokabel|kurz|zwischen|abschluss)tests?|prueba)(\d*)\b",
            "test$1",
        ),
        term(
            r"\b(?:contr[oô]le|évaluation|evaluaci[oó]n)\s*(?:n\s*[°ºo]\s*)?(\d{1,2}[a-z]?\b)",
            "test $1",
        ),
        // Always a test, whatever its subject: "Testat Anatomie". With a number for that.
        term(
            r"\b(?:an|ab|nach|pr(?:ä|ae)p|eingangs|abschluss)?testat\b",
            "test 1",
        ),
        term(r"\bcontr[oô]le\s+sur\b", "quiz on"),
        term(r"\bcontrol\s+n\s*[°º]\s*(\d)", "test $1"),
        term(format!(r"{FIRST}contr[oô]le{last}"), "${1}test$2"),
        term(r"\bcuestionario\s*(\d{1,2}\b)", "quiz $1"),
        term(r"\brien\s+[àa]\s+rendre\b", "no homework"),
        term(
            r"\b(?:devoirs?\s+(?:maison|de|(?:d['’])?(?:maths?|anglais|histoire|espagnol|allemand|[eé]conomie))|(?:deberes|tareas)\s+de\s+(?:ingl[eé]s|matem[aá]ticas|lengua|f[ií]sica|qu[ií]mica|historia)|hausaufgaben?|haus(?:ü|ue)bung(?:en)?|tarea|(?:pr[aá]ctica|actividad|ejercicio|trabajo)\s+evaluable)(\d*)\b",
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
            r"\b(?:[àa]\s+(?:rendre|remettre)|rendre\s+l[ea]|(?:remise|rendu)\s+(?:(?:du|des?)\s*(?:l['’])?)?(?:rapport|trava(?:il|ux)|essai|projet|tps?|m[eé]moire)|(?:projekt|blatt|end|zwischen|schluss|protokoll|hausarbeits|(?:ü|ue)bungs(?:blatt)?)?abgabe(?:frist|termin|schluss|datum)?|einsendeschluss|einreichung|f(?:ä|ae)llig|entrega(?:r|ble|s)?)(\d*)\b",
            "submission $1",
        ),
        term(
            r"\b(?:abgeben|einreichen)(\s*(?:$|[^\w\s])|\s+(?:bis|bei|im|in|per|an|auf|um|am)\b)",
            "submission$1",
        ),
        term(
            format!(
                r"\b(?:date\s+limite|fecha\s+l[ií]mite)\s+(?:{TO}(?:ajout|modif|chang|cambi)|(?:{TO})?(?:(?:d[eé]s|r[eé])?inscri|abandon|annul|anul|cancel|retir|retrait|baja|paiement|payer|pag(?:o|ar)|matr[ií]cula))\w*"
            ),
            "topic",
        ),
        term(r"\b(?:date|fecha)\s+l[ií]mite\b", "submission"),
        // Another sitting of it, not its review; but in a class by its number it is the review.
        term(
            r"\b((?:vorlesung|vl|(?:ü|ue)bung|tutorium)\s*\d+\s*[:(–-]\s*)wiederholung\b",
            "${1}review of",
        ),
        term(
            r"\bexam\s*[(–-]\s*wiederholung\b|\bwiederholung\s+(?:de[rs]\s+)?exam\b",
            "exam resit",
        ),
        // With an hour or a room it is the exam itself: "Info examen final : local B204".
        term(
            format!(
                r"\b(?:(?:infos?|informations|hinweise|informaci[oó]n|p[eé]riode|d[eé]but|horaire|per[ií]odo|inicio|horario)\s+{OF}|sessions?\s+d['’]\s*)(exam|midterm)\b(.*?(?:\d\s*h\b|\d{{1,2}}h\d\d|\d:\d\d|\b(?:salle|local|amphi|aula|raum)\b))"
            ),
            "$1$2",
        ),
        // What is only about it.
        term(
            format!(
                r"\b(?:questions|infos?|informations|hinweise|fragen|tipps|preguntas|dudas|informaci[oó]n|conseils|consejos)\s+{OF}{WORK}"
            ),
            "questions about the $1",
        ),
        term(
            format!(
                r"\b(?:semaines?|p[eé]riodes?|d[eé]but|fin|horaires?|calendrier|dates|modalit[eé]s|semanas?|per[ií]odos?|inicio|horarios?|calendario|fechas|termine)\s+{OF}(?:exams?|midterms?)\b"
            ),
            "exam review",
        ),
        // Here one exam is one: "Session Examen Maths", "Beginn der Klausur 10 Uhr".
        term(
            format!(r"\b(?:sessions?\s+(?:{OF}exams|d['’]\s*exam)|(?:beginn|ende)\s+{OF}exams)\b"),
            "exam review",
        ),
        // Not any "lernen", it is in the names of courses.
        term(
            format!(
                r"\bf(?:ü|ue)r\s+{OF}{WORK}lernen\b|{WORK}lernen\s*$|{WORK}-\s*(?:phase|woche|zeitraum|anmeldung|tutorium|training)\b"
            ),
            "$1$2$3 review",
        ),
        term(
            format!(
                r"\b(?:corrig[eé]s?|[eé]tudier|r[eé]viser|estudiar|lernen\s+f(?:ü|ue)r|tutor[ií]as?|consultas?|resoluci[oó]n|devoluci[oó]n|retour\s+sur|(?:tutorium|fragestunde|sprechstunde|crashkurs|lerngruppe)\s+zu[rm]?|corrections?|r[eé]sultats?|pr[eé]parations?|pr[eé]parer|repaso|soluci(?:[oó]n|ones)|correcci[oó]n|revisi[oó]n|resultados|notas|preparaci[oó]n|preparar|gu[ií]a\s+de\s+estudio|wiederholung|ergebnisse|besprechung|vorbereitung|einsicht|l(?:ö|oe)sung(?:en)?)\s+{OF}{WORK}"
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
        // "DDL" beside what is handed in. Alone it is a part of SQL.
        term(format!(r"\b({HANDED_IN})\s+ddl\b"), "$1 deadline"),
        term(format!(r"\bddl(\s*[:：]\s*{HANDED_IN}\b)"), "deadline$1"),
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
            r"\b(?:(?:add|drop|swap|audit|pass/fail|section\s+change|course\s+selection|enrol(?:l|ment|lment)?|registration|withdraw(?:al)?|wait-?list|fees?|payment|tuition|refund|housing)\s+deadline|deadline\s+(?:to|for)\s+(?:(?:late|course)\s+)?(?:add|drop|swap|switch|chang|audit|enrol|regist|withdraw|refund|pay|fees?\b|tuition)\w*|(?:no\s+(?:[^\W\d]\w*\s+(?:[\w#]+\s+){0,2})?|(?:before|after)\s+(?:the\s+)?(?:[\w#]+\s+){0,3})deadline|(?:(?-i:a)|meet(?:ing)?\s+the|earliest)\s+deadline|deadline[\s-]+(?:schedul\w+|management|day|driven))\b",
            "topic",
        ),
        term(r"\bdeadline\b", "submission"),
        term(
            r"\bhand[ -]in[ -]hand\b|\bno\s+(?:hand|turn)[ -]in\b|\b(?:(?:the|an?)\s+(?:\w+\s+)?(?:\w+(?:al|ic|ive|ist)|practice)\s+turn|(?:by|the|left|right|invisible)\s+hand|(?:u|beta)[ -]?turn)\s+in\s+([a-hj-z]|in)",
            "topic $1",
        ),
        term(r"\b(?:hand|turn)[ -]in\b", "submit"),
        term(r"\blab\s+practical\b", "exam"),
        term(r"\blab\s+practicals\b", "lab exams"),
        // An exam in many places. "Prelim data" is short for preliminary.
        term(
            r"\bprelims?\s+(?:data|analys[ie]s|designs?|findings|research|reports?|drafts?|proposals?|elections?|bibliograph\w+|outlines?|thesis|sketch(?:es)?|posters?|cad|questions|lab|notes|meetings?|topics?|ideas|essays?)\b",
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
    if chinese {
        text = with(&CHINESE, in_simplified(&text));
    }
    if ANY.is_match(&text) {
        text = with(&OTHERS, text);
    } else if !chinese {
        return title.into();
    }
    text.push_str(rest);
    text.into()
}

/// `text` with each of the terms replaced, in their order.
fn with(terms: &[Term], mut text: String) -> String {
    for Term(words, english) in terms {
        if let Cow::Owned(changed) = words.replace_all(&text, *english) {
            text = changed;
        }
    }
    text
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
            ("作业3讲解", "  homework  review "),
            ("没有小测", " no  quiz  "),
            ("作业系统", " topic "),
            ("第5課：小測", "第 5 课： quiz "),
            ("複習期末考試", " prepare for  final exam  "),
            ("Essay 2 deadline", "Essay 2 submission"),
            ("Prelim 1 results", "midterm 1 results"),
            ("The Linguistic Turn in History", "topic History"),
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
