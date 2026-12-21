//! One line about the final exam beside a course's dates: which day is the exam's, and which is
//! another one about it.

use super::close_texts::{
    CHINESE, ENGLISH, EXAMS, FRENCH, GERMAN, in_words, read, result, rows, with_line,
};
use super::extraction::{ClaimKind, WeekKind};
use super::proof::NotShownCode;
use super::reading::tests::{FALL, claim, inputs};
use super::scan;

/// The day stands before the exam's name, with a time, a room or a week's number at most.
#[test]
fn a_day_before_the_exams_name_is_its_day() {
    for line in [
        "December 14, 2-5 pm: Final exam",
        "Mon, Dec 14 | 9:00-12:00 | FINAL EXAM | Gym",
        "Dec 14 at 2 pm: Final exam",
        "December 14, Room 204: Final exam",
        "Final | Dec 14 | 2-5 pm | Final exam",
        "Exam | Mon Dec 14, 2-5 pm | Final exam",
        "Dec 14 (Mon), 2-5 pm: Final exam",
        "Monday, December 14 from 2 to 5 pm: Final exam",
        "On December 14 at 2 pm, the final exam takes place.",
        "Dec 14 | 2:00 PM | FINAL EXAM",
        "Date | Time | Event\nDec 14 | 2 pm | Final exam",
        "Date | Time | Room | Exam\nDec 14 | 2-5 pm | SS 1085 | Final exam",
        "Dec 14, Final exam",
        "Monday, December 14, Final exam",
        "Dec 14, 2 pm: Final exam (40%)",
        "Dec 14, 2-5 pm: Final exam (no study aids)",
        "Dec 14, 2-5 pm: Final exam (not cumulative)",
    ] {
        assert_eq!(with_line(ENGLISH, line), "exam 12-14", "{line}");
    }
    // After the last class, with the number of its week.
    for line in [
        "Week 14 (Dec 11): Final exam",
        "- Week 14 (Dec 11): Final exam",
        "Week 14 (Friday, December 11): Final exam",
        "Week 14 (Dec 11) - Final exam",
        "Week 14 (Dec 11): Final exam (40%)",
        "14 | Dec 11, 9 am | Final exam",
        "Dec 11, 9 am: Final exam",
        "Friday, December 11, 9-12: Final exam",
        "Dec 11 at 9 am: Final exam",
    ] {
        assert_eq!(with_line(ENGLISH, line), "exam 12-11", "{line}");
        // It is no class either, where the schedule ends with it.
        let weeks = rows(&["2026-09-09"], 13, ("Maps", "Harbours"), &in_words);
        let period = "Final exam period: December 11 to 22, 2026.\n";
        let found = read(&format!("{period}{weeks}{line}\n"));
        assert_eq!(
            found, "09-09..12-02 exam 12-11 exams 12-11..12-22",
            "{line}"
        );
    }
}

/// Where the line names another event, or says something else of the exam, its day is none.
#[test]
fn a_day_before_the_exams_name_may_be_another_ones() {
    for line in [
        "Midterm Oct 21, 2-4 pm, final exam TBA",
        "Midterm | Oct 21 | 2-4 pm | Final exam | TBA",
        "Quiz 3: December 1, 10 am, final exam: TBA",
        "December 7, 2 pm: final exam review",
        "December 7, 2-4 pm, Room 204: Final exam review session",
        "Review session: December 7, 2 pm, final exam topics",
        "November 30, 10 am: Mock final exam",
        "December 1, 5 pm: deadline to register for the final exam",
        "Midterm: October 21, 2 pm. Final exam: TBA",
        "Review: December 7, and the final exam will follow",
        "Essay 2 due Dec 4, final exam TBA",
        "Essay 2 is due on December 4, 9 am, final exam in the exam period",
        "Essay 2 due (Dec 4), final exam in the exam period",
        "Review session on December 7, 2 pm, final exam to be announced",
        "Dec 4, 9 am: Final exam review",
        "Dec 4 (week 13): Final exam review",
        "Week 13 (Dec 2), final exam questions handed out",
        "Dec 4, 5 pm: Final exam registration closes",
        "Dec 7, 10-12: Final exam office hours",
        "Dec 14, 2 pm: Final exam (date to be confirmed)",
        "Dec 14, 2-5 pm: Final exam \u{2014} study session and Q&A",
        "December 14: Final exam: office hours",
        "Dec 14: Final exam (review session)",
        "Dec 14, 2 pm: Final exam (study group)",
        "Dec 14, 2 pm: Final exam - questions and answers",
        "Dec 14, 2 pm: Final exam, day set by the registrar",
        "Dec 4, Lab 10: Final exam",
        "Dec 4, Quiz 10: Final exam",
    ] {
        assert_eq!(with_line(ENGLISH, line), "", "{line}");
    }
    let line = "Week 14 (Dec 7): Review session; final exam TBA";
    assert!(!with_line(ENGLISH, line).contains("exam"), "{line}");
}

/// An exam weeks before the last class is listed: another one, or another day about it.
#[test]
fn an_exam_weeks_before_the_last_class_is_listed() {
    for (outline, line) in [
        (ENGLISH, "Final exam: November 17, 2026"),
        (FRENCH, "Examen final : 10 novembre 2026"),
        (GERMAN, "Abschlussklausur: 14.01.2027"),
        (CHINESE, "期末考試：2026年12月8日"),
    ] {
        let found = with_line(outline, line);
        assert!(found.ends_with(" FinalExam"), "{line} {found}");
    }
    for (outline, line, day) in [
        (ENGLISH, "Final exam: November 18, 2026", "11-18"),
        (ENGLISH, "Final exam: December 2, 2026", "12-02"),
        (
            GERMAN,
            "Abschlussklausur in der Vorlesung am 28.01.2027",
            "01-28",
        ),
        (
            FRENCH,
            "Examen final pendant le cours du 9 décembre 2026",
            "12-09",
        ),
    ] {
        assert_eq!(with_line(outline, line), format!("exam {day}"), "{line}");
    }
    // One that is listed for its own words is listed once.
    let line = "Register for the final exam on October 14, 2026";
    let outline = format!("DEMO101 Demo, Fall 2026\n{ENGLISH}{line}\n");
    let inputs = inputs(&[("outline", &outline)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    let exam = claim(ClaimKind::FinalExam, "2026-10-14", None, line);
    answer.claims.push(exam);
    let found = inputs.propose(&answer, &inputs.sources, None);
    let found = found.unwrap_or_else(|_| panic!("no proposal"));
    let exams = found
        .not_shown
        .iter()
        .filter(|what| what.code == NotShownCode::FinalExam);
    assert_eq!(exams.count(), 1, "{:?}", found.not_shown);
}

/// A long line that goes on in the next one: the words of another line say nothing of a date that
/// stands beside the exam's name, and a date in another line than the name may be another one's.
#[test]
fn only_the_exams_own_line_says_whose_the_date_is() {
    let period = "Période d'examens : du 14 au 22 décembre 2026";
    for text in [
        format!("{period}\nLes notes seront publiées en janvier"),
        format!("{period}\nPolitique sur le plagiat"),
        format!("{period}\nMatériel requis"),
        format!("Chargée de cours : Mme Exemple, bureau B-2040, pavillon Demo\n{period}"),
    ] {
        assert_eq!(with_line(FRENCH, &text), "exams 12-14..12-22", "{text}");
    }
    for (outline, line, day) in [
        (
            ENGLISH,
            "Final examination 期末考試 (50%) on 9 December 2026 at 14:30\nStudents must bring their student cards.",
            "12-09",
        ),
        (
            GERMAN,
            "Die Abschlussklausur findet am 09.02.2027 von 10 bis 12 Uhr im\nHörsaal 2 statt.",
            "02-09",
        ),
        (
            ENGLISH,
            "The final exam will take place in the large gymnasium on\nDecember 14, 2026.",
            "12-14",
        ),
    ] {
        assert_eq!(with_line(outline, line), format!("exam {day}"), "{line}");
    }
    for (outline, line) in [
        (
            GERMAN,
            "Die Abschlussklausur findet im großen Hörsaal des Hauptgebäudes statt\nBeginn: 09.02.2027",
        ),
        (
            ENGLISH,
            "The final exam covers the whole material of the course\nDecember 14: grades of the essays",
        ),
        (
            FRENCH,
            "L'examen final porte sur toute la matière vue en classe\njusqu'au 2 décembre 2026.",
        ),
    ] {
        let found = with_line(outline, line);
        assert!(found.ends_with(" FinalExam"), "{line} {found}");
    }
}

/// The second sitting is not the exam, by its number on either side of the name.
#[test]
fn a_second_sitting_is_listed() {
    for (outline, line) in [
        (FRENCH, "2e session d'examens : du 11 au 22 janvier 2027"),
        (FRENCH, "2ème session d'examens : du 11 au 22 janvier 2027"),
        (GERMAN, "Termin 2 der Abschlussklausur: 30.03.2027"),
        (GERMAN, "Prüfungszeitraum 2: 22.03.2027 bis 03.04.2027"),
        (GERMAN, "Prüfungsphase II: 22.03.2027 bis 03.04.2027"),
    ] {
        let found = with_line(outline, line);
        assert!(found.contains("FinalExam"), "{line} {found}");
    }
    for (outline, line, day) in [
        (
            FRENCH,
            "Session d'examens : 11 au 22 décembre 2026",
            "s 12-11..12-22",
        ),
        (
            FRENCH,
            "Session d'examens 1 : du 11 au 18 décembre 2026\nSession d'examens 2 : du 14 au 25 juin 2027",
            "s 12-11..12-18",
        ),
        (
            GERMAN,
            "Prüfungszeitraum: 9.2.2027 bis 20.2.2027",
            "s 02-09..02-20",
        ),
        (
            FRENCH,
            "Examen final : 16 décembre 2026 (1re session), 25 janvier 2027 (2e session)",
            " 12-16",
        ),
        (
            FRENCH,
            "Examen final : 16 décembre 2026\n2e session : 25 janvier 2027",
            " 12-16",
        ),
    ] {
        assert_eq!(with_line(outline, line), format!("exam{day}"), "{line}");
    }
}

/// Verbs that say no more than that the exam is on its day.
#[test]
fn plain_verbs_beside_the_exam_are_known() {
    for (outline, line, day) in [
        (
            FRENCH,
            "L'examen final est prévu le 16 décembre 2026.",
            "12-16",
        ),
        (
            FRENCH,
            "L'examen final est fixé au 16 décembre 2026.",
            "12-16",
        ),
        (
            FRENCH,
            "L'examen final se déroule le 16 décembre 2026.",
            "12-16",
        ),
        (
            GERMAN,
            "Die Abschlussklausur ist für den 09.02.2027 geplant.",
            "02-09",
        ),
        (
            GERMAN,
            "Die Abschlussklausur am 09.02.2027 dauert 90 Minuten.",
            "02-09",
        ),
    ] {
        assert_eq!(with_line(outline, line), format!("exam {day}"), "{line}");
    }
}

/// A row that names the last class itself is one, whatever is due on its day.
#[test]
fn a_row_that_names_the_last_class_is_one() {
    let before = rows(&["2026-09-09"], 12, ("Maps", "Soils"), &in_words);
    for what in [
        "Last class - final paper due",
        "Last class / final paper due",
        "Last class; final paper due",
        "Last class: final essay due",
        "Last class and review",
    ] {
        let found = read(&format!("{EXAMS}{before}Week 13 (Dec 2): {what}\n"));
        assert_eq!(found, "09-09..12-02 exams 12-09..12-22", "{what}");
    }
    for what in [
        "Final paper due",
        "Last day to drop the course",
        "Last assignment due",
    ] {
        let found = read(&format!("{EXAMS}{before}Week 13 (Dec 2): {what}\n"));
        assert_eq!(found, "09-09..? exams 12-09..12-22 LastClass", "{what}");
    }
    for what in [
        "Final paper due one week after the last class",
        "Essay due before the last class",
    ] {
        let found = read(&format!("{EXAMS}{before}Week 13 (Dec 4): {what}\n"));
        assert!(
            !found.starts_with("09-09..12-04 exams 12-09..12-22") || found.ends_with("Class"),
            "{what} {found}"
        );
    }
}

/// A row that holds the final exam is no last class, also where a model calls it a week of classes.
#[test]
fn a_row_with_the_final_exam_is_no_last_class() {
    let once = rows(&["2026-09-08"], 13, ("Maps", "Harbours"), &in_words);
    let exam = "Week 14 (Dec 8): Final exam, 2 pm";
    let text = format!("DEMO101 Demo, Fall 2026\n{EXAMS}{once}{exam}\n");
    let inputs = inputs(&[("outline", &text)], FALL);
    let mut answer = scan::scan(&inputs.sources);
    for row in &mut answer.weeks {
        row.kind = WeekKind::Teaching;
    }
    let found = result(inputs.propose(&answer, &inputs.sources, None).ok());
    assert!(found.starts_with("09-08..12-01 exam 12-08 "), "{found}");
    assert!(!found.contains("LastClass"), "{found}");
}
