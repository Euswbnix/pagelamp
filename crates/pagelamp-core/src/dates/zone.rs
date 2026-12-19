//! Time zones with rules that stay current.
//!
//! Clock rules change every year, sometimes at a few weeks' notice (British Columbia, Alberta
//! and Manitoba stopped setting their clocks back in 2026). A table built into the program is
//! wrong from then on, and what PageLamp stores or tells an AI app no longer agrees with the
//! student's clock and the app's own screens, which follow the operating system. So the rules
//! are the operating system's own files where it has them (macOS, Linux), and otherwise the
//! table that comes with `jiff-tzdb` (Windows, a Linux without the files, a name the system
//! leaves out). That crate is all there is to update before a release. The order is the same for a
//! zone that a feed or Canvas names: on a system with old files it has the old rules too, so that
//! one name never has two sets of rules.
//!
//! `Tz` is the only named time zone in the workspace: don't add another crate's.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::sync::{LazyLock, Mutex, PoisonError};

use chrono::{
    Datelike, FixedOffset, MappedLocalTime, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone,
    Timelike,
};
use jiff::civil;
use jiff::tz::{AmbiguousOffset, TimeZone as Rules, TimeZoneDatabase};

/// An IANA time zone ("America/Toronto"), usable as a chrono `TimeZone`.
///
/// A value keeps the rules it was made with. A new one made after the system's files changed
/// has the new rules (within minutes, see `TimeZoneDatabase`), so an app that stays open
/// doesn't need a restart for them.
#[derive(Clone, Copy)]
pub struct Tz(&'static Zone);

struct Zone {
    name: String,
    rules: Rules,
}

/// Where a name is looked up: the operating system's files, then the bundled table. (Some
/// Linux systems leave old names like "US/Pacific" out of theirs; some have no files.)
static TABLES: LazyLock<[TimeZoneDatabase; 2]> =
    LazyLock::new(|| [TimeZoneDatabase::from_env(), TimeZoneDatabase::bundled()]);

/// Every zone asked for so far. They are never freed, which is what makes `Tz` a small `Copy`
/// value; there are about 600 names, and one is added again only when its rules change.
static ZONES: LazyLock<Mutex<HashMap<String, Tz>>> = LazyLock::new(Mutex::default);

/// Files in a system's zone folder that are no place's time zone.
const NOT_A_PLACE: [&str; 3] = ["Factory", "posixrules", "localtime"];

impl Tz {
    /// The zone's IANA name.
    pub fn name(self) -> &'static str {
        &self.0.name
    }

    fn named(name: &str) -> Option<Tz> {
        find(name, &*TABLES).map(|rules| Tz::kept(name, rules))
    }

    /// The one value for `name` with these rules.
    fn kept(name: &str, rules: Rules) -> Tz {
        let mut zones = ZONES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = zones.get(name)
            && known.0.rules == rules
        {
            return *known;
        }
        let name = name.to_string();
        let zone = Tz(Box::leak(Box::new(Zone {
            name: name.clone(),
            rules,
        })));
        zones.insert(name, zone);
        zone
    }

    fn at_instant(self, utc: &NaiveDateTime) -> ZoneOffset {
        let second = utc.and_utc().timestamp();
        // (chrono goes further than the year 9999 in both directions.)
        let instant = jiff::Timestamp::from_second(second).unwrap_or(if second < 0 {
            jiff::Timestamp::MIN
        } else {
            jiff::Timestamp::MAX
        });
        self.offset(self.0.rules.to_offset(instant))
    }

    fn offset(self, offset: jiff::tz::Offset) -> ZoneOffset {
        ZoneOffset {
            zone: self,
            fixed: FixedOffset::east_opt(offset.seconds()).unwrap_or(chrono::Utc.fix()),
        }
    }
}

/// The rules of the zone called exactly `name` in the first of `tables` that has it.
fn find(name: &str, tables: &[TimeZoneDatabase]) -> Option<Rules> {
    if NOT_A_PLACE.contains(&name) {
        return None;
    }
    tables
        .iter()
        .filter_map(|table| table.get(name).ok())
        .find(|rules| rules.iana_name() == Some(name))
}

/// A wall-clock time as the rules want it: whole seconds, within their range of years.
fn civil_time(local: &NaiveDateTime) -> civil::DateTime {
    let small = |n: u32| n as i8; // a month, a day, an hour, a minute or a second
    i16::try_from(local.year())
        .ok()
        .and_then(|year| {
            let (month, day) = (small(local.month()), small(local.day()));
            let (hour, minute, second) = (local.hour(), local.minute(), local.second());
            civil::DateTime::new(
                year,
                month,
                day,
                small(hour),
                small(minute),
                small(second),
                0,
            )
            .ok()
        })
        .unwrap_or(if local.year() < 0 {
            civil::DateTime::MIN
        } else {
            civil::DateTime::MAX
        })
}

impl TimeZone for Tz {
    type Offset = ZoneOffset;

    fn from_offset(offset: &ZoneOffset) -> Tz {
        offset.zone
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<ZoneOffset> {
        self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> MappedLocalTime<ZoneOffset> {
        let ambiguous = self.0.rules.to_ambiguous_timestamp(civil_time(local));
        match ambiguous.offset() {
            AmbiguousOffset::Unambiguous { offset } => MappedLocalTime::Single(self.offset(offset)),
            AmbiguousOffset::Fold { before, after } => {
                MappedLocalTime::Ambiguous(self.offset(before), self.offset(after))
            }
            AmbiguousOffset::Gap { .. } => MappedLocalTime::None,
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> ZoneOffset {
        self.at_instant(&utc.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> ZoneOffset {
        self.at_instant(utc)
    }
}

/// What a `Tz` is ahead of UTC at one moment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ZoneOffset {
    zone: Tz,
    fixed: FixedOffset,
}

impl Offset for ZoneOffset {
    fn fix(&self) -> FixedOffset {
        self.fixed
    }
}

impl fmt::Display for ZoneOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fixed.fmt(f)
    }
}

impl fmt::Debug for ZoneOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.fixed)
    }
}

/// Two zones are the same when their names are.
impl PartialEq for Tz {
    fn eq(&self, other: &Tz) -> bool {
        self.0.name == other.0.name
    }
}

impl Eq for Tz {}

impl fmt::Debug for Tz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.name)
    }
}

impl fmt::Display for Tz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.name)
    }
}

/// No time zone has this name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown time zone")]
pub struct UnknownZone;

impl FromStr for Tz {
    type Err = UnknownZone;

    fn from_str(name: &str) -> Result<Tz, UnknownZone> {
        Tz::named(name).ok_or(UnknownZone)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    /// A zone file for a zone that is always `hours` ahead of UTC (TZif version 2: an empty
    /// first block, then one type and its abbreviation, then the rule for all later times).
    fn write_zone(folder: &Path, name: &str, hours: i32) {
        let header = |types: u8, chars: u8| {
            let mut header = b"TZif2".to_vec();
            header.extend([0; 15]);
            for count in [0, 0, 0, 0, types, chars] {
                header.extend([0, 0, 0, count]);
            }
            header
        };
        let kind = |offset: i32| {
            let mut kind = offset.to_be_bytes().to_vec();
            kind.extend([0, 0]);
            kind.extend(b"LMT\0");
            kind
        };
        let mut file = header(1, 4);
        file.extend(kind(0));
        file.extend(header(1, 4));
        file.extend(kind(hours * 3600));
        file.extend(format!("\n<+00>{}\n", -hours).into_bytes());
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, file).unwrap();
    }

    fn hours(rules: &Rules) -> i32 {
        let instant: jiff::Timestamp = "2026-12-21T12:00:00Z".parse().unwrap();
        rules.to_offset(instant).seconds() / 3600
    }

    /// The system's own files come first, whatever is bundled; a name they leave out, or a
    /// system without any, takes the bundled table.
    #[test]
    fn the_systems_files_come_before_the_bundled_table() {
        let folder = tempfile::tempdir().unwrap();
        write_zone(folder.path(), "America/Vancouver", 3);
        write_zone(folder.path(), "right/America/Vancouver", 3);
        let system = TimeZoneDatabase::from_dir(folder.path()).unwrap();
        let bundled = TimeZoneDatabase::bundled();
        let found =
            |name: &str, tables: &[TimeZoneDatabase]| find(name, tables).map(|rules| hours(&rules));
        let both = [system, bundled.clone()];
        assert_eq!(found("America/Vancouver", &both), Some(3));
        assert_eq!(found("America/Toronto", &both), Some(-5));
        assert_eq!(found("right/America/Vancouver", &both), None);
        assert_eq!(found("Mars/Olympus_Mons", &both), None);
        let none = TimeZoneDatabase::none();
        assert_eq!(found("America/Vancouver", &[none, bundled]), Some(-7));
        // The lookup of a real name has the bundled table as its last resort.
        let last = format!("{:?}", TABLES.last().unwrap());
        assert_eq!(last, format!("{:?}", TimeZoneDatabase::bundled()));
    }

    /// The bundled table (Windows has no other) knows the rules of 2026.
    #[test]
    fn the_bundled_table_is_current() {
        let bundled = TimeZoneDatabase::bundled();
        for (name, winter) in [
            ("America/Vancouver", -7),
            ("America/Edmonton", -6),
            ("America/Winnipeg", -5),
            ("America/Toronto", -5),
            ("America/Halifax", -4),
        ] {
            assert_eq!(
                hours(&find(name, std::slice::from_ref(&bundled)).unwrap()),
                winter,
                "{name}"
            );
        }
    }

    /// The same name with the same rules is one value; changed rules make a new one, and the
    /// two still name the same zone.
    #[test]
    fn a_zone_is_made_once_for_its_rules() {
        let first: Tz = "America/Toronto".parse().unwrap();
        let second: Tz = "America/Toronto".parse().unwrap();
        assert!(std::ptr::eq(first.0, second.0));
        assert_eq!(first.name(), "America/Toronto");
        assert_eq!(
            format!("{first} {first:?}"),
            "America/Toronto America/Toronto"
        );
        assert_ne!(first, "America/Halifax".parse().unwrap());
        assert_eq!("Nowhere".parse::<Tz>(), Err(UnknownZone));

        let fixed = |hours| Rules::fixed(jiff::tz::offset(hours));
        let before = Tz::kept("Test/Changed", fixed(-8));
        let after = Tz::kept("Test/Changed", fixed(-7));
        let noon = "2026-12-21T12:00:00Z".parse::<chrono::DateTime<chrono::Utc>>();
        let noon = noon.unwrap();
        assert_eq!(
            noon.with_timezone(&before).to_rfc3339(),
            "2026-12-21T04:00:00-08:00"
        );
        assert_eq!(
            noon.with_timezone(&after).to_rfc3339(),
            "2026-12-21T05:00:00-07:00"
        );
        assert_eq!(before, after);
    }

    /// Years beyond what the rules cover don't fail: the first or last rule holds.
    #[test]
    fn dates_far_away_have_an_offset() {
        let toronto: Tz = "America/Toronto".parse().unwrap();
        for day in [NaiveDate::MIN, NaiveDate::MAX] {
            let noon = day.and_hms_opt(12, 0, 0).unwrap();
            assert_ne!(
                toronto
                    .offset_from_utc_datetime(&noon)
                    .fix()
                    .utc_minus_local(),
                0
            );
            assert!(toronto.from_local_datetime(&noon).single().is_some());
        }
    }
}
