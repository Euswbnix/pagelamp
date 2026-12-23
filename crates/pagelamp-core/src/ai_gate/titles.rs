//! Titles of course material, and which of them look like graded work (`looks_like_assessment`).
//!
//! Every title also goes through the rule there was before other languages were known (`before`).
//! Where the two differ, the title is listed here with the reason: so no list of another language
//! changes what happens to an English title without anybody saying so.

use super::builders::looks_like_assessment;

/// The rule of v0.1, which knew English only.
fn before(title: &str) -> bool {
    const ASSESSMENT_WORDS: [&str; 10] = [
        "assignment",
        "homework",
        "hw",
        "problem set",
        "pset",
        "quiz",
        "exam",
        "midterm",
        "test",
        "lab report",
    ];
    const STUDY_WORDS: [&str; 8] = [
        "review",
        "practice",
        "solution",
        "solutions",
        "notes",
        "lecture",
        "slides",
        "preparation",
    ];
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let joined = format!(" {} ", words.join(" "));
    let has = |phrase: &str| {
        let phrase = format!(" {phrase} ");
        joined.contains(&phrase)
            || (phrase == " hw "
                && words.iter().any(|w| {
                    w.strip_prefix("hw").is_some_and(|rest| {
                        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                    })
                }))
    };
    ASSESSMENT_WORDS.iter().any(|w| has(w)) && !STUDY_WORDS.iter().any(|w| has(w))
}

/// Held back before, and still: English titles, and others with an English word in them.
const STILL_HELD_BACK: &[&str] = &[
    "Assignment 2",
    "Homework 3 (due Oct 14)",
    "HW4",
    "hw 5",
    "Problem Set 1",
    "Quiz 2",
    "Final Exam",
    "Final Exam Information",
    "Midterm",
    "Lab report template",
    "Test 1 of 3",
    "Unit 3 Test",
    "Unit Test 2.pdf",
    "Unit Test 3 (Chapters 5-6)",
    "Test of Chapters 1-3.pdf",
    "Test of English",
    // A word of another language says nothing about them.
    "Lab report 3: pH probe",
    "Homework 2 - Vertex probe",
    "Assignment 3: Space probe trajectories",
    "Assignment 2 (revision 1)",
    "Assignment 2 (revision)",
    "HW4 Revision",
    "Essay 1 Revision Assignment",
    "Exam 1 correction assignment",
    "Homework 4 correction",
    "Exam revision",
    "Corrigé du quiz 2",
    "Quiz noté 3",
    "Übung 5 (Homework)",
    "HW2 解析几何",
    "Assignment 3 解析几何",
    "HW3 练习",
    "Quiz 2 复习",
    // Not graded work, but the English rule can't tell. The student can include them.
    "The t-test",
    "Chi-square test of independence",
    "Unit testing and test-driven development",
    "Prueba t: t-test en R",
    // From titles written without knowing the rules, as are the ones so marked below.
    "Assignment 3 - Fertility Decline (due Nov 14).pdf",
    "Midterm Test, Version B",
    "Quiz 5 (Weeks 7-8), closes Sunday 11:59 pm",
    "Problem Set 4 (worth 8%)",
    "LAB REPORT 1: enzyme kinetics, 10% of final grade",
    "hw6_SUBMIT_by_Oct21.ipynb",
    "Online-Test 3 – 10 Punkte, nur ein Versuch",
];

/// Let through before, and still: English titles.
const STILL_LET_THROUGH: &[&str] = &[
    "Midterm review",
    "Mid-term review",
    "Past mid-term 2023 with solutions",
    "Practice quiz solutions",
    "Exam preparation notes",
    "Week 3 slides",
    "Lecture 5: testing hypotheses",
    "Homeworking tips",
    "Shows",
    // Their words name graded work in another language.
    "Week 5 - Concurrency Control II.pdf",
    "L12 Congestion Control I.pdf",
    "Motor Control I",
    "Control of infectious diseases",
    "Topic 6: Evaluation 1",
    "Evaluation of evidence",
    "Computably evaluable functions",
    "Intra-domain routing (OSPF)",
    "Intra-industry trade.pdf",
    "Intra- and interspecific competition",
    "Dissertation handbook",
    "Lecture 4 - DS 3 binary trees.pdf",
    "Type 1 DM 2 day plan",
    "Interrogation.pdf",
    "PS tips and tricks",
    "CC licences",
    // Written without knowing the rules.
    "Lecture 9 - The Assignment Problem and the Hungarian Algorithm.pdf",
    "Past midterm 2023 with solutions",
    "Week 4 slides: Hypothesis Testing and the t-test",
    "Practice quiz (ungraded) - Chapter 3",
    "essay_style_guide_and_citation_rules.pdf",
    "The personal essay as a literary form, 1700-1900 (reading, wk 2)",
    "Assignment 1 - sample solutions for review",
    "HIX210 final exam review session notes",
    "Rubric for the term paper",
    "Reading wk 6: The Manhattan Project and postwar science policy",
    // Graded work that the English words don't know: a final, an essay, a project.
    "Take-home final: released Dec 9, return within 48 hrs",
    "Essay 2 prompt & submission guidelines",
    "Group project brief - build a census dashboard, hand in by Nov 30",
];

/// Held back now, and not before, with the reason.
const NOW_HELD_BACK: &[(&str, &[&str])] = &[
    (
        "an English word of graded work, with its number next to it",
        &[
            "Quiz2.pdf",
            "Exam2024.pdf",
            "hw3a",
            "Problem Set3",
            "DEM301H7_assignment2_instructions_v3.docx",
        ],
    ),
    (
        "a midterm in two words",
        &["Mid-term 1.pdf", "Mid Term (Fall 2026)", "mid_term_v2.pdf"],
    ),
    (
        "begins like graded work in French or Spanish, and may well be English: a title can't tell",
        &[
            "PS3",
            "DS 3 - Binary trees.pdf",
            "DM 1 vs DM 2.pptx",
            "Evaluation I.pptx",
            "Control 1.pdf",
        ],
    ),
    (
        "French",
        &[
            "Devoir 3",
            "Devoir_3.pdf",
            "devoir2",
            "Devoir et date de remise",
            "Devoir maison",
            "Devoir de mathématiques",
            "Devoir de session",
            "Examen final",
            "Examen de mi-session",
            "Examen de l'automne 2025",
            "Examen de la session d'hiver",
            // The title of a lecture on the shoulder too: too close to the two above.
            "Examen de l'épaule",
            "Interrogation écrite",
            "Interrogation 2",
            "Contrôle n° 2",
            "Contrôle.pdf",
            "Contro\u{302}le nº2",
            "Contrôle continu",
            "CONTRÔLE N°3",
            "Partiel.pdf",
            "Sujet du partiel",
            "Partiel 1",
            "Travail 2 (à remettre)",
            "TD 4 à rendre",
            "TP3 noté.pdf",
            "Rapport de laboratoire",
            "Évaluation 1",
            "Chimie - évaluation n° 2",
            "Partiel de mi-semestre",
            "Travail pratique 1 (15 %)",
            "intra_H26.pdf",
            "Intra hiver 2026",
            "Intra 2",
            "Intra.pdf",
            "DM3_analyse.pdf",
            "DS n°4",
            "Exercice note\u{301}",
            "Sujet de dissertation",
            "Dissertation 2",
            "DM2_thermo_a_rendre_17-11.pdf",
            "Contrôle continu n° 2 : sujet et consignes",
            "Examen partiel d'histoire économique – sujet A",
            "Dissertation (25 %) – consignes et date de remise",
            "TP noté 4 : compte rendu à déposer avant vendredi",
        ],
    ),
    (
        "Spanish",
        &[
            "Tarea 3",
            "Ensayo a entregar el 10/11",
            "Examen parcial",
            "Examen de la unidad 3",
            "Primer parcial",
            "Parcial II",
            "Prueba 2",
            "Entrega.docx",
            "Control nº 1",
            "Trabajo práctico 3",
            "Ejercicios para entregar",
            "Informe de laboratorio 4",
            "Práctica evaluable 3",
            "Deberes del tema 3",
            "Tarea 3: regresión lineal (entregar antes del 12/10)",
            "2º examen parcial, grupo de tarde, 14-nov",
            "trabajo_final_SOX220_instrucciones.pdf",
            "Ensayo crítico: consigna, extensión y fecha de entrega",
            "Cuestionario evaluable del tema 6 (se cierra el domingo)",
        ],
    ),
    (
        "German",
        &[
            "Klausur WS 2026",
            "Klausur_WS2025.pdf",
            "Teilklausur 1",
            "Mündliche Prüfung",
            "Pruefung",
            "PRÜFUNG SS25",
            "Modulprüfung",
            "Hausaufgabe 5",
            "Übungsblatt 3",
            "U\u{308}bungsblatt 3",
            "Abgabe 2",
            "Hausarbeit bis 31.03.",
            "Semesterendprüfung",
            "Klausur 1. Termin",
            "Übungsblatt 5 – bewertet, Abgabe bis 24.11., 12 Uhr",
            "Klausurbogen Statistik I, Gruppe A (bitte Matrikelnummer eintragen)",
            "Aufgabenstellung Hausarbeit Soziolinguistik: 15 Seiten, Abgabe 31.3.",
            "Laborprotokoll 2 (Titration) zur Abgabe, 20 Punkte",
        ],
    ),
    (
        "Chinese",
        &[
            "作业 3",
            "作业三.pdf",
            "第三次作业",
            "作業三",
            "作業系統 作業二",
            "大作业",
            "期中考试",
            "期末考试",
            "期末试卷",
            "期末",
            "期中 (10 月 14 日)",
            "课堂小测",
            "第二次测验",
            "实验报告模板",
            "試卷",
            "测试 2",
            "隨堂考",
            "读书报告（占总成绩 20%）",
            "软件测试作业2",
            // The subject's name, or what the work counts for, makes it no study material.
            "模拟电子技术作业三",
            "模拟电路期末试卷",
            "作业5：蒙特卡罗模拟",
            "解析几何期中考试",
            "作业 2（占成绩 20%）",
            "平时成绩作业 3",
            "第三次作业（11月20日前提交）",
            "期中考试试卷（A卷）",
            "课程论文要求及提交说明.docx",
            "实验报告二：酶活性测定，占总评10%",
            "小测4（第六至七章，计分）",
        ],
    ),
];

/// Let through, before and now: titles in other languages that have such a word in them.
const LET_THROUGH_ABROAD: &[&str] = &[
    // French.
    "Corrigé du devoir 3",
    "Examen final: review notes",
    "DM 2 corrigé",
    "Correction Contrôle 1",
    "Examen blanc",
    "Révision avant l'examen",
    "Calendrier de l'examen final",
    "Date de l'examen final et salle",
    "Feuille d'exercices 2",
    "TD 4",
    "Notes 3",
    "Feuille d'exercices 5 (non notée)",
    "Résultats du partiel",
    "Examen des comptes annuels",
    "Contrôle de gestion",
    "Contrôle 2026",
    "Équations aux dérivées partielles",
    "L'équilibre partiel",
    "Le travail et l'énergie",
    "Les verbes devoir et pouvoir",
    "Droits et devoirs",
    "Le devoir de vigilance",
    "Devoir de réserve du fonctionnaire",
    "Examen clinique de l'épaule",
    "Évaluation des entreprises",
    // Spanish.
    "Repaso para el examen",
    "Soluciones de la tarea 3",
    "Parcial 2019 resuelto",
    "Derivada parcial",
    "Control de calidad",
    "Tema 4 Control PID",
    "Prueba de hipótesis",
    "Prueba t de Student",
    "Trabajo y energía",
    "Gestión de tareas",
    "Simulacro de examen",
    "Guía de estudio segundo parcial",
    "Ejercicios 3",
    "Los deberes del abogado",
    "Deberes y derechos del paciente",
    "Examen de la vista",
    // German.
    "Probeklausur",
    "Probe-Klausur 2",
    "Altklausur SS 2023.pdf",
    "Musterlösung Übungsblatt 3",
    "Klausurvorbereitung",
    "Termine der Klausuren",
    "Vorlesungsfolien zur Klausur",
    "Abgabe von Arzneimitteln",
    "Hausarbeit und Geschlecht",
    "Übungsblatt 2 (ohne Abgabe)",
    "Vorbereitung auf die Klausur",
    "Wirtschaftsprüfung",
    "Prüfung der Voraussetzungen",
    "Kapitel 5 Abschlussprüfung nach HGB",
    "Übung 4",
    "Arbeit und Energie",
    // Chinese.
    "作业系统",
    "作業系統概論",
    "作业调度算法",
    "第9章 生产作业计划与控制.pptx",
    "作业排序",
    "作业测定",
    "作业 3 答案",
    "期末复习",
    "期末考点总结.pdf",
    "期末存货的计价",
    "期末余额",
    "模拟考试",
    "考试安排",
    "期末考试安排",
    "期中考试时间",
    "期末考试通知",
    "期末考试大纲.pdf",
    "心理测验",
    "软件测试",
    "软件测试 2.pdf",
    "软件测试1-概述.pptx",
    "小考成績",
    "科举考试制度的演变",
    "课后练习",
    "第 3 周讲义",
    "解析几何 第 2 章",
    // Written without knowing the rules.
    "CM 6 – Le contrôle des naissances en Europe, 1870-1940",
    "Annales 2019-2024 corrigées, partiel de microéconomie",
    "Séance 3 : devoir et liberté en philosophie morale",
    "Cours 5 - Essais cliniques et groupes témoins.pptx",
    "Fiche de révision avant l'examen final",
    "Clase 7 – Mercado de trabajo y desempleo",
    "Tema 4. Ensayos de tracción en materiales metálicos",
    "Exámenes de años anteriores resueltos.zip",
    "Lectura 2: Las pruebas de la existencia de Dios en la filosofía medieval",
    "Calendario de exámenes y horario de tutorías 2026-27",
    "VL 05: Testtheorie und psychologische Diagnostik",
    "Altklausuren_2018-2025_mit_Loesungen.pdf",
    "Kapitel 3 – Aufgaben des Staates in der sozialen Marktwirtschaft",
    "Vorlesung 8: Hausarbeit, Pflege und unbezahlte Arbeit seit 1950",
    "Leitfaden: Richtig zitieren in Haus- und Seminararbeiten",
    "第6讲 软件测试基础.pptx",
    "2021-2024年期末试题及参考答案",
    "科举考试制度的演变（课件）",
    "讲义07_高空作业安全与防护",
    "作业1参考答案（讲评用）",
];

#[test]
fn every_change_to_the_english_rule_is_listed_with_its_reason() {
    for title in STILL_HELD_BACK {
        assert!(before(title) && looks_like_assessment(title), "{title}");
    }
    for title in STILL_LET_THROUGH.iter().chain(LET_THROUGH_ABROAD) {
        assert!(!before(title) && !looks_like_assessment(title), "{title}");
    }
    for (reason, titles) in NOW_HELD_BACK {
        for title in *titles {
            assert!(!before(title), "{title}: no change ({reason})");
            assert!(looks_like_assessment(title), "{title} ({reason})");
        }
    }
}

/// So there is no list of titles that are let through now and weren't before: there can't be one.
#[test]
fn nothing_that_was_held_back_is_let_through() {
    let words = [
        "Corrigé",
        "revision",
        "Probe",
        "unit",
        "t",
        "答案",
        "Lösung",
        "blanc",
        "解析几何",
        "of",
        "Hypothesis",
        "solutionnaire",
        "Musterlösung",
    ];
    for held_back in STILL_HELD_BACK {
        for word in words {
            for title in [format!("{word} {held_back}"), format!("{held_back} {word}")] {
                assert!(before(&title), "{title}");
                assert!(looks_like_assessment(&title), "{title}");
            }
        }
    }
}
