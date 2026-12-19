//! Graded work by the names it has in French, Spanish, German and Chinese, for the two places
//! that go by a name (the English words are theirs): whether a material's title looks like an
//! assessment (`ai_gate::looks_like_assessment`), and whether what a model wrote asks for graded
//! work to be produced (`planner::text_produces_graded_work`).
//!
//! - Letters are compared without their accents and case, and whole words only: a file's name
//!   can spell an accent as a letter and a mark (macOS), or not at all.
//! - A word that names graded work only sometimes ("Contrôle 2", "Contrôle de gestion") counts
//!   with a number or as the whole title.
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
    "calificada",
    "calificado",
    "control de lectura",
    "cuestionario",
    "deberes",
    "del parcial",
    "el parcial",
    "entrega final",
    "entregable",
    "evaluable",
    "evaluacion final",
    "evaluacion parcial",
    "evaluada",
    "evaluado",
    "evaluativa",
    "evaluativo",
    "informe de laboratorio",
    "informe de practica",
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
    "cc",
    "controle",
    "dissertation",
    "dm",
    "ds",
    "epreuve",
    "evaluation",
    "interrogation",
    "intra",
    "partiel",
    "ps",
    "travail",
    "travail de groupe",
    "travail pratique",
    // Spanish.
    "certamen",
    "control",
    "entrega",
    "evaluacion",
    "parcial",
    "pec",
    "prueba",
    "tareas",
    "trabajo",
    "trabajo practico",
    // German.
    "bonusaufgabe",
    "ha",
];

/// Of those, the ones that are graded work as a whole title too ("Partiel.pdf").
const GRADED_ALONE: &[&str] = &["controle", "entrega", "interrogation"];

/// Words that name graded work at the start of a title ("Partiel de janvier", "Testat Blatt 4"),
/// and elsewhere only with a number: "Équilibre partiel", "Derivada parcial".
const GRADED_FIRST: &[&str] = &[
    "dissertation",
    "hausarbeit",
    "intra",
    "parcial",
    "partiel",
    "testat",
];

/// Words whose accent tells them from others ("noté", graded, from "note").
const GRADED_ACCENTED: &[&str] = &["noté", "notée", "notées", "notés"];

/// What else those words are part of: cut out before looking.
const OTHERWISE: &[&str] = &[
    // French.
    "devoir d information",
    "devoir de memoire",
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
    "derechos y deberes",
    "examen clinico",
    "examen de conciencia",
    "examen de orina",
    "examen del estado",
    "examen fisico",
    "examen mental",
    "examen neurologico",
    // German.
    "abgabe von",
    "hausarbeit und",
    "nicht benotet",
    "prufung der",
    "prufung des",
    "prufung von",
    // Statistics and software, in any of them.
    "chi quadrat test",
    "chi square test",
    "chi squared test",
    "f test",
    "hypothesis test",
    "significance test",
    "t test",
    "test de student",
    "test driven",
    "test du khi",
    "test of",
    "test statistic",
    "test t",
    "unit test",
    "z test",
];

/// Words that make such a title study material after all, or only about the assessment (when it
/// takes place): "Examen blanc", "Corrigé du devoir 2", "Fechas de examen".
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
    "probe",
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
const PRACTICE_STARTS: &[&str] = &["beispiel", "muster", "probe", "ubungs", "uebungs"];

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern")
}

/// What else 作业, 考试 and 测验 are part of: an operating system, job scheduling, operations
/// research, psychological testing; and when and how an exam takes place.
static OTHERWISE_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "(?:作业|作業)(?:系统|系統|调度|調度|管理|成本|车间|車間|疗法|療法|研究|环境|環境|流程|现场|現場|安全)\
         |(?:心理|智力|人格)(?:测验|測驗)|(?:测验|測驗)(?:理论|理論|编制|編製)\
         |(?:科举|科舉)(?:考试|考試)|(?:考试|考試)(?:制度|安排|时间|時間|大纲|大綱|须知|須知|说明|說明|日程|通知)",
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

static STUDY_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "复习|複習|练习|練習|模拟|模擬|讲义|講義|答案|解答|解析|讲解|講解|讲评|講評|笔记|筆記\
         |课件|課件|重点|重點|范围|範圍|备考|備考|准备|準備|往年|历年|歷年|(?:^|[^总總])成[绩績]|注意事项|注意事項",
    )
});

/// A text as the lists above write it.
pub(crate) struct Text {
    /// Its words without accents, in lower case, a number apart from the letters before it
    /// ("Devoir2.pdf").
    words: Vec<String>,
    /// The words with one space around each, without what `OTHERWISE` cuts out.
    joined: String,
    /// One of them is in `GRADED_ACCENTED`.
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
            GRADED_ACCENTED.contains(&word.as_str()) && !denied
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

    /// `word` and a number: "2", "n° 2", "nº2", "II". Not a year ("Control 2026").
    fn numbered(&self, word: &str) -> bool {
        let number = |text: &str| {
            let digits = text.len() <= 2 && text.bytes().all(|b| b.is_ascii_digit());
            digits || ["i", "ii", "iii", "iv", "v"].contains(&text)
        };
        let marks = ["n", "no", "nr", "num", "numero", "nummer"];
        let phrase = format!(" {word} ");
        self.joined.match_indices(&phrase).any(|(at, _)| {
            let mut next = self.joined[at + phrase.len()..].split_whitespace();
            let first = next.next().filter(|word| !marks.contains(word));
            first.or_else(|| next.next()).is_some_and(number)
        })
    }

    /// `word` is all there is, but for a file's ending.
    fn alone(&self, word: &str) -> bool {
        let mut words = self.words.iter().map(String::as_str);
        words.next() == Some(word)
            && words.all(|w| ["pdf", "docx", "doc", "pptx", "md", "txt", "html"].contains(&w))
    }

    /// Whether it names graded work in one of these languages, whatever else it says.
    pub(crate) fn names_graded_work(&self) -> bool {
        let exam = |word: &String| {
            word.strip_suffix("klausur")
                .is_some_and(|start| !PRACTICE_STARTS.iter().any(|p| start.starts_with(p)))
        };
        GRADED.iter().any(|phrase| self.has(phrase))
            || GRADED_NUMBERED.iter().any(|word| self.numbered(word))
            || GRADED_ALONE.iter().any(|word| self.alone(word))
            || (self.joined.split_whitespace().next())
                .is_some_and(|first| GRADED_FIRST.contains(&first))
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

/// Verbs that make something in Chinese, and what they make; or verbs that solve something.
static MAKES_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        "(写|起草|完成|做|给出|提交|填|拟)([^。！？；，\\n]{0,14}?)(?:答案|解答|解法|代码|报告|论文|作文)",
    )
});
static SOLVES_ZH: LazyLock<Regex> = LazyLock::new(|| {
    let graded = "(?:作业|作業|测验|小测|考试|试卷|试题|考题|期中|期末|(?:a|hw|ps|q|quiz)[0-9])";
    regex(&format!(
        "(解答|求解|解出)[^。！？；，\\n]{{0,6}}?{graded}\
         |(解答|求解|解出|回答|做|完成|写)([^。！？；，\\n]{{0,8}}?){graded}[^。！？；，\\n]{{0,10}}?题"
    ))
});
static ANSWER_ZH: LazyLock<Regex> = LazyLock::new(|| regex("答案|解答|解法"));
static ANSWER_GIVEN_ZH: LazyLock<Regex> = LazyLock::new(|| regex("答案(?:是|为|[:：])[0-9a-z]"));
static PRACTICE_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("练习|模拟|样题|样卷|往年|历年|真题|例题|复习题"));
static STUDIES_ZH: LazyLock<Regex> = LazyLock::new(|| {
    regex("复习|查看|对照|阅读|回顾|重读|检查|看|核对|预习|理解|订正|分析|根据|学习")
});
/// What follows "代码" or "答案" when nothing is made ("代码阅读", "答案讲解").
static ABOUT_ZH: LazyLock<Regex> =
    LazyLock::new(|| regex("^的?(?:阅读|讲解|讲评|解析|示例|样例|模板|格式|要求)"));

/// Whether a Chinese text that names graded work asks for the work itself ("写出作业 2 的答案",
/// "完成 A2 的第 1 题") or gives an answer of it. `bare`: it is a task, so "作业 2 答案" alone
/// asks for them too. Going over something first ("查看作业 1 的答案") is study.
pub(crate) fn asks_for_work_in_chinese(text: &str, bare: bool) -> bool {
    let text: String = text
        .nfkc()
        .filter(|c| !c.is_whitespace() || *c == '\n')
        .collect();
    let text = text.to_lowercase();
    if PRACTICE_ZH.is_match(&text) {
        return false;
    }
    if ANSWER_GIVEN_ZH.is_match(&text) {
        return true;
    }
    // Where it is asked for: after no word of study, and not told as done ("完成了").
    let asked = |verb: &str, start: usize, after_verb: &str, end: usize| {
        !(STUDIES_ZH.is_match(&text[..start])
            || after_verb.starts_with('了')
            || ABOUT_ZH.is_match(&text[end..])
            // Handing in is the deadline, not a task to write it.
            || (verb == "提交" && !bare))
    };
    let makes = MAKES_ZH.captures_iter(&text).any(|found| {
        let whole = found.get_match();
        asked(&found[1], whole.start(), &found[2], whole.end())
    });
    let solves = SOLVES_ZH.captures_iter(&text).any(|found| {
        let whole = found.get_match();
        let after_verb = found.get(3).map_or("", |m| m.as_str());
        asked("", whole.start(), after_verb, whole.end())
    });
    let alone = bare
        && ANSWER_ZH
            .find_iter(&text)
            .any(|found| asked("", found.start(), "", found.end()));
    makes || solves || alone
}
