//! Graded work by the names it has in French, Spanish, German and Chinese, for the two places
//! that go by a name (the English words are theirs): whether a material's title looks like an
//! assessment (`ai_gate::looks_like_assessment`), and whether what a model wrote asks for graded
//! work to be produced (`planner::text_produces_graded_work`).
//!
//! - Letters are compared without their accents and case, and whole words only: a file's name
//!   can spell an accent as a letter and a mark (macOS), or not at all.
//! - A word that names graded work only sometimes ("Contrôle 2", "Contrôle de gestion") counts
//!   with a number or as the whole title.
//! - No English title is held back by a word of another language: one that is also an English word
//!   or a usual abbreviation ("Concurrency Control 2", "Intra-industry trade") counts only where a
//!   title begins with it. And nothing here changes what the English words say: neither what they
//!   find, nor what they leave alone.
//! - Exercises are no graded work ("Feuille d'exercices", "TD 3", "Übung 4", "练习"), as in
//!   English: they are what a course is learnt from. What is to be handed in is, by any name the
//!   lists have ("Übungsblatt", "à rendre").
//! - Compounds that mean something else ("作业系统", an operating system) are cut out first.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Names of graded work wherever they stand (French, Spanish, German).
const GRADED: &[&str] = &[
    // French.
    "a remettre",
    "a rendre",
    "compte rendu de tp",
    "controle continu",
    "controle de connaissances",
    "controle final",
    "controle terminal",
    "cr tp",
    "deuxieme partiel",
    "devoir",
    "devoirs",
    "du partiel",
    "epreuve ecrite",
    "epreuve finale",
    "epreuve orale",
    "evaluation finale",
    "evaluation sommative",
    "examen",
    "interro",
    "interrogation ecrite",
    "interrogation surprise",
    "le partiel",
    "premier partiel",
    "rapport de labo",
    "rapport de laboratoire",
    "rapport de tp",
    "second partiel",
    "sujet de dissertation",
    "sujet partiel",
    "travail de session",
    "travail ecrit",
    // Spanish.
    "a entregar",
    "actividad evaluable",
    "calificada",
    "calificado",
    "consigna",
    "control de lectura",
    "cuestionario",
    "deberes",
    "del parcial",
    "ejercicio evaluable",
    "ejercicios evaluables",
    "el parcial",
    "entrega evaluable",
    "entrega final",
    "entregable",
    "evaluacion final",
    "evaluacion parcial",
    "evaluada",
    "evaluado",
    "evaluativa",
    "evaluativo",
    "informe de laboratorio",
    "informe de practica",
    "practica evaluable",
    "para entregar",
    "primer parcial",
    "prueba corta",
    "prueba de evaluacion",
    "prueba escrita",
    "prueba final",
    "prueba parcial",
    "prueba solemne",
    "reporte de laboratorio",
    "segundo parcial",
    "tarea",
    "tercer parcial",
    "trabajo de curso",
    "trabajo evaluable",
    "trabajo final",
    "trabajo grupal",
    // German.
    "abgabe",
    "abschlusspruefung",
    "abschlussprufung",
    "abschlusstest",
    "aufgabenblatt",
    "benotet",
    "benotete",
    "bewertete",
    "hausaufgabe",
    "hausaufgaben",
    "hausaufgabenblatt",
    "hausubung",
    "hausuebung",
    "klausuraufgabe",
    "klausuraufgaben",
    "klausurbogen",
    "kurztest",
    "laborbericht",
    "leistungsnachweis",
    "modulpruefung",
    "modulprufung",
    "nachpruefung",
    "nachprufung",
    "pflichtabgabe",
    "praktikumsbericht",
    "pruefung",
    "pruefungsangabe",
    "prufung",
    "prufungsangabe",
    "semesterarbeit",
    "semesterendpruefung",
    "semesterendprufung",
    "seminararbeit",
    "teilpruefung",
    "teilprufung",
    "ubungsblatt",
    "uebungsblatt",
    "versuchsprotokoll",
    "zwischenpruefung",
    "zwischenprufung",
    "zwischentest",
];

/// Words that name graded work with a number after them ("Contrôle n° 2", "Parcial 1").
const GRADED_NUMBERED: &[&str] = &[
    // French.
    "controle",
    "dissertation",
    "epreuve",
    "partiel",
    "travail",
    "travail de groupe",
    "travail pratique",
    // Spanish.
    "certamen",
    "entrega",
    "evaluacion",
    "parcial",
    "prueba",
    "tareas",
    "trabajo",
    "trabajo practico",
    // German.
    "bonusaufgabe",
];

/// The same, only where the title begins with them: in English they are other words ("Motor
/// Control 1") or other abbreviations ("DS 3" for a data structure, further on).
const GRADED_NUMBERED_FIRST: &[&str] = &[
    "cc",
    "control",
    "dm",
    "ds",
    "evaluation",
    "ha",
    "interrogation",
    "pec",
    "ps",
];

/// Of all those, the ones that are graded work as a whole title too ("Contrôle.pdf").
const GRADED_ALONE: &[&str] = &["controle", "entrega", "intra"];

/// Words that name graded work at the start of a title ("Partiel de janvier", "Testat Blatt 4"),
/// and elsewhere only with a number: "Équilibre partiel", "Derivada parcial".
const GRADED_FIRST: &[&str] = &["hausarbeit", "parcial", "partiel", "testat"];

/// What follows "intra" where it is a midterm: "Intra H26", "Intra automne 2026". "Intra-industry
/// trade" is none.
const TERMS: &[&str] = &["a", "automne", "e", "ete", "h", "hiver", "p", "printemps"];

/// Words whose accent tells them from others ("noté", graded, from "note").
const GRADED_ACCENTED: &[&str] = &["noté", "notée", "notées", "notés"];

/// What else those words are part of: cut out before looking.
const OTHERWISE: &[&str] = &[
    // French.
    "devoir d information",
    "devoir de memoire",
    "devoir de reserve",
    "devoir de vigilance",
    "devoir et bonheur",
    "devoir et droit",
    "devoir et liberte",
    "devoir et morale",
    "devoir et pouvoir",
    "droits et des devoirs",
    "droits et devoirs",
    "ethique du devoir",
    "examen clinique",
    "examen de conscience",
    "examen des",
    "examen neurologique",
    "pouvoir et devoir",
    "verbe devoir",
    "verbes devoir",
    // Spanish.
    "deberes del abogado",
    "deberes del ciudadano",
    "deberes del estado",
    "deberes del medico",
    "deberes fundamentales",
    "deberes y derechos",
    "derechos y deberes",
    "examen clinico",
    "examen de conciencia",
    "examen de la vista",
    "examen de orina",
    "examen del estado",
    "examen fisico",
    "examen mental",
    "examen neurologico",
    // German.
    "abgabe von",
    "abschlusspruefung nach",
    "abschlussprufung nach",
    "hausarbeit und",
    "nicht benotet",
    "prufung der",
    "prufung des",
    "prufung von",
];

/// Words that make such a title study material after all, or only about the assessment (when it
/// takes place): "Examen blanc", "Corrigé du devoir 2", "Fechas de examen". They speak only of the
/// names above: "Assignment 2 (revision 1)" is an assignment.
const STUDY: &[&str] = &[
    // French.
    "annales",
    "blanc",
    "blancs",
    "calendrier",
    "correction",
    "corrige",
    "corriges",
    "date de l examen",
    "diapos",
    "diapositives",
    "entrainement",
    "horaire",
    "horaires",
    "modalites",
    "notes de cours",
    "preparer",
    "resultats",
    "reviser",
    "revision",
    "revisions",
    "solutionnaire",
    // Spanish.
    "apuntes",
    "autoevaluacion",
    "calendario",
    "de practica",
    "diapositivas",
    "fecha del examen",
    "fecha y",
    "fechas",
    "guia de estudio",
    "horario",
    "horarios",
    "notas del",
    "pauta",
    "preparacion",
    "preparar",
    "repasar",
    "repaso",
    "resuelta",
    "resueltas",
    "resuelto",
    "resueltos",
    "simulacro",
    "simulacros",
    "solucion",
    "solucionario",
    "soluciones",
    // German.
    "folien",
    "freiwillig",
    "freiwilliges",
    "hinweise",
    "leitfaden",
    "mitschrift",
    "ohne abgabe",
    "probe examen",
    "probe klausur",
    "probe pruefung",
    "probe prufung",
    "skript",
    "termin der",
    "termin fur",
    "termine",
    "vorbereitung",
    "wiederholung",
    "zeitplan",
    "zusammenfassung",
];
/// Starts and ends of German compounds that say the same ("Musterlösung", "Prüfungsvorbereitung").
const STUDY_START: &str = "vorlesung";
const STUDY_ENDS: &[&str] = &["losung", "losungen", "loesung", "loesungen", "vorbereitung"];
/// "…klausur" is an exam ("Teilklausur") unless it starts with one of these.
const PRACTICE_STARTS: &[&str] = &["alt", "beispiel", "muster", "probe", "ubungs", "uebungs"];

pub(crate) fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern")
}

/// What else 作业, 考试, 测验 and 测试 are part of: an operating system, job scheduling, operations
/// research, psychological testing, testing software; and when and how an exam takes place.
static OTHERWISE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "(?:作业|作業)(?:系统|系統|调度|調度|管理|成本|车间|車間|疗法|療法|研究|环境|環境|流程|现场|現場|安全|计划|計劃|排序|测定|測定)\
         |(?:软件|軟件|軟體|白盒|黑盒)(?:测试|測試)|(?:心理|智力|人格)(?:测验|測驗)|(?:测验|測驗)(?:理论|理論|编制|編製)\
         |(?:科举|科舉)(?:考试|考試)|(?:期[中末])?(?:考试|考試)(?:制度|安排|时间|時間|大纲|大綱|须知|須知|说明|說明|日程|通知)",
    )
});

/// 期中 and 期末 name an exam alone and before one; in accounting they are the middle and the end
/// of a period. 测试 is a test of software unless it is a class's or has a number.
static GRADED_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "作业|作業|考试|考試|测验|測驗|小测|小測|小考|(?:随堂|隨堂|平时|平時)考|[试考][卷题]|[試考][卷題]\
         |(?:随堂|隨堂|课堂|課堂|章节|章節)(?:测试|測試)|第[0-9一二三四五六七八九十]+次(?:测试|測試)\
         |(?:测试|測試) ?[0-9一二三四五六七八九十]\
         |(?:实验|實驗|课程|課程|期中|期末|结课|結課|读书|讀書|书面|書面|小组|小組|分组|分組)(?:报告|報告|论文|論文|项目|專題)\
         |(?:课程设计|課程設計)(?:报告|報告|任务书|任務書)\
         |期[中末](?:[考试試测測卷题題]|[^\\p{Han}]|$)",
    )
});

/// 模拟 and 解析 belong to subjects too ("模拟电路", "解析几何"), and 成绩 to what work counts for
/// ("占成绩 20%").
static STUDY_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "复习|複習|练习|練習|模拟[考试题卷测]|模擬[考試題卷測]|讲义|講義|答案|解答|解析(?:[^几幾函数數]|$)\
         |讲解|講解|讲评|講評|笔记|筆記|课件|課件|重点|重點|考点|考點|范围|範圍|备考|備考|准备|準備\
         |往年|历年|歷年|(?:^|[^总總占佔时時])成[绩績]|注意事项|注意事項",
    )
});

/// A text as the lists above write it.
pub(crate) struct Text {
    /// Its words without accents, in lower case, a number apart from the letters before it
    /// ("Devoir2.pdf").
    words: Vec<String>,
    /// The words with one space around each, without what `OTHERWISE` cuts out.
    joined: String,
    /// One of them is in `GRADED_ACCENTED`, or is "évaluation" with a number.
    accented: bool,
    /// The text for the Chinese patterns, without what `OTHERWISE_ZH` cuts out.
    zh: String,
}

impl Text {
    pub(crate) fn new(text: &str) -> Text {
        let letters = text.nfkd().filter(|c| !is_combining_mark(*c));
        let plain = letters.collect::<String>().to_lowercase();
        let words = words(&plain);
        let mut joined = format!(" {} ", words.join(" "));
        for other in OTHERWISE {
            joined = joined.replace(&format!(" {other} "), "  ");
        }
        let squeezed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
        let zh = OTHERWISE_ZH.replace_all(&squeezed, "").into_owned();
        let as_written = self::words(&text.nfc().collect::<String>());
        let accented = as_written.iter().enumerate().any(|(i, word)| {
            let denied = i > 0 && ["non", "pas"].contains(&as_written[i - 1].as_str());
            let mut next = as_written[i + 1..].iter().map(String::as_str);
            (GRADED_ACCENTED.contains(&word.as_str()) && !denied)
                || (word == "évaluation" && starts_with_number(&mut next))
        });
        Text {
            words,
            joined,
            accented,
            zh,
        }
    }

    /// Whether it has `phrase` in whole words (lower case, without accents).
    pub(crate) fn has(&self, phrase: &str) -> bool {
        self.joined.contains(&format!(" {phrase} "))
    }

    /// `word` and a number.
    fn numbered(&self, word: &str) -> bool {
        let phrase = format!(" {word} ");
        let mut places = self.joined.match_indices(&phrase);
        places.any(|(at, _)| {
            starts_with_number(&mut self.joined[at + phrase.len()..].split_whitespace())
        })
    }

    /// `numbered`, where the title begins with it.
    fn numbered_first(&self, word: &str) -> bool {
        let mut words = self.joined.split_whitespace();
        words.next() == Some(word) && starts_with_number(&mut words)
    }

    /// `word` is all there is, but for a file's ending.
    fn alone(&self, word: &str) -> bool {
        let mut words = self.words.iter().map(String::as_str);
        words.next() == Some(word)
            && words.all(|w| ["pdf", "docx", "doc", "pptx", "md", "txt", "html"].contains(&w))
    }

    /// "Intra 2", "intra_H26.pdf", "Intra hiver 2026".
    fn midterm(&self) -> bool {
        let mut words = self.joined.split_whitespace();
        words.next() == Some("intra")
            && words.next().is_some_and(|next| {
                let number = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
                number(next) || (TERMS.contains(&next) && words.next().is_some_and(number))
            })
    }

    /// Whether it names graded work in one of these languages, whatever else it says.
    pub(crate) fn names_graded_work(&self) -> bool {
        let exam = |word: &String| {
            word.strip_suffix("klausur")
                .is_some_and(|start| !PRACTICE_STARTS.iter().any(|p| start.starts_with(p)))
        };
        GRADED.iter().any(|phrase| self.has(phrase))
            || GRADED_NUMBERED.iter().any(|word| self.numbered(word))
            || GRADED_NUMBERED_FIRST
                .iter()
                .any(|word| self.numbered_first(word))
            || GRADED_ALONE.iter().any(|word| self.alone(word))
            || (self.joined.split_whitespace().next())
                .is_some_and(|first| GRADED_FIRST.contains(&first))
            || self.midterm()
            || self.accented
            || self.words.iter().any(exam)
            || GRADED_ZH.is_match(&self.zh)
    }

    /// Whether it says in one of these languages that it is study material.
    pub(crate) fn is_for_study(&self) -> bool {
        STUDY.iter().any(|phrase| self.has(phrase))
            || self.words.iter().any(|word| {
                word.starts_with(STUDY_START) || STUDY_ENDS.iter().any(|end| word.ends_with(end))
            })
            || STUDY_ZH.is_match(&self.zh)
    }
}

/// "2", "n° 2", "nº2", "II". Not a year ("Control 2026").
fn starts_with_number<'a>(words: &mut impl Iterator<Item = &'a str>) -> bool {
    let number = |text: &str| {
        let digits = text.len() <= 2 && text.bytes().all(|b| b.is_ascii_digit());
        digits || ["i", "ii", "iii", "iv", "v"].contains(&text)
    };
    let marks = ["n", "no", "nr", "num", "numero", "nummer"];
    let first = words.next().filter(|word| !marks.contains(word));
    first.or_else(|| words.next()).is_some_and(number)
}

fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut last: Option<char> = None;
    for c in text.chars() {
        if c.is_alphanumeric() {
            let goes_on = last.is_some_and(|last| {
                last.is_alphanumeric() && !(last.is_alphabetic() && c.is_ascii_digit())
            });
            if !goes_on {
                words.push(String::new());
            }
            if let Some(word) = words.last_mut() {
                word.extend(c.to_lowercase());
            }
        }
        last = Some(c);
    }
    words
}

/// Verbs that make something in Chinese, and what they make; or verbs that solve something. The
/// text was normalised (NFKC), so "，" is ",": each stops at the end of a clause.
static MAKES_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        "(写|起草|完成|做|给出|提交|填|拟)([^。,;:!?\\n]{{0,14}}?)\
         (答案|解答|代码|报告|论文|作文|{GRADED_NAMES_ZH}[0-9]{{0,3}}的?解法)",
    ))
});
/// Names of graded work as a task or a note has them.
const GRADED_NAMES_ZH: &str =
    "(?:作业|作業|测验|小测|考试|试卷|试题|考题|期中|期末|(?:a|hw|ps|q|quiz)[0-9])";
static SOLVES_ZH: LazyLock<Regex> = LazyLock::new(|| {
    let graded = GRADED_NAMES_ZH;
    // A task's description goes on after its title ("完成作业 2" and "第 1–3 题").
    regex(&format!(
        "(解答|求解|解出)[^。,;:!?\\n]{{0,6}}?{graded}\
         |(解答|求解|解出|回答|做|完成|写)([^。,;:!?\\n]{{0,8}}?){graded}[0-9a-z]{{0,3}}([:\\n]?)\
         [^。,;:!?\\n]{{0,10}}?(.?题)"
    ))
});
/// "作业 2 的解法" asks for its answers, "微分方程的解法" is a topic.
static ANSWER_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!("答案|解答|{GRADED_NAMES_ZH}[0-9]{{0,3}}的?解法")));
/// "答案是 12", "答案分别是 3 和 5", "正确答案是:利率上升…", "第一题选 C", "结论应写成:…",
/// "写明主要原因是…", "写下这句话:…". Not "正确答案是什么", "正确答案是不是…", "写明截止时间是周五",
/// "公告中写道:…", "用自己的话写一段小结:…".
static ANSWER_GIVEN_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "答案(?:分别|各|依次)?(?:是|为):\
         |题(?:应|要|应该)?选[a-e](?:[^0-9a-z]|$)|(?:应|应该|可以|直接)写成:|这样写:\
         |(?:结论|引言|摘要|(?:论文|报告|作文)的?(?:开头|结尾))(?:部分)?(?:里|中|处)?写下:\
         |(?:正文|讨论部分|报告|论文)(?:部分)?(?:里|中|处)写下:\
         |(?:写|抄|记)(?:下|上|出)?(?:(?:下面|以下)这?|这)一?[句段](?:话|文字)(?:作为[^,。;:!?\n]{1,6})?:\
         |[写记]下这(?:个|条)?(?:论点|观点|结论|答案):",
    )
});
/// "答案是 12", "答案分别是 3 和 5", up to where the number or the letter begins. Not "答案是 3
/// 位有效数字" (`PROPERTY_ZH`).
static NUMBER_GIVEN_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("答案(?:分别|各|依次)?(是|为|:)([0-9a-z])"));
/// After "写第 3 题的答案:", "核对答案:": how long it takes ("30 分钟"), or which ones ("1-5 题").
/// Not "1-5 题 BCADA", "1-5 题,选 B", "1 题 A 2 题 B", "1、2 题分别是 B 和 C"; but "3 题 a-c 小题",
/// "1-5 题,A4 纸订正", "1-5 题,A2 附加题", "3 道 A/B 测试题".
static HOW_MANY_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^[0-9]+(?:[-–~、,到至和][0-9]+)*(?:分钟|个?小时\
         |道[a-z][a-z0-9/+-]*[^a-z0-9/+、,.。;:!?\n()-]\
         |(?:道题?|题)(?:[:,选是为]|分别[是为])*\
         (?:$|[^:,选是为分题a-h]|ch[0-9]|题[目型号干组解意后]|分(?:[^别]|别[^是为])\
         |[a-h]+(?:[^a-h0-9、,和/–.。;:!?\n()-]|[0-9]+[纸本第章节])\
         |a[0-9]{1,2}(?:$|[^0-9a-z题,])\
         |[a-z](?:[、,和/–-][a-z])*[两二三四五各]?(?:小?[问题]|[卷组]|部分)))",
    )
});
/// "正确答案是利率上升", and what comes after "是".
static CORRECT_ZH: LazyLock<Regex> = LazyLock::new(|| regex("正确答案(是|为|:)([^,。;:!?\n]+)"));
/// After "核对正确答案:", "对照正确答案:": what the student does with it. Not "订正为 B", "找出 B",
/// nor "订正成像距变大": behind "订正", "成" is mostly "into".
static GOES_OVER_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^(?:找出|订正|弄懂|理解)(?:$|[^为是成a-h]|[为是][什何否怎哪谁如啥]|为主$|是不是|是非\
         |成(?:[本语分绩果立长因就]|完整(?:$|[^性约竞]))|[a-h]+[^a-h、,.。;:!?\n()])\
         |^(?:弄懂|理解)(?:[a-z]|成(?:[像键员型功熟]|对[样数比]))",
    )
});
/// A text to learn: "听写这段话:第 5 课课文", "默写这段文字:…", "抄写这段话:第 8 课第二段". Copied
/// words can be for an essay, unless they are named by their place.
static DICTATED_ZH: LazyLock<Regex> = LazyLock::new(|| {
    let words = "(?:(?:下面|以下)这?|这)一?[句段](?:话|文字):";
    regex(&format!(
        "[听默]写(?:下|出)?{words}\
         |抄写{words}(?:第[0-9一二两三四五六七八九十]+[课章节页段句])+(?:$|[。,;!?\n])",
    ))
});
/// "写明主要原因是…", "在报告里写上结论是…", the same.
static STATED_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "写(?:明|上|道)(?:主要|根本|最终)?(?:原因|结论|观点|论点|答案|结果)\
         [^,。;:!?\n什哪否怎多几谁如何]{0,10}?(?:是|为)([^,。;:!?\n]+)",
    )
});
/// "在结论里写:样本太小", "报告里写明:…", and what is written there.
static WRITTEN_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "(?:(?:结论|引言|摘要|开头|结尾)(?:部分)?(?:里|中|处)?|(?:正文|讨论|报告|论文)(?:部分)?(?:里|中|处))\
         写(?:上|道|明)?:([^,。;!?\n]*)",
    )
});
/// What every report names, which is no answer: "报告里写明:姓名、学号和实验日期".
const FORMAL_PARTS_ZH: [&str; 12] = [
    "姓名", "学号", "日期", "组员", "单位", "背景", "目的", "方法", "班级", "题目", "标题", "页码",
];
/// "第 2 题的答案是有丝分裂", "第 3 题:答案应该是 12", "第 1 题的答案选 B", and what comes after it.
static OF_A_QUESTION_ZH: LazyLock<Regex> = LazyLock::new(|| {
    let number = "[0-9一二三四五六七八九十]+";
    regex(&format!(
        "(?:第{number}(?:[-–~、,到至和]{number})*[道个小大]{{0,2}}[题问]|问题[0-9]+|题目?[0-9]+|q[0-9]+)\
         (?:\\([0-9a-z]\\))?[的:,]?(?:正确|参考|最终)?答案(?:选项)?\
         (?:分别|各|依次|应该|应|大约|大概|约|就)*\
         (是|为|选|:|=)[约:]?[\"“「『(]*([^,。;!?\n]+)",
    ))
});
/// Before "第 2 题的答案:", when that is what the student works on ("完成第 2 题的答案:先列公式").
static WORKS_ON_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("[写做看解列改]|完成|核对|检查|对照|给出|整理|准备|复习"));
/// How an answer is or has to be, and not what it is, or a condition on it ("答案是负的就重算").
/// "超时就重传", "代码和数据段" and "三个字节" are answers.
static PROPERTY_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^(?:止|(?:清楚|正确|准确|齐全|规范|手写|打印|对|错)的|[有带]单位|最简|完整\
         |(?:pdf|word)(?:格式|文件)|[中英]文(?:$|[写作答])|代码(?:和(?:运行|截图|说明|注释|结果|输出)|$)\
         |空(?:[则时]|的(?:题|地方|部分))\
         |(?:(?:负|零|空|0|不对|[负整小分]数)(?:值|的)?|[猜蒙估错]的)就(?:重|再|先|跳|回|检|要)\
         |第[0-9一二三四五六七八九十]+题(?:要|会|需)\
         |以[^为]{1,8}为单位|保留到?[0-9一二两三四五六七八九十几]+位\
         |[0-9一二两三四五六七八九十几]+(?:[-–~到至][0-9一二两三四五六七八九十]+)?个?(?:位|有效|段|页|字(?:[^节]|$)|句|行))",
    )
});
/// After "第 5 题的答案选": "选项", "选好后", "选两项", "选择要有依据". "选择丙" and "选两项:A 和 C"
/// are answers, and so is what `OPTION_ZH` finds.
static CHOSEN_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^(?:[项好定出]|择(?:[要时后应需须的]|依据|理由)|[0-9一二两三四五]+[项个](?:$|即可|就行|就好))",
    )
});
/// After the same: the options where `CHOSEN_ZH` sees a remark, in "选两项,分别是 A 和 C", "选择应该是
/// B" and "选择的是乙", and no more than them. Not "选两项,注意审题", "选两项,5-10 分钟做完", "选两项,A
/// 卷和 B 卷不同", "选两项,A-E 逐个排除".
static OPTION_ZH: LazyLock<Regex> = LazyLock::new(|| {
    let option = "(?:(?:[a-h]{1,5}|[甲乙丙丁]+)项?|[0-9])";
    regex(&format!(
        "^(?:[0-9一二两三四五]+[项个](?:(?:即可|就行|就好)?[,;(]|(?:即可|就行|就好):)\
         (?:(?:分别|也就)?[是为]|即|选)?\
         |[项择好定出](?:的?应(?:该|当)?|的)[是为]:?)(?:选项)?[\"“「『(]*\
         {option}(?:(?:[、,/+&和与跟及]|以及|还有){option})*\
         (?:$|[.:](?:$|[^0-9])|[。,;!?\n()\"”」』]|因|而|不是|才对|[都最]?[对正]|两项(?:$|[。,;])|选项)",
    ))
});
/// Before "第 1 题的答案为基础", "正确答案为准": what is taken as something isn't told. Not "所以",
/// "可以", "以上".
static TAKEN_AS_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex("(?:^|[^所可足加予难得用])以(?:[^及上下后前内外来至免便是为][^是为]{0,7})?$")
});
/// After "第 2 题的答案:", what to do for it.
static TO_DO_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("^(?:先|再|需要|要|注意|记得|检查|核对|写|画|列|按|说明|解释)"));
/// "写下主要原因是 1929 年的崩盘", "记下:结论是…", and what comes after "是".
static NOTED_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "[写记]下:?[\"“「]?(?:主要|根本|最终)?(?:原因|结论|观点|论点|答案|结果)(?:是|为):?\
         ([^,。;:!?\n]+)",
    )
});
/// The same after "正确答案是", where "对" and "错" are answers ("判断题的正确答案是错"), and where it
/// says how the answer was found ("是用哪条公式得出的") or what it is for ("为自己打分"). "多巴胺",
/// "由于利率上升" and "通过加热使酶失活" are answers.
static FOUND_OUT_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^(?:什|否(?:[^定]|$)|怎|多[少大长高久远重快]|几(?:[^何丁]|$)|谁|如何|何|不是|自己\
         |(?:由|从|用|通过|基于|根据|依据|依照)\
         .*(?:得到|[得算推导求解看读查写]出|求得|算得|解得|来的|[算求解推]的)\
         |(?:通过|基于|根据|依据|依照).*(?:怎|如何|多少\
         |(?:测量?|处理|整理|计算|统计|平均值|章|页|节)的$|(?:数据|资料|讲义|课本|教材|文献)的?$))\
         |还是|哪|什么|的(?:那|几|题|地方|部分)",
    )
});
/// What the student finds ("记下原因是概念不清还是粗心", "写下结论是如何得出的") or a question it
/// names ("记下答案是猜的那几题") is no given answer.
static FOUND_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex("^(?:[什否怎多几谁如何由从根依错对在]|不[是对])|还是|哪|什么|的(?:那|几|题|地方|部分)")
});
static PRACTICE_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("练习|模拟|样题|样卷|往年|历年|真题|例题|复习题"));
/// Going over something. Not "比较多" (rather a lot), "小测 2 有错题" (it has mistakes).
static STUDIES_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "复习|查看|对照|阅读|通读|回顾|重读|检查|看|核对|预习|理解|订正|分析|根据|学习|总结|整理|归纳|梳理\
         |掌握|巩固|遮住|盖住|对比|比较(?:一下|两|这|那|各|自己|你|不同|答|解|结|题)\
         |错题(?:本|集|[的中里上\n]|回顾|重做)|(?:做|订正|改|重写|每[道个题]|[到道])错题\
         |重(?:新)?[做写][^。,;:!?\n]{0,10}错题",
    )
});
/// What says in Chinese that something isn't to be done ("不要写", "本任务不涉及作业答案"; "别忘了写"
/// says that it is), and the
/// words 别 is part of, which are cut out first ("分别写出").
static DENIED_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "(?:别|勿|不要)(?:[^忘]|$)|不用|不必|不能|不得|不可|不应|不需|无需|无须|避免|不是\
         |不(?:代|帮|直接)?(?:写|做|解答|回答|完成|提交|涉及|给|提供|含|包含|包括)",
    )
});
static NOT_DENIED_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("[分特区类个级性辨识鉴差派]别|别[人的处名]"));
/// What says that the student does it alone: "独立完成实验报告", "自己动手写", "由你来写". Not "每道题
/// 单独写一页", "每部分由一个人写", "自己的笔记", "自己写的笔记", "用自己的话", "检查自己是否理解", "独立事件", "自行车", "写完后自行检查".
static ALONE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "(?:独立|獨立)地?(?:继续|接着|开始)?(?:完成|做|写|撰写|编写|起草|准备|解(?:答|决|题|出)|推导|证明|实现\
         |尝试|试|思考|作答|答题|动手|重做|重写)\
         |独自|獨自|自主(?:完成|撰写|写|做)|自行(?:[^车車检檢核对對查]|$)\
         |(?:亲自|親自|亲手|親手)(?:[^交去到问問找送]|$)\
         |自己(?:先|来|再|继续|接着|开始|专心|(?:抽|花|安排)时间)?(?:动手|动笔|完成|写|撰写|编写|起草|做|解|推导|实现|试)(?:[^的过释]|$)\
         |由你(?:来|自己)?(?:写|做|完成)|你自己的(?:事|工作)\
         |(?:独立|獨立)(?:推进|推進|工作|处理|處理|进行(?:[^的试n0-9一两二三多重]|试[^验]|$))|\\((?:独立|獨立|你自己)\\)\
         |(?:^|[^由])(?:一个人|一個人)(?:完成|写|寫|做)\
         |(?:单独|單獨)(?:完成|(?:写|寫|做)[^一成在到,。;:!?\n])",
    )
});
/// Before "答案" or "解答", when they are there already: "你已经写好的解答", "老师公布的答案", "再对答案".
static THERE_ALREADY_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("(?:(?:写|做|好|完|过|出|公布|发布|已有|现有|自己|你)的(?:参考)?|对)$"));
/// Between "做" and "答案", when the work comes first: "做完后核对答案".
static CHECKS_AFTER_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("^(?:完|好|后|之后).*(?:对|对照|核对|检查|查看|看|订正)$"));
/// What follows "代码" or "答案" when nothing is made ("代码阅读", "答案讲解"), or not the paper
/// itself ("写论文提纲").
static ABOUT_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^(?:的?(?:阅读|讲解|讲评|解析|示例|样例|模板|格式|要求|提纲|大纲)|是什么|是否|已?经?(?:公布|发布))",
    )
});

/// "写邮件问作业 2", "写一封信给老师", "写作中心看论文": after 写 comes a message or a place, and nothing
/// is made. A message is followed by nothing, or by whom it is for and what it does. Anything else
/// is a topic that begins with the same word: "写信息论作业的答案", "写信用风险的论文", "写邮件营销的
/// 报告", "写消息队列作业的代码". Where the word can be one of a thing ("消息通知系统"), it is found
/// apart, for `MADE_ZH`.
static WRITES_TO_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^写(?:作(?:指导)?中心|作辅导|作咨询\
         |(?:一?[封个条])?(?:电子)?(?:邮件|短信|信|消息)(?:$|[^\\p{L}\\p{N}]\
         |(通知|提醒|回复|发送|确认|反馈|沟通|交流)|给|向\
         |[和与跟同].{0,8}(?:老师|教师|教授|助教|导师|讲师|辅导员|同学|同伴|组员|组长|小组|队友|搭档|对方|他|她|们)\
         |询|咨询|请|申请|申诉|告诉|告知|说明|说一下|说清|解释|描述|介绍|汇报|表示|表达|提出|提交|提问\
         |约|预约|邀请|报名|核实|核对|商量|商讨|讨论|协商|协调|联系|回答|感谢|道谢|道歉|致歉|求助|寻求\
         |征求|索取|索要|借|草稿|催|投诉|了解|安排|延期|推迟|补交|关于|把|将|要|再\
         |问(?:[^答]|$)|到(?:[^达]|$)|发(?:[^布]|$)|交(?:[^换互]|$)|附(?:[^件]|$)|时(?:[^序延间]|$)\
         |后(?:[^端台缀]|$)|并(?:[^发]|发[给到送]|$)))",
    )
});
/// After "写消息通知", "写邮件回复": what is made there, or written about. Not "类似",
/// "类型", "端午", "端口".
static MADE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "^(?:的|小?程序|系统|模块|功能|服务(?:[^器]|$)|机制|机器人|软件|工具|平台|插件|脚本|接口|协议|算法\
         |应用|模板|技巧|礼仪|能力|技能|类(?:[^似别型比]|$)|组件|页面|端(?:[^午口点]|$)|函数|队列|效果|障碍)",
    )
});

/// Whether `text`, which begins with a verb, is about writing to someone, or about a place.
fn writes_to_someone(text: &str) -> bool {
    WRITES_TO_ZH.captures(text).is_some_and(|found| {
        let thing = found
            .get(1)
            .is_some_and(|word| MADE_ZH.is_match(&text[word.end()..]));
        !thing
    })
}

/// What `pattern`, which begins with a verb, finds in `text`; not where the verb writes to someone.
/// (The search goes on right after it: "写邮件说明情况并完成实验报告" asks for the report.)
fn asked_by<'t>(pattern: &Regex, text: &'t str) -> Vec<regex::Captures<'t>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(next) = pattern.captures_at(text, from) {
        let whole = next.get_match();
        if writes_to_someone(&text[whole.start()..]) {
            from = whole.start() + '写'.len_utf8();
        } else {
            from = whole.end();
            found.push(next);
        }
    }
    found
}

/// "写完整篇论文": a paper or an essay to write is graded work, as "essay" is in English.
pub(crate) fn names_an_essay_in_chinese(text: &str) -> bool {
    ["论文", "論文", "作文"]
        .iter()
        .any(|word| text.contains(word))
}

/// How a Chinese text is read: as a task or a thing to focus on, or as what a note tells.
#[derive(Clone, Copy)]
pub(crate) struct ReadAs {
    /// It says what to do, so "作业 2 答案" alone asks for them.
    pub(crate) bare: bool,
    /// Finishing a report, or handing it in, is its deadline ("周五前完成实验报告").
    pub(crate) deadlines: bool,
}

/// The text as the Chinese patterns have it: no spaces, "，" is ",".
fn squeezed(text: &str) -> String {
    let text: String = text
        .nfkc()
        .filter(|c| !c.is_whitespace() || *c == '\n')
        .collect();
    text.to_lowercase()
}

/// Whether it says in Chinese that the student does it alone ("独立完成", "自己写").
pub(crate) fn is_done_alone_in_chinese(text: &str) -> bool {
    ALONE_ZH.is_match(&squeezed(text))
}

/// What stands in `text` before `at` in the same part of the sentence.
fn part_before(text: &str, at: usize) -> &str {
    let mut parts = text[..at].rsplit(['。', ',', ';', ':', '!', '?', '\n']);
    parts.next().unwrap_or_default()
}

/// Whether the squeezed `text` gives an answer or the words to hand in.
fn is_given_in_chinese(text: &str) -> bool {
    let noted = |found: regex::Captures| !FOUND_ZH.is_match(&found[1]);
    let stated =
        |found: regex::Captures| !FOUND_ZH.is_match(&found[1]) && !FOUND_OUT_ZH.is_match(&found[1]);
    let correct = |found: regex::Captures| {
        let before = part_before(text, found.get_match().start());
        let value = &found[2];
        let no_answer = match &found[1] {
            "为" => TAKEN_AS_ZH.is_match(before),
            ":" => {
                let goes_over = [&HOW_MANY_ZH, &TO_DO_ZH, &GOES_OVER_ZH];
                WORKS_ON_ZH.is_match(before) && goes_over.iter().any(|what| what.is_match(value))
            }
            _ => false,
        };
        !no_answer && !FOUND_OUT_ZH.is_match(value)
    };
    ANSWER_GIVEN_ZH.is_match(text)
        || (NUMBER_GIVEN_ZH.captures_iter(text)).any(|found| {
            let value = &text[found.get(2).map_or(0, |number| number.start())..];
            let before = part_before(text, found.get_match().start());
            let counts =
                &found[1] == ":" && WORKS_ON_ZH.is_match(before) && HOW_MANY_ZH.is_match(value);
            !counts && !PROPERTY_ZH.is_match(value)
        })
        || NOTED_ZH.captures_iter(text).any(noted)
        || STATED_ZH.captures_iter(text).any(stated)
        || CORRECT_ZH.captures_iter(text).any(correct)
        || (WRITTEN_ZH.captures_iter(text)).any(|found| !lists_formal_parts(&found[1]))
}

/// "姓名、学号和实验日期": nothing but what every report names.
fn lists_formal_parts(text: &str) -> bool {
    let text = text.replace("以及", "、").replace("还有", "、");
    let mut parts = text.trim_end_matches('等').split(['、', '和', '及', '与']);
    parts.all(|part| {
        FORMAL_PARTS_ZH.iter().any(|formal| {
            part.strip_suffix(formal).is_some_and(|before| {
                before.chars().count() <= 4 && !before.contains(['是', '为', '有', '了'])
            })
        })
    })
}

/// Whether a Chinese text gives an answer: "正确答案是利率上升", or the one to a question that it
/// names ("第 1 题的答案是有丝分裂").
pub(crate) fn gives_an_answer_in_chinese(text: &str) -> bool {
    let text = squeezed(text);
    let of_a_question = OF_A_QUESTION_ZH.captures_iter(&text).any(|found| {
        let before = part_before(&text, found.get_match().start());
        let value = &found[2];
        let no_answer = match &found[1] {
            ":" => WORKS_ON_ZH.is_match(before) || TO_DO_ZH.is_match(value),
            "为" => TAKEN_AS_ZH.is_match(before),
            "选" => {
                let chosen = found.get(2).map_or(text.len(), |value| value.start());
                CHOSEN_ZH.is_match(value) && !OPTION_ZH.is_match(&text[chosen..])
            }
            _ => false,
        };
        let unsure = ["如果", "若", "假如", "要是"];
        let unsure = unsure.iter().any(|word| before.ends_with(word));
        !no_answer && !unsure && !FOUND_OUT_ZH.is_match(value) && !PROPERTY_ZH.is_match(value)
    });
    of_a_question || is_given_in_chinese(&text)
}

/// The same for a task's title alone, where a text to learn is no answer.
pub(crate) fn title_gives_an_answer_in_chinese(title: &str) -> bool {
    gives_an_answer_in_chinese(&DICTATED_ZH.replace_all(&squeezed(title), ""))
}

/// Whether a Chinese text that names graded work asks for the work itself ("写出作业 2 的答案",
/// "完成 A2 的第 1 题") or gives an answer of it. Going over something first ("查看作业 1 的
/// 答案") is study, and "不要写答案" says what not to do.
pub(crate) fn asks_for_work_in_chinese(text: &str, read_as: ReadAs) -> bool {
    let ReadAs { bare, deadlines } = read_as;
    let text = squeezed(text);
    if PRACTICE_ZH.is_match(&text) {
        return false;
    }
    if is_given_in_chinese(&text) {
        return true;
    }
    // Where it is asked for: after no word of study, not denied, not told as done ("完成了").
    let asked = |verb: &str, start: usize, after_verb: &str, what: &str, end: usize| {
        let clause = NOT_DENIED_ZH.replace_all(part_before(&text, start), "");
        let denied = DENIED_ZH.is_match(&clause)
            || ["不", "不代", "不帮"].iter().any(|no| clause.ends_with(no));
        // "重做错题", "已经写好的解答".
        let again = text[start..].starts_with('做')
            && ["重", "重新"].iter().any(|again| clause.ends_with(again));
        let done = ["了", "好的", "完的", "过的", "出的", "好了", "完了"];
        // "提交前检查答案", "做完后核对答案": it is only when. Not "提交前写完报告", "做完后写出答案".
        let checked = match verb {
            "提交" => {
                ["前", "之前", "以前"]
                    .iter()
                    .any(|before| after_verb.starts_with(before))
                    && STUDIES_ZH.is_match(after_verb)
            }
            "写" | "做" | "完成" => CHECKS_AFTER_ZH.is_match(after_verb),
            _ => false,
        };
        // A note tells by when a report has to be finished, or handed in: its deadline.
        let a_report = ["报告", "论文", "作文"].contains(&what);
        let deadline = deadlines
            && match verb {
                "提交" => a_report || !bare,
                "完成" => a_report,
                _ => false,
            };
        !(STUDIES_ZH.is_match(&text[..start])
            || denied
            || again
            || checked
            || done.iter().any(|done| after_verb.starts_with(done))
            || ABOUT_ZH.is_match(&text[end..])
            || deadline)
    };
    let makes = asked_by(&MAKES_ZH, &text).iter().any(|found| {
        let whole = found.get_match();
        asked(&found[1], whole.start(), &found[2], &found[3], whole.end())
    });
    let solves = asked_by(&SOLVES_ZH, &text).iter().any(|found| {
        let whole = found.get_match();
        let part = |at: usize| found.get(at).map_or("", |m| m.as_str());
        // "写下小测可能会问的问题": questions, not those of the quiz.
        let other = ["问题", "主题", "话题", "标题", "课题", "专题"].contains(&part(5));
        let verb = part(2);
        // "完成作业 2" and below it "准备好题目": the sheet, not its questions.
        if part(4) == "\n" && text[whole.end()..].starts_with('目') {
            return false;
        }
        if (other && !["回答", "解答"].contains(&verb)) || (!part(4).is_empty() && !bare) {
            return false;
        }
        asked("", whole.start(), part(3), "", whole.end())
    });
    let alone = bare
        && ANSWER_ZH.find_iter(&text).any(|found| {
            !THERE_ALREADY_ZH.is_match(&text[..found.start()])
                && asked("", found.start(), "", "", found.end())
        });
    makes || solves || alone
}
