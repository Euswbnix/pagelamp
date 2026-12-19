//! Instants to course calendar dates (docs/design/v0.3-course-calendar.md §6.1), and the
//! grammar of dates as course materials write them (`parse`, §7.2).
//!
//! Every place that turns a timestamp into a date for week or phase arithmetic (material
//! publish dates, module unlocks, events, the LMS course and term dates stored at sync) goes
//! through `course_date`, so the same instant never lands on two different days in two
//! signals. The time zone is the course's own (`lms_time_zone`, an IANA name); without one the
//! UTC date is used, as v0.1 did. An event's day is the student's (`TermInput::event_time_zone`):
//! a date without a time is stored as the end of that day on their clock. Only a class with a
//! time, compared with the first day of classes a syllabus gives, stays on the course's day
//! (`calendar::reading`).
//!
//! `today` is not computed here: it stays the machine's local date (`views::AsOf`), so the
//! app and `pagelamp mcp` on the same machine agree.

pub mod parse;
mod zone;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone, Utc};

pub use zone::Tz;

use crate::model::Timestamp;

/// The IANA time zone called `name` ("America/Toronto"), or None for an unknown name. Its rules
/// are the operating system's current ones (`zone`).
pub fn time_zone(name: &str) -> Option<Tz> {
    name.trim().parse().ok()
}

/// The course-local wall-clock time of `instant` (UTC without a time zone).
pub fn course_datetime(instant: Timestamp, tz: Option<Tz>) -> NaiveDateTime {
    match tz {
        Some(tz) => instant.with_timezone(&tz).naive_local(),
        None => instant.naive_utc(),
    }
}

/// The calendar date of `instant` in the course's time zone (UTC without one).
pub fn course_date(instant: Timestamp, tz: Option<Tz>) -> NaiveDate {
    course_datetime(instant, tz).date()
}

/// The instant of a wall-clock time in `tz`. In the hour a change to summer time skips there
/// is no such time: the one an hour later is used. In the hour that comes twice in autumn, the
/// first.
pub fn local_to_utc<Z: TimeZone>(naive: NaiveDateTime, tz: &Z) -> Option<Timestamp> {
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            let later = naive.checked_add_signed(TimeDelta::hours(1))?;
            tz.from_local_datetime(&later).earliest()
        })
        .map(|local| local.with_timezone(&Utc))
}

/// The last second of `day` in `tz`. Something that has a date and no time (an all-day event,
/// a due date without a time) is stored as this instant in the student's zone, so it shows as
/// that day there. Midnight in UTC, or at the start of the day somewhere else, would show as
/// the day before in the Americas.
pub fn end_of_day<Z: TimeZone>(day: NaiveDate, tz: &Z) -> Timestamp {
    let last = day.and_hms_opt(23, 59, 59).expect("a valid time");
    if let Some(end) = tz.from_local_datetime(&last).earliest() {
        return end.with_timezone(&Utc);
    }
    // Greenland's clocks skip the last hour of a day in spring: that day ends a second before
    // the next one starts.
    day.succ_opt()
        .and_then(|next| local_to_utc(next.and_time(NaiveTime::MIN), tz))
        .map_or_else(|| last.and_utc(), |next| next - TimeDelta::seconds(1))
}

/// The first second of `day` in `tz`: right after the last one of the day before.
pub fn start_of_day<Z: TimeZone>(day: NaiveDate, tz: &Z) -> Timestamp {
    let first = day.and_time(NaiveTime::MIN);
    local_to_utc(first, tz).unwrap_or_else(|| first.and_utc())
}

/// The Monday of `date`'s week (weeks run Monday to Sunday).
pub fn monday_of(date: NaiveDate) -> NaiveDate {
    date - TimeDelta::days(i64::from(date.weekday().num_days_from_monday()))
}

/// The Monday of teaching week 1 for classes starting on `first_class`: that week's Monday,
/// or the next Monday for a weekend start (a term that "starts" on a Saturday teaches from
/// Monday, as a weekend post counts for the next week).
pub fn week_one_monday(first_class: NaiveDate) -> NaiveDate {
    match first_class.weekday() {
        chrono::Weekday::Sat => add_days(first_class, 2),
        chrono::Weekday::Sun => add_days(first_class, 1),
        _ => monday_of(first_class),
    }
}

/// `date` plus `days` (negative goes back), saturating at the ends of `NaiveDate`.
pub fn add_days(date: NaiveDate, days: i64) -> NaiveDate {
    let delta = TimeDelta::days(days);
    date.checked_add_signed(delta).unwrap_or(if days < 0 {
        NaiveDate::MIN
    } else {
        NaiveDate::MAX
    })
}

/// Whole days from `from` to `to` (negative when `to` is earlier).
pub fn days_between(from: NaiveDate, to: NaiveDate) -> i64 {
    (to - from).num_days()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).expect("valid test date")
    }

    fn at(text: &str) -> Timestamp {
        chrono::DateTime::parse_from_rfc3339(text)
            .expect("valid instant")
            .to_utc()
    }

    #[test]
    fn course_date_uses_the_course_time_zone() {
        let toronto = time_zone("America/Toronto");
        assert!(toronto.is_some());
        // Sunday 2026-09-20 21:00 in Toronto is Monday 01:00 UTC.
        let instant = at("2026-09-21T01:00:00Z");
        assert_eq!(course_date(instant, toronto), date(2026, 9, 20));
        assert_eq!(course_date(instant, None), date(2026, 9, 21));
        // Around the end of DST (2026-11-01 02:00 EDT → 01:00 EST): 23:30 local both days.
        assert_eq!(
            course_date(at("2026-11-01T03:30:00Z"), toronto),
            date(2026, 10, 31)
        );
        assert_eq!(
            course_date(at("2026-11-02T04:30:00Z"), toronto),
            date(2026, 11, 1)
        );
    }

    /// A wall-clock time in the hour a change to summer time skips, or in the one that comes
    /// twice in autumn, is still an instant; the end of a day is in that day in every zone.
    #[test]
    fn wall_clock_times_on_the_days_the_clocks_change() {
        let toronto = time_zone("America/Toronto").unwrap();
        let instant = |day: NaiveDate, hour: u32, minute: u32| {
            local_to_utc(day.and_hms_opt(hour, minute, 0).unwrap(), &toronto)
        };
        // 2027-03-14: 02:00 → 03:00. 02:30 isn't there; 03:30 is used.
        let spring = date(2027, 3, 14);
        assert_eq!(instant(spring, 1, 30), Some(at("2027-03-14T06:30:00Z")));
        assert_eq!(instant(spring, 2, 30), Some(at("2027-03-14T07:30:00Z")));
        assert_eq!(instant(spring, 3, 30), Some(at("2027-03-14T07:30:00Z")));
        // 2026-11-01: 02:00 → 01:00. 01:30 comes twice; the first is used.
        let autumn = date(2026, 11, 1);
        assert_eq!(instant(autumn, 1, 30), Some(at("2026-11-01T05:30:00Z")));
        assert_eq!(instant(autumn, 2, 30), Some(at("2026-11-01T07:30:00Z")));

        // (Santiago changes at midnight: that day's last hour comes twice, or its first is
        // missing.)
        for zone in [
            "America/Toronto",
            "Pacific/Kiritimati",
            "Pacific/Pago_Pago",
            "UTC",
            "America/Santiago",
            "America/Nuuk",
        ] {
            let tz = time_zone(zone).unwrap();
            for offset in 0..366 {
                let day = add_days(date(2026, 9, 1), offset);
                let end = course_datetime(end_of_day(day, &tz), Some(tz));
                // (Nuuk: 2027-03-27 goes from 22:59:59 to midnight.)
                let hour = match (zone, offset) {
                    ("America/Nuuk", 207) => 22,
                    _ => 23,
                };
                assert_eq!(end, day.and_hms_opt(hour, 59, 59).unwrap(), "{zone}");
                let start = start_of_day(add_days(day, 1), &tz);
                assert_eq!(course_date(start, Some(tz)), add_days(day, 1), "{zone}");
                assert!(
                    course_date(start - TimeDelta::seconds(1), Some(tz)) == day,
                    "{zone}"
                );
            }
        }
        assert_eq!(add_days(date(2026, 9, 1), 207), date(2027, 3, 27));
        // The ends of what a date can be are no reason to fail.
        for day in [NaiveDate::MIN, NaiveDate::MAX] {
            for zone in ["America/Toronto", "Pacific/Kiritimati", "UTC"] {
                let tz = time_zone(zone).unwrap();
                assert!(
                    start_of_day(day, &tz) < end_of_day(day, &tz),
                    "{zone} {day}"
                );
            }
        }
        let last = NaiveDate::MAX.and_hms_opt(23, 59, 59).unwrap();
        assert_eq!(local_to_utc(last, &toronto), None);
    }

    /// British Columbia, Alberta and Manitoba didn't set their clocks back on 2026-11-01.
    /// Written out, not taken from a table; they hold with the system's files and with the
    /// bundled table. (A failure here on one computer only: its zone files are from before
    /// that change.)
    #[test]
    fn clocks_follow_the_rules_in_force() {
        for (zone, summer, winter) in [
            ("America/Vancouver", "05:00", "05:00"),
            ("America/Edmonton", "06:00", "06:00"),
            ("America/Winnipeg", "07:00", "07:00"),
            ("America/Toronto", "08:00", "07:00"),
            ("America/Halifax", "09:00", "08:00"),
        ] {
            let tz = time_zone(zone).unwrap();
            for (instant, shown) in [
                ("2026-07-10T12:00:00Z", format!("2026-07-10T{summer}:00")),
                ("2026-12-21T12:00:00Z", format!("2026-12-21T{winter}:00")),
            ] {
                let local = course_datetime(at(instant), Some(tz));
                assert_eq!(local.format("%FT%T").to_string(), shown, "{zone}");
                assert_eq!(local_to_utc(local, &tz), Some(at(instant)), "{zone}");
            }
        }
        // The end of a day, as an all-day event is stored.
        let vancouver = time_zone("America/Vancouver").unwrap();
        for (day, end) in [
            (date(2026, 7, 10), "2026-07-11T06:59:59Z"),
            (date(2026, 10, 31), "2026-11-01T06:59:59Z"),
            (date(2026, 12, 21), "2026-12-22T06:59:59Z"),
            (date(2027, 3, 14), "2027-03-15T06:59:59Z"),
        ] {
            assert_eq!(end_of_day(day, &vancouver), at(end), "{day}");
        }
        // 00:30 is already the next day: with the old rules it would be 23:30.
        let after_midnight = at("2026-12-22T07:30:00Z");
        assert_eq!(
            course_date(after_midnight, Some(vancouver)),
            date(2026, 12, 22)
        );
    }

    #[test]
    fn unknown_time_zone_names_are_none() {
        assert!(time_zone("Mars/Olympus_Mons").is_none());
        assert!(time_zone("").is_none());
        assert_eq!(time_zone(" America/Toronto "), time_zone("America/Toronto"));
        // Names are exact, as before, and a system's other files are no zones.
        for name in [
            "america/toronto",
            "utc",
            "Etc/Unknown",
            "Factory",
            "posixrules",
            "localtime",
            "right/America/Toronto",
            "posix/America/Toronto",
            "zone.tab",
            "../zoneinfo/America/Toronto",
            "Eastern Standard Time",
        ] {
            assert!(time_zone(name).is_none(), "{name}");
        }
        // Old names and fixed offsets are zones (some systems leave them out of their files).
        for name in [
            "UTC",
            "GMT",
            "Etc/GMT+5",
            "US/Pacific",
            "EST5EDT",
            "Asia/Calcutta",
        ] {
            assert_eq!(time_zone(name).unwrap().name(), name);
        }
    }

    #[test]
    fn monday_of_every_weekday() {
        for day in 7..=13 {
            assert_eq!(monday_of(date(2026, 9, day)), date(2026, 9, 7), "day {day}");
        }
        assert_eq!(monday_of(date(2026, 9, 14)), date(2026, 9, 14));
    }

    #[test]
    fn weekend_starts_teach_from_the_next_monday() {
        assert_eq!(week_one_monday(date(2026, 9, 8)), date(2026, 9, 7));
        assert_eq!(week_one_monday(date(2026, 9, 11)), date(2026, 9, 7));
        assert_eq!(week_one_monday(date(2026, 9, 5)), date(2026, 9, 7));
        assert_eq!(week_one_monday(date(2026, 9, 6)), date(2026, 9, 7));
    }

    #[test]
    fn add_days_saturates() {
        assert_eq!(add_days(date(2026, 9, 7), 7), date(2026, 9, 14));
        assert_eq!(add_days(date(2026, 9, 7), -7), date(2026, 8, 31));
        assert_eq!(add_days(NaiveDate::MAX, 1), NaiveDate::MAX);
        assert_eq!(add_days(NaiveDate::MIN, -1), NaiveDate::MIN);
        assert_eq!(days_between(date(2026, 9, 7), date(2026, 9, 28)), 21);
    }
}
