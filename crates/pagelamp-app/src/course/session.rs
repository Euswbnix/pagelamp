//! "Apply these dates to my other courses this term" (docs/design/v0.3-course-calendar.md §14):
//! the other courses of a course's school session, copying the student's dates to some of them,
//! and putting them back exactly. Which courses share a session is core's rule alone
//! (`pagelamp_core::term::same_session`); a course without dates already borrows the session's
//! week 1 at read time, and copying makes the dates that course's own (High). A course with a
//! calendar in force gives the others that calendar (`Store::copy_calendar`: both parts, the
//! week numbers, the breaks, the exam period); one with plain dates gives its two dates.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{NaiveDate, Utc};
use pagelamp_core::calendar::CalendarInForce;
use pagelamp_core::model::{Course, TermAnchorSource};
use pagelamp_core::store::Store;
use pagelamp_core::term::{CONFIRMED_DATES_KEY, COPIED_DATES_KEY};
use pagelamp_core::views::{self, AsOf};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::set_dates_confirmed;
use crate::{App, AppError, AppErrorKind, Result};

/// The other courses of a course's session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCourses {
    /// The school's session code (e.g. "20269"); `None` when the course's code or name has
    /// none, and then `courses` is empty.
    pub session: Option<String>,
    /// The campus digit of the course's code; `None` when its code doesn't say (then no other
    /// course shares its session, and `courses` is empty).
    pub campus: Option<u8>,
    /// The other courses of the same session, section group and campus: removed ones left out,
    /// hidden ones in (`hidden`), the course itself not listed.
    pub courses: Vec<SessionCourse>,
    /// The course's calendar in force can't be copied, and `apply_course_dates_to` refuses it:
    /// it has no first day of classes, so it counts no weeks. No calendar PageLamp makes is
    /// like that (a reading without one is no proposal, the dates form asks for it); one
    /// written by something else can be. Any other calendar is copied whole.
    #[serde(default)]
    pub copy_refused: bool,
    /// The student's dates here start later than the term: the student joined late, or the course
    /// begins in a later week or in the second half of the year. The other courses began when the
    /// term did, so nothing is copied (`ApplySkipReason::StartsLate`).
    #[serde(default)]
    pub starts_late: bool,
    /// PageLamp doubts the course's calendar in force: when it was proposed, the course's
    /// materials put its weeks elsewhere or didn't show all of it, or a date it was read from is
    /// gone from the syllabus since. It counts weeks at Medium, and a copy made now does too,
    /// until the dates are saved in that course: say so before copying. (Not meant: recent
    /// materials for another week than the dates give, which the course's timeline notices at
    /// the moment. That passes, is said there only, and doesn't go along.)
    #[serde(default)]
    pub copy_in_doubt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCourse {
    pub course_id: String,
    pub name: String,
    pub code: Option<String>,
    pub hidden: bool,
    /// The student set dates in that course (dates from PageLamp 0.1 and copied ones included):
    /// applying replaces them, unless the course has a calendar of its own (`own_calendar`).
    pub own_dates: bool,
    /// Those dates as saved; both `None` without own dates. With a calendar, its own or a
    /// copied one, its span as mirrored there (the end can be the end of exams).
    pub student_start: Option<NaiveDate>,
    pub student_end: Option<NaiveDate>,
    /// It counts its weeks from a calendar of its own (accepted from its syllabus or saved with
    /// the dates form): applying leaves it alone (`ApplySkipReason::OwnCalendar`). A calendar
    /// copied from another course isn't its own until it is saved there: applying replaces it.
    pub own_calendar: bool,
    /// What counts the course's weeks now (lent dates included).
    pub week_one_monday: Option<NaiveDate>,
    pub anchor: TermAnchorSource,
}

/// Why `apply_course_dates_to` left a course alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplySkipReason {
    /// Not a course of the same session.
    NotSameSession,
    /// It is the course to copy from.
    FromCourse,
    /// The course to copy from has no dates of the student's.
    NoDates,
    /// The dates of the course to copy from start later than the term
    /// (`SessionCourses::starts_late`).
    StartsLate,
    /// The course to copy from has dates from PageLamp 0.1 the student never confirmed: saving
    /// them confirms them first.
    DatesNotConfirmed,
    /// It has a calendar of its own (accepted from its syllabus or saved with the dates form),
    /// which counts its weeks whatever its term dates say: the student changes it there.
    OwnCalendar,
    /// No such course, or it was removed.
    UnknownCourse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkippedCourse {
    /// The course as asked for (its id when it is known).
    pub course_id: String,
    pub reason: ApplySkipReason,
}

/// What a course had before `apply_course_dates_to` replaced it: `restore_course_dates` puts it
/// back exactly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReplacedDates {
    pub course_id: String,
    /// The student's dates before (both `None`: it had none).
    pub start: Option<NaiveDate>,
    pub end: Option<NaiveDate>,
    /// Those were dates from PageLamp 0.1 the student had never confirmed.
    pub legacy: bool,
    /// They were themselves copied from this course (its id).
    pub copied_from: Option<String>,
    /// The calendar the copy put out of force (an earlier copy, or the one made from the
    /// student's 0.1 dates), which comes back into force.
    #[serde(default)]
    pub calendar_id: Option<i64>,
    /// What the copy gave the course. An undo touches it only while it still holds exactly
    /// that; `None` (never from `apply_course_dates_to`) is left alone.
    #[serde(default)]
    pub given: Option<GivenDates>,
}

/// What `apply_course_dates_to` gave a course (`ReplacedDates::given`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GivenDates {
    /// The course they came from (its id).
    pub from: String,
    /// Plain dates: the first and last day of classes given.
    pub start: Option<NaiveDate>,
    pub end: Option<NaiveDate>,
    /// A whole calendar: the copy's id (then `start` and `end` are `None`).
    pub calendar_id: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApplyDatesReport {
    /// The courses that now have the dates (ids).
    pub applied: Vec<String>,
    pub skipped: Vec<SkippedCourse>,
    /// One per applied course, for undo (`restore_course_dates`).
    pub replaced: Vec<ReplacedDates>,
}

/// Why a copy from a calendar that counts no weeks is refused.
const COPY_REFUSED: &str = "This course's calendar has no first day of classes, so it can't be \
    copied: set its dates first.";

/// Whether a calendar can be copied (`SessionCourses::copy_refused`).
fn can_copy(in_force: &CalendarInForce) -> bool {
    !in_force.calendar.segments.is_empty()
}

/// `SessionCourses::starts_late`: the same dates lend the session no start either
/// (`pagelamp_core::term::same_session::donor`).
fn starts_late(store: &Store, course: &Course, has_calendar: bool) -> pagelamp_core::Result<bool> {
    let dates = store.course_term_data(&course.id)?.unwrap_or_default();
    if !has_calendar && dates.user_term_start.is_none() {
        return Ok(false);
    }
    views::starts_late(store, course, AsOf::now_local())
}

/// Whether a copy of the course's calendar in force is one to check: PageLamp doubts it, or it
/// may miss a reading week of the school's.
fn copies_doubt(
    store: &Store,
    course: &Course,
    in_force: Option<&CalendarInForce>,
) -> pagelamp_core::Result<bool> {
    let Some(in_force) = in_force else {
        return Ok(false);
    };
    Ok(in_force.in_doubt() || views::calendar_may_miss_a_break(store, course, AsOf::now_local())?)
}

impl App {
    /// The other courses of `course`'s session (code, name or id), each with the dates it
    /// counts its weeks from now, for "apply these dates to my other courses this term".
    pub fn session_courses(&self, course: &str) -> Result<SessionCourses> {
        let store = self.read_store()?;
        let course = store.resolve_course_with(course, true)?;
        let view = views::session_courses(&store, &course, AsOf::now_local())?;
        let mut courses = Vec::with_capacity(view.courses.len());
        for other in view.courses {
            courses.push(SessionCourse {
                own_dates: other.student_start.is_some() || other.student_end.is_some(),
                own_calendar: has_own_calendar(&store, &other.course.id)?,
                course_id: other.course.id,
                name: other.course.name,
                code: other.course.code,
                hidden: other.course.hidden,
                student_start: other.student_start,
                student_end: other.student_end,
                week_one_monday: other.term.week_one_monday,
                anchor: other.term.anchor,
            });
        }
        let in_force = views::calendar_of(&store, &course.id)?;
        let copy_refused = in_force.as_ref().is_some_and(|c| !can_copy(c));
        let starts_late = !copy_refused && starts_late(&store, &course, in_force.is_some())?;
        let copy_in_doubt = !copy_refused && copies_doubt(&store, &course, in_force.as_ref())?;
        Ok(SessionCourses {
            session: view.session,
            campus: view.campus,
            courses,
            copy_refused,
            starts_late,
            copy_in_doubt,
        })
    }

    /// Copy the student's dates of `from` to each course of `to` (codes, names or ids) of the
    /// same session, as that course's own confirmed dates, replacing any it had. With a calendar
    /// in force, `from` gives that calendar: its parts with their week numbers, its breaks and
    /// its exam period, without quotes, labels or a model's name (`Store::copy_calendar`), and
    /// at Medium when PageLamp doubts it (`SessionCourses::copy_in_doubt`). With plain
    /// dates it gives its first and last day of classes; only confirmed ones are copied (0.1
    /// dates the student never confirmed are refused: saving them first confirms them). Dates that
    /// start later than the term stay in their course (`SessionCourses::starts_late`). A course
    /// with a calendar of its own is skipped; a copied calendar isn't one, and is replaced. A
    /// course named twice gets the dates once. Each copy remembers where it came from until the
    /// course's own dates are saved again. One transaction; the report says what was skipped and
    /// what was replaced (undo: `restore_course_dates`). A calendar in force without a first day
    /// of classes is refused, and nothing is written.
    pub fn apply_course_dates_to(&self, from: &str, to: Vec<String>) -> Result<ApplyDatesReport> {
        let store = self.write_store()?;
        let from = store.resolve_course_with(from, true)?;
        let session: BTreeSet<String> = views::session_courses(&store, &from, AsOf::now_local())?
            .courses
            .into_iter()
            .map(|other| other.course.id)
            .collect();
        let source_calendar = views::calendar_of(&store, &from.id)?;
        if source_calendar
            .as_ref()
            .is_some_and(|in_force| !can_copy(in_force))
        {
            return Err(AppError::new(AppErrorKind::Invalid, COPY_REFUSED));
        }
        let in_doubt = copies_doubt(&store, &from, source_calendar.as_ref())?;
        let dates = store.course_term_data(&from.id)?.unwrap_or_default();
        let (start, end) = (dates.user_term_start, dates.user_term_end);
        let late = starts_late(&store, &from, source_calendar.is_some())?;
        let now = Utc::now();
        Ok(store.in_transaction(|store| {
            let confirmed = confirmed_courses(store)?;
            let mut copied = copied_courses(store)?;
            let mut report = ApplyDatesReport::default();
            let mut seen = BTreeSet::new();
            for asked in to {
                let target = match store.resolve_course_with(&asked, true) {
                    Ok(course) => course,
                    Err(pagelamp_core::Error::NotFound(_)) => {
                        report.skipped.push(SkippedCourse {
                            course_id: asked,
                            reason: ApplySkipReason::UnknownCourse,
                        });
                        continue;
                    }
                    Err(err) => return Err(err),
                };
                if !seen.insert(target.id.clone()) {
                    continue;
                }
                let reason = if target.id == from.id {
                    Some(ApplySkipReason::FromCourse)
                } else if !session.contains(&target.id) {
                    Some(ApplySkipReason::NotSameSession)
                } else if source_calendar.is_none() && start.is_none() && end.is_none() {
                    Some(ApplySkipReason::NoDates)
                } else if late {
                    Some(ApplySkipReason::StartsLate)
                } else if source_calendar.is_none() && !confirmed.contains(&from.id) {
                    // An accepted or saved calendar is the student's own.
                    Some(ApplySkipReason::DatesNotConfirmed)
                } else if has_own_calendar(store, &target.id)? {
                    Some(ApplySkipReason::OwnCalendar)
                } else {
                    None
                };
                if let Some(reason) = reason {
                    report.skipped.push(SkippedCourse {
                        course_id: target.id,
                        reason,
                    });
                    continue;
                }
                let before = store.course_term_data(&target.id)?.unwrap_or_default();
                let had_dates = before.user_term_start.is_some() || before.user_term_end.is_some();
                let mut given = GivenDates {
                    from: from.id.clone(),
                    start: None,
                    end: None,
                    calendar_id: None,
                };
                let calendar_id = match &source_calendar {
                    Some(in_force) => {
                        let copy = store.copy_calendar(&target.id, in_force, in_doubt, now)?;
                        given.calendar_id = Some(copy.id);
                        copy.replaced
                    }
                    None => {
                        let ended = store.end_copied_calendar(&target.id, now)?;
                        store.set_course_term(&target.id, start, end)?;
                        (given.start, given.end) = (start, end);
                        ended
                    }
                };
                set_dates_confirmed(store, &target.id, true)?;
                let earlier = copied.insert(target.id.clone(), from.id.clone());
                report.replaced.push(ReplacedDates {
                    course_id: target.id.clone(),
                    start: before.user_term_start,
                    end: before.user_term_end,
                    legacy: had_dates && !confirmed.contains(&target.id),
                    copied_from: earlier,
                    calendar_id,
                    given: Some(given),
                });
                report.applied.push(target.id);
            }
            if !report.applied.is_empty() {
                store.set_setting(COPIED_DATES_KEY, &copied)?;
            }
            Ok(report)
        })?)
    }

    /// Undo `apply_course_dates_to`: each course gets back the dates it had (the calendar the
    /// copy put out of force included), confirmed or not as before, and where they had been
    /// copied from, if anywhere. Only a course that still holds that copy (`ReplacedDates::given`)
    /// is touched: one whose dates were saved, cleared, accepted or copied again since keeps
    /// them, and so does one that was removed since (gone, or waiting to be purged) or whose
    /// earlier calendar is no longer kept. Returns the courses put back (ids). One transaction.
    pub fn restore_course_dates(&self, replaced: Vec<ReplacedDates>) -> Result<Vec<String>> {
        let store = self.write_store()?;
        Ok(store.in_transaction(|store| {
            let mut copied = copied_courses(store)?;
            let mut restored = Vec::new();
            for dates in &replaced {
                let Some(given) = &dates.given else {
                    continue;
                };
                if store.get_course(&dates.course_id)?.is_none()
                    || store.tombstone(&dates.course_id)?.is_some()
                    || !holds_copied_dates(store, &copied, &dates.course_id, given)?
                    || !store.undo_calendar_copy(
                        &dates.course_id,
                        given.calendar_id,
                        dates.calendar_id,
                    )?
                {
                    continue;
                }
                store.set_course_term(&dates.course_id, dates.start, dates.end)?;
                let has_dates = dates.start.is_some() || dates.end.is_some();
                set_dates_confirmed(store, &dates.course_id, has_dates && !dates.legacy)?;
                // The earlier "copied from", while that course is still there.
                match &dates.copied_from {
                    Some(from) if store.get_course(from)?.is_some() => {
                        copied.insert(dates.course_id.clone(), from.clone())
                    }
                    _ => copied.remove(&dates.course_id),
                };
                restored.push(dates.course_id.clone());
            }
            if !restored.is_empty() {
                store.set_setting(COPIED_DATES_KEY, &copied)?;
            }
            Ok(restored)
        })?)
    }
}

/// Whether the course's plain dates are still those `given` ones: its "copied from" line, which
/// any save or clear there ends, names the same course, and the dates are the same. A copied
/// calendar is known by its id (`Store::undo_calendar_copy`).
fn holds_copied_dates(
    store: &Store,
    copied: &BTreeMap<String, String>,
    course_id: &str,
    given: &GivenDates,
) -> pagelamp_core::Result<bool> {
    if given.calendar_id.is_some() {
        return Ok(true);
    }
    let dates = store.course_term_data(course_id)?.unwrap_or_default();
    Ok(copied.get(course_id) == Some(&given.from)
        && (dates.user_term_start, dates.user_term_end) == (given.start, given.end))
}

fn confirmed_courses(store: &Store) -> pagelamp_core::Result<BTreeSet<String>> {
    Ok(store
        .setting_or_absent::<BTreeSet<String>>(CONFIRMED_DATES_KEY)?
        .unwrap_or_default())
}

fn copied_courses(store: &Store) -> pagelamp_core::Result<BTreeMap<String, String>> {
    Ok(store
        .setting_or_absent::<BTreeMap<String, String>>(COPIED_DATES_KEY)?
        .unwrap_or_default())
}

/// Whether a calendar of the course's own counts its weeks (`SessionCourse::own_calendar`): one
/// in force that isn't a copy of another course's.
fn has_own_calendar(store: &Store, course_id: &str) -> pagelamp_core::Result<bool> {
    Ok(views::calendar_of(store, course_id)?.is_some()
        && store.copied_calendar(course_id)?.is_none())
}

/// The course's own dates were saved or cleared: they are no longer copied ones. A copied
/// calendar still in force (plain term dates were saved) goes out of force, so that the dates
/// just saved count.
pub(crate) fn forget_copied(store: &Store, course_id: &str) -> pagelamp_core::Result<()> {
    store.end_copied_calendar(course_id, Utc::now())?;
    let mut copied = copied_courses(store)?;
    if copied.remove(course_id).is_some() {
        store.set_setting(COPIED_DATES_KEY, &copied)?;
    }
    Ok(())
}
