//! Where a list of deadlines puts its rows, by the student's calendar days: what is still to do,
//! what is past and not ticked, and what is done. Pure: rows, a moment and a time zone in.
//!
//! The desktop app has the same rules in `apps/desktop/src/lib/deadlines.ts` until it takes them
//! from here. The cases below are the ones of `deadlines.test.ts`: change both together.

use chrono::NaiveDate;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AsOf, Deadline};
use crate::model::Timestamp;

/// A row the student ticked or unticked in the list that is open, and how it stood before: it keeps
/// that place until the list is opened again, so that nothing moves under the pointer and
/// unticking is the undo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KeptDeadline {
    pub event_id: String,
    /// Whether it stood among the done ones.
    pub done: bool,
}

/// What a list needs to know of one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeadlinePlace {
    /// When it is due, or an event starts; `None`: undated, in no list.
    pub at: Option<Timestamp>,
    /// Calendar days from today to that day: 0 today, 1 tomorrow, -1 yesterday.
    pub day: Option<i64>,
    /// It can be ticked: work that is due, an exam or a to-do, no class and no other event.
    pub can_be_done: bool,
    /// It is over. What can be done is over from the next day on: due earlier today it is still
    /// to do, and being a little late is when it counts. A class is over once it has begun.
    pub over: bool,
    /// It stands among the done ones (a row ticked just now: where it stood before).
    pub shown_done: bool,
}

/// The rows' places, and the lists of the Deadlines page as positions in the rows given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeadlinePlaces {
    /// One for each row, in the order given.
    pub rows: Vec<DeadlinePlace>,
    /// Open, from the start of today on, soonest first.
    pub open: Vec<u32>,
    /// Due before today and still open, latest first. A calendar feed never says "handed in".
    pub past: Vec<u32>,
    /// Done, latest first, whenever it was due.
    pub done: Vec<u32>,
    /// How many are still to do, from the start of today on, wherever a list has them: one ticked
    /// just now doesn't count although it keeps its place.
    pub to_do: u32,
}

/// The places of `rows` for `at` (`now` and its time zone; `today` isn't read).
pub fn place_deadlines(rows: &[Deadline], kept: &[KeptDeadline], at: AsOf) -> DeadlinePlaces {
    let today = at.local_date(at.now);
    let mut places = DeadlinePlaces {
        rows: rows.iter().map(|row| place(row, kept, today, at)).collect(),
        ..DeadlinePlaces::default()
    };
    let mut timed: Vec<(Timestamp, u32)> = Vec::new();
    for ((row, place), index) in rows.iter().zip(&places.rows).zip(0u32..) {
        let Some(when) = place.at.filter(|_| place.can_be_done) else {
            continue;
        };
        timed.push((when, index));
        if row.is_open() && !place.over {
            places.to_do += 1;
        }
    }
    // Stable: rows due at the same moment keep the order given.
    timed.sort_by_key(|(when, _)| *when);
    for (_, index) in timed {
        let place = &places.rows[index as usize];
        if place.shown_done {
            places.done.push(index);
        } else if place.over {
            places.past.push(index);
        } else {
            places.open.push(index);
        }
    }
    places.past.reverse();
    places.done.reverse();
    places
}

fn place(row: &Deadline, kept: &[KeptDeadline], today: NaiveDate, at: AsOf) -> DeadlinePlace {
    let when = row.event.due_at.or(row.event.starts_at);
    let can_be_done = row.event.kind.is_deadline();
    let day = when.map(|when| (at.local_date(when) - today).num_days());
    DeadlinePlace {
        at: when,
        day,
        can_be_done,
        over: match (when, day) {
            (Some(_), Some(day)) if can_be_done => day < 0,
            (Some(when), _) => when < at.now,
            (None, _) => false,
        },
        shown_done: kept
            .iter()
            .find(|kept| kept.event_id == row.event.id)
            .map_or(!row.is_open(), |kept| kept.done),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;
    use crate::dates::{Tz, time_zone};
    use crate::model::{DoneBy, DoneMark, Event, EventKind};

    /// A place whose clocks change, as in the desktop's tests.
    fn toronto() -> Tz {
        time_zone("America/Toronto").unwrap()
    }

    /// `minute` past `hour` on the clock there.
    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Timestamp {
        toronto()
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn as_of(now: Timestamp) -> AsOf {
        AsOf {
            now,
            today: now.with_timezone(&toronto()).date_naive(),
            tz: Some(toronto()),
        }
    }

    fn row(title: &str, when: Option<Timestamp>, kind: EventKind, by: Option<DoneBy>) -> Deadline {
        Deadline {
            event: Event {
                id: title.into(),
                source_id: "ical:test".into(),
                course_id: None,
                kind,
                title: title.into(),
                starts_at: None,
                ends_at: None,
                due_at: when,
                url: None,
                updated_at: at(2026, 9, 1, 0, 0),
                course_hint: None,
            },
            course_code: None,
            course_name: None,
            done: by.map(|by| DoneMark { by, at: None }),
        }
    }

    fn due(title: &str, when: Timestamp) -> Deadline {
        row(title, Some(when), EventKind::AssignmentDue, None)
    }

    fn titles<'a>(rows: &'a [Deadline], list: &[u32]) -> Vec<&'a str> {
        list.iter()
            .map(|index| rows[*index as usize].event.title.as_str())
            .collect()
    }

    /// Friday 2026-09-25, 14:00.
    fn now() -> Timestamp {
        at(2026, 9, 25, 14, 0)
    }

    #[test]
    fn keeps_what_was_due_earlier_today_open_until_midnight() {
        let rows = [
            due("Yesterday 23:59", at(2026, 9, 24, 23, 59)),
            due("Today 00:00", at(2026, 9, 25, 0, 0)),
            due("Today 12:00", at(2026, 9, 25, 12, 0)),
            due("Tomorrow", at(2026, 9, 26, 9, 0)),
        ];
        let places = place_deadlines(&rows, &[], as_of(now()));
        assert_eq!(
            titles(&rows, &places.open),
            ["Today 00:00", "Today 12:00", "Tomorrow"]
        );
        assert_eq!(titles(&rows, &places.past), ["Yesterday 23:59"]);
        assert!(places.done.is_empty());
        let midnight = as_of(at(2026, 9, 26, 0, 0) + chrono::TimeDelta::seconds(1));
        assert_eq!(
            titles(&rows, &place_deadlines(&rows, &[], midnight).past),
            ["Today 12:00", "Today 00:00", "Yesterday 23:59"]
        );
    }

    #[test]
    fn goes_by_calendar_days_when_the_clocks_change() {
        // Back to standard time, a day of 25 hours; to summer time, a day of 23 hours.
        for (year, month, day, hours) in [(2026, 11, 1, 25), (2027, 3, 14, 23)] {
            assert_eq!(
                (at(year, month, day + 1, 0, 0) - at(year, month, day, 0, 0)).num_hours(),
                hours,
                "the zone is the one of this test, else it would prove nothing"
            );
            let before = match day {
                1 => at(year, month - 1, 31, 23, 30),
                _ => at(year, month, day - 1, 23, 30),
            };
            let rows = [
                due("Day before 23:30", before),
                due("That day 00:30", at(year, month, day, 0, 30)),
                due("That day 23:30", at(year, month, day, 23, 30)),
                due("Day after 00:30", at(year, month, day + 1, 0, 30)),
                due("Two days after 23:30", at(year, month, day + 2, 23, 30)),
            ];
            for (hour, minute) in [(0, 5), (12, 0), (23, 55)] {
                let places = place_deadlines(&rows, &[], as_of(at(year, month, day, hour, minute)));
                assert_eq!(titles(&rows, &places.past), ["Day before 23:30"]);
                assert_eq!(places.open, [1, 2, 3, 4]);
                let days: Vec<_> = places.rows.iter().map(|row| row.day.unwrap()).collect();
                assert_eq!(days, [-1, 0, 0, 1, 2]);
            }
            // From the evening before, the changed day is tomorrow, also at its end.
            let evening = before + chrono::TimeDelta::minutes(15);
            let places = place_deadlines(&rows[1..3], &[], as_of(evening));
            assert_eq!(
                places.rows.iter().map(|row| row.day).collect::<Vec<_>>(),
                [Some(1), Some(1)]
            );
        }
    }

    #[test]
    fn puts_done_ones_apart_latest_first_whenever_they_were_due() {
        let rows = [
            row(
                "Last week",
                Some(at(2026, 9, 18, 0, 0)),
                EventKind::QuizDue,
                Some(DoneBy::Student),
            ),
            row(
                "Next week",
                Some(at(2026, 10, 2, 0, 0)),
                EventKind::Exam,
                Some(DoneBy::Submitted),
            ),
            due("Open", at(2026, 10, 1, 0, 0)),
        ];
        let places = place_deadlines(&rows, &[], as_of(now()));
        assert_eq!(titles(&rows, &places.open), ["Open"]);
        assert!(places.past.is_empty());
        assert_eq!(titles(&rows, &places.done), ["Next week", "Last week"]);
        // Ticked just now: it keeps its place, and isn't counted.
        let kept = ["Last week", "Next week"].map(|id| KeptDeadline {
            event_id: id.into(),
            done: false,
        });
        let places = place_deadlines(&rows, &kept, as_of(now()));
        assert_eq!(titles(&rows, &places.open), ["Open", "Next week"]);
        assert_eq!(titles(&rows, &places.past), ["Last week"]);
        assert_eq!(places.to_do, 1);
        // Unticked just now: it stays among the done ones, and counts at once.
        let rows = [due("Open again", at(2026, 10, 1, 0, 0))];
        let kept = [KeptDeadline {
            event_id: "Open again".into(),
            done: true,
        }];
        let places = place_deadlines(&rows, &kept, as_of(now()));
        assert_eq!((places.done.as_slice(), places.to_do), ([0].as_slice(), 1));
    }

    #[test]
    fn lists_no_classes_no_other_events_and_nothing_without_a_time() {
        let day = Some(at(2026, 9, 26, 0, 0));
        let rows = [
            row("Class", day, EventKind::ClassEvent, None),
            row("Fair", day, EventKind::Other, None),
            row("Undated", None, EventKind::AssignmentDue, None),
        ];
        let places = place_deadlines(&rows, &[], as_of(now()));
        assert!(places.open.is_empty() && places.past.is_empty() && places.done.is_empty());
        assert_eq!(places.to_do, 0);
        assert_eq!(places.rows.len(), 3);
    }

    #[test]
    fn only_work_that_is_due_an_exam_or_a_to_do_can_be_done() {
        let kinds = [
            EventKind::AssignmentDue,
            EventKind::QuizDue,
            EventKind::Exam,
            EventKind::PlannerItem,
            EventKind::ClassEvent,
            EventKind::Other,
        ];
        let rows = kinds.map(|kind| row("x", None, kind, None));
        let places = place_deadlines(&rows, &[], as_of(now()));
        let can: Vec<_> = places.rows.iter().map(|row| row.can_be_done).collect();
        assert_eq!(can, [true, true, true, true, false, false]);
    }

    #[test]
    fn a_deadline_is_over_from_the_next_day_on_a_class_once_it_has_begun() {
        let morning = Some(at(2026, 9, 25, 9, 0));
        let over = |when, kind, now| {
            place_deadlines(&[row("x", when, kind, None)], &[], as_of(now)).rows[0].over
        };
        assert!(!over(morning, EventKind::QuizDue, now()));
        assert!(over(morning, EventKind::QuizDue, at(2026, 9, 26, 0, 1)));
        assert!(over(morning, EventKind::ClassEvent, now()));
        assert!(over(morning, EventKind::Other, now()));
        assert!(!over(None, EventKind::AssignmentDue, now()));
    }

    #[test]
    fn a_day_is_the_one_of_the_zone_asked_for() {
        // 23:59 in Toronto is the next morning in Shanghai.
        let rows = [due("Essay", at(2026, 9, 25, 23, 59))];
        for (zone, day) in [("America/Toronto", 0), ("Asia/Shanghai", 0)] {
            let places = place_deadlines(&rows, &[], AsOf::in_zone(at(2026, 9, 25, 14, 0), zone));
            assert_eq!(places.rows[0].day, Some(day), "{zone}");
        }
        for (zone, day) in [("America/Toronto", 0), ("Asia/Shanghai", 1)] {
            let places = place_deadlines(&rows, &[], AsOf::in_zone(at(2026, 9, 25, 9, 0), zone));
            assert_eq!(places.rows[0].day, Some(day), "{zone}");
        }
        let toronto = AsOf::in_zone(at(2026, 9, 25, 23, 0), "America/Toronto");
        assert_eq!(toronto, as_of(at(2026, 9, 25, 23, 0)));
        // A name nobody knows: the machine's own zone, not UTC.
        assert_eq!(
            AsOf::in_zone(now(), "Mars/Olympus").tz,
            AsOf::now_local().tz
        );
    }

    #[test]
    fn counts_what_can_be_done_isnt_and_is_due_today_or_later() {
        let later = Some(at(2026, 9, 28, 0, 0));
        let rows = [
            due("This morning", at(2026, 9, 25, 9, 0)),
            row("Later", later, EventKind::Exam, None),
            row("Done", later, EventKind::QuizDue, Some(DoneBy::Submitted)),
            due("Yesterday", at(2026, 9, 24, 0, 0)),
            row("Class", later, EventKind::ClassEvent, None),
            row("Fair", later, EventKind::Other, None),
            row("Undated", None, EventKind::AssignmentDue, None),
        ];
        assert_eq!(place_deadlines(&rows, &[], as_of(now())).to_do, 2);
    }
}
