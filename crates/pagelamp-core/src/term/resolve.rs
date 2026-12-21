//! Which dates count a course's weeks (docs/design/v0.3-course-calendar.md §6.2–§6.4).
//!
//! Sources, in priority order (the first usable one is the anchor):
//! 1. the student's dates (`user_term_*`; `Legacy` until confirmed in 0.3, see
//!    `CONFIRMED_DATES_KEY`), always used; a legacy end is dropped when start → end fails a
//!    plausibility check;
//! 2. the LMS course's own dates, 3. the LMS term, 4. the folder's dates, when plausible;
//! 5. the school's published calendar (`institution`; UofT, where the session hint applies);
//!    then the dates another course of the same session lends (`same_session`), only where
//!    this course has no dates of its own and its own Medium fit doesn't say otherwise;
//! 6. week 1 fitted from the professor's week-numbered materials (`fit`).
//!
//! Plausibility (§6.3): a span is not used when it starts after it ends, is longer than 26
//! weeks (36 with full-year evidence), shorter than 4 weeks, starts more than 28 days before
//! the course's first activity, or starts more than 14 days before the session window. Only
//! the end is not used when it lies more than 28 days after the window, or, for a full-year
//! section, more than 28 days before its end: the school calendar's last class replaces it
//! where that has the session, else the window's end.
//!
//! Lower sources that put week 1 at least 7 days away from the anchor are noted; the anchor's
//! confidence then drops one level unless the student confirmed it.

use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;

use super::evidence::{EvidenceCode, EvidenceItem};
use super::fit::{self, Numbering, Observation};
use super::institution::{self, InstitutionCalendar, InstitutionTerm, OwnDates};
use super::same_session::{DonorKind, Lend, LentDates, week_one_of};
use super::session::{SessionHint, session_hint};
use super::{
    CalendarOrigin, CalendarStatus, DateSpan, RejectReason, RejectedDates, TeachingSegment,
    TermAnchorSource, TermResolution,
};
use crate::calendar::CalendarInForce;
use crate::dates::{
    Tz, add_days, course_date, days_between, monday_of, time_zone, week_one_monday,
};
use crate::model::{Confidence, Course, CourseTermData, Event, Material, Module};

/// Longest plausible teaching term, in days (26 weeks).
pub const MAX_TERM_DAYS: i64 = 182;
/// Longest plausible term with full-year evidence (36 weeks).
pub const MAX_YEAR_TERM_DAYS: i64 = 252;
/// Shortest plausible term (4 weeks).
pub const MIN_TERM_DAYS: i64 = 28;
/// A start this long before the first activity is an enrollment window, not a term.
pub const MAX_DAYS_BEFORE_ACTIVITY: i64 = 28;
/// A start this long before the session window is not this session's.
pub const MAX_DAYS_BEFORE_WINDOW: i64 = 14;
/// An end this far outside the session window is replaced by the window end.
pub const MAX_END_DAYS_OUTSIDE_WINDOW: i64 = 28;
/// Without an outer frame, the fit accepts week-1 Mondays within this many days of today.
const FALLBACK_FRAME_DAYS: i64 = 240;
/// Another source this far from the anchor's week 1 "disagrees".
const DISAGREE_DAYS: i64 = 7;

/// A full-year term name: "Full Year 2026-27", "Fall/Winter".
static FULL_YEAR_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)full[- ]?year|fall\s*/\s*winter").expect("valid regex"));

/// Everything the resolver reads about one course (all of it from the store).
#[derive(Clone, Copy)]
pub struct TermInput<'a> {
    /// The machine's time zone, for courses without their own (folder courses, Canvas rows
    /// synced before schema 3) and for the day of an event, which is the student's. None → UTC.
    pub fallback_tz: Option<Tz>,
    pub course: &'a Course,
    pub data: &'a CourseTermData,
    /// The course is in the `CONFIRMED_DATES_KEY` list.
    pub dates_confirmed: bool,
    /// The course's accepted calendar (schema v4), which outranks everything else.
    pub calendar: Option<&'a CalendarInForce>,
    pub modules: &'a [Module],
    pub materials: &'a [Material],
    pub events: &'a [Event],
    pub today: NaiveDate,
    /// The school's calendar to use (§6.4 anchor 5); `None`: the one shipped with PageLamp.
    pub institution: Option<&'a InstitutionCalendar>,
    /// What the other courses of the same session lend (`same_session`). `None` outside a
    /// session, and in the views' first pass, which works every course out alone.
    pub same_session: Option<&'a Lend>,
    /// The course the student's dates here were copied from ("apply to my other courses"), its
    /// code or name, while they are still the copied ones.
    pub copied_from: Option<&'a str>,
}

impl TermInput<'_> {
    /// The course's time zone; for a folder course the machine's (None → UTC dates). A Canvas
    /// course without a zone keeps UTC: its LMS dates were stored as UTC dates, and one course
    /// uses one zone everywhere (§6.1).
    pub fn time_zone(&self) -> Option<Tz> {
        let canvas = self.course.source_id.starts_with("canvas:");
        self.data
            .lms
            .time_zone
            .as_deref()
            .and_then(time_zone)
            .or(self.fallback_tz.filter(|_| !canvas))
    }

    /// The time zone an event's day is taken in: the student's. A date without a time is
    /// stored as the end of that day on their clock (`AsOf::end_of_day`), and the deadline
    /// lists show events on it too. (The course's, when the student's isn't known.)
    pub fn event_time_zone(&self) -> Option<Tz> {
        self.fallback_tz.or_else(|| self.time_zone())
    }
}

/// The resolver's result: the public `TermResolution` plus what the timeline and the lifecycle
/// need from the same pass.
#[derive(Clone, Debug)]
pub struct ResolvedTerm {
    pub resolution: TermResolution,
    /// The course's time zone (`TermInput::time_zone`).
    pub tz: Option<Tz>,
    /// The one an event's day is taken in (`TermInput::event_time_zone`).
    pub event_tz: Option<Tz>,
    pub session: Option<SessionHint>,
    /// Full-year evidence (Y section, or a full-year term name).
    pub full_year: bool,
    /// The anchor's end was replaced by the session window end.
    pub end_clipped: bool,
    /// The anchor had no end of its own and took the school calendar's.
    pub school_end: bool,
    /// The school's end of exams, when the last class in force is around the school's own: the
    /// student's, the LMS's and the folder's dates name no exams (lifecycle rule 2).
    pub school_exams_end: Option<NaiveDate>,
    /// The professor's numbers after a break, or in the second half, aren't settled yet
    /// (`fit::follow_numbering`): the week shown is never High.
    pub numbering_open: bool,
    /// The breaks are known: the count follows the school's calendar, even where no break of it
    /// lies in the course's dates.
    pub breaks_known: bool,
    /// The course's own dates start in the second half of a full-year course, or in a week the
    /// professor gives a later number: they don't say when the session's week 1 is.
    pub joined_late: bool,
    /// The dates in force have no end, but another source's end soon after the student's own
    /// start may be the course's: after it, the dates say nothing.
    pub doubtful_end: Option<(TermAnchorSource, NaiveDate)>,
    /// The first plausible, unclipped end of the LMS or folder dates (lifecycle rule 2), with
    /// its source, whether or not those dates are the anchor.
    pub plausible_end: Option<(TermAnchorSource, NaiveDate)>,
    /// Earliest and latest activity on or before today (materials, unlocks, events).
    pub first_activity: Option<NaiveDate>,
    pub last_activity: Option<NaiveDate>,
    /// The last day of classes the student gave (their calendar or their own term end), for
    /// the lifecycle's rule 2; None when the end came from elsewhere.
    pub student_last_class: Option<NaiveDate>,
    /// Accepted when a calendar is in force.
    pub calendar: CalendarStatus,
    /// The school's dates for this course's session and campus, whether or not they are the
    /// anchor (a calendar proposal's V8 check compares its reading weeks).
    pub institution: Option<InstitutionTerm>,
    /// Non-bulk per-day week observations (§6.5), oldest first.
    pub(crate) observations: Vec<Observation>,
    /// Week 1 fitted from the professor's materials, whether or not it is the anchor.
    pub(crate) fitted: Option<fit::Fit>,
    /// The LMS course's own start, when plausible (a calendar proposal's V8 check).
    pub plausible_lms_start: Option<NaiveDate>,
    pub notes_week: Option<u32>,
    /// Evidence about the dates, in order.
    pub evidence: Vec<EvidenceItem>,
    /// The English lines worth showing in `CourseTimeline.evidence` (not every item has one:
    /// the dates used are implied by the week line).
    pub english: Vec<String>,
}

/// A source's dates, before plausibility checks.
#[derive(Clone, Debug)]
struct Offer {
    source: TermAnchorSource,
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
}

/// A usable anchor.
#[derive(Clone, Debug)]
struct Anchor {
    source: TermAnchorSource,
    start: NaiveDate,
    end: Option<NaiveDate>,
    confidence: Confidence,
    origin: Option<CalendarOrigin>,
    end_clipped: bool,
    /// For the fit: how many weeks' materials agree.
    fit_weeks: Option<usize>,
}

/// What a plausibility check says about a span.
enum Verdict {
    Use {
        end: Option<NaiveDate>,
        /// The end was replaced: (the original end, why).
        clipped: Option<(NaiveDate, RejectReason)>,
    },
    Reject(RejectReason),
}

struct Context<'a> {
    first_activity: Option<NaiveDate>,
    session: Option<&'a SessionHint>,
    full_year: bool,
}

pub fn resolve_term(input: &TermInput<'_>) -> ResolvedTerm {
    let tz = input.time_zone();
    let data = input.data;
    let lms = &data.lms;
    let session = session_hint(input.course, data.institution.as_deref());
    let full_year = session.as_ref().is_some_and(|s| s.full_year)
        || lms
            .term_name
            .as_deref()
            .is_some_and(|name| FULL_YEAR_NAME.is_match(name));
    let (first_activity, last_activity) = activity(input, tz);
    let folder_missing = input.course.folder_not_found();
    let ctx = Context {
        // (The materials of a missing folder are gone: what is left isn't the first. But an
        // event long after the folder's dates says that they are another year's.)
        first_activity: first_activity.filter(|first| {
            let after = |end| days_between(end, *first) > MAX_DAYS_BEFORE_ACTIVITY;
            !folder_missing || input.data.synced_term_end.is_some_and(after)
        }),
        session: session.as_ref(),
        full_year,
    };
    let mut evidence = Vec::new();
    let mut english = Vec::new();
    let mut not_used = Vec::new();

    // The LMS term, raw; Canvas rows synced before schema 3 only have the merged dates.
    let is_canvas = input.course.source_id.starts_with("canvas:");
    let has_lms_facts = lms.term_start.is_some()
        || lms.term_end.is_some()
        || lms.course_start.is_some()
        || lms.course_end.is_some();
    let (lms_term_start, lms_term_end) = if has_lms_facts {
        (lms.term_start, lms.term_end)
    } else if is_canvas {
        (data.synced_term_start, data.synced_term_end)
    } else {
        (None, None)
    };

    // Outer frame: the LMS term, or the folder's own dates (plausible or not) ∪ the session
    // window.
    let own_term = if is_canvas || has_lms_facts {
        (lms_term_start, lms_term_end)
    } else {
        (data.synced_term_start, data.synced_term_end)
    };
    let term_span = match own_term {
        (Some(start), Some(end)) if start <= end => Some(DateSpan { start, end }),
        _ => None,
    };
    let outer_frame = union(term_span, session.as_ref().map(|s| s.window));
    if let Some(session) = &session {
        let item = EvidenceItem::new(EvidenceCode::SessionWindow)
            .text("session", &session.session)
            .opt_text("section", session.section.map(String::from).as_deref())
            .date("start", session.window.start)
            .date("end", session.window.end);
        evidence.push(item);
    }

    // Offers from the LMS and the folder, in priority order.
    let mut offers = Vec::new();
    if is_canvas {
        if has_lms_facts {
            offers.push(Offer {
                source: TermAnchorSource::LmsCourseDates,
                start: lms.course_start,
                end: lms.course_end,
            });
        }
        offers.push(Offer {
            source: TermAnchorSource::LmsTerm,
            start: lms_term_start,
            end: lms_term_end,
        });
    } else {
        offers.push(Offer {
            source: TermAnchorSource::FolderConfig,
            start: data.synced_term_start,
            end: data.synced_term_end,
        });
    }
    let mut plausible: Vec<Anchor> = Vec::new();
    for offer in &offers {
        let Some(start) = offer.start else { continue };
        match check(start, offer.end, &ctx) {
            Verdict::Use { end, clipped } => {
                if let Some((original, reason)) = clipped {
                    not_used.push(RejectedDates {
                        source: offer.source,
                        start: None,
                        end: Some(original),
                        reason,
                        end_only: true,
                    });
                }
                plausible.push(Anchor {
                    source: offer.source,
                    start,
                    end,
                    confidence: Confidence::Medium,
                    origin: None,
                    end_clipped: clipped.is_some(),
                    fit_weeks: None,
                });
            }
            Verdict::Reject(reason) => not_used.push(RejectedDates {
                source: offer.source,
                start: Some(start),
                end: offer.end,
                reason,
                end_only: false,
            }),
        }
    }

    // The school's published calendar (§6.4 anchor 5), below the LMS and folder dates.
    let school = input.institution.unwrap_or_else(|| institution::shipped());
    let school_term = session.as_ref().and_then(|hint| school.term(hint));
    if let Some(term) = &school_term {
        plausible.push(Anchor {
            source: TermAnchorSource::InstitutionCalendar,
            start: term.first_class(),
            end: term.last_class(),
            confidence: Confidence::Medium,
            origin: None,
            end_clipped: false,
            fit_weeks: None,
        });
    } else if let Some(hint) = &session
        && hint.campus.is_some()
        && !school.years.is_empty()
    {
        // The file has other years (or campuses) but not this one: the window bounds it.
        evidence.push(
            EvidenceItem::new(EvidenceCode::InstitutionCalendarMissing)
                .text("session", &hint.session),
        );
    }

    // The fit from the professor's materials.
    let observations = fit::observations(input.modules, input.materials, tz, input.today);
    let frame = outer_frame.unwrap_or(DateSpan {
        start: add_days(input.today, -FALLBACK_FRAME_DAYS),
        end: add_days(input.today, FALLBACK_FRAME_DAYS),
    });
    // Week-1 Mondays are checked against the frame from its own week's Monday (a frame that
    // starts on a Tuesday must still admit that week).
    let frame = DateSpan {
        start: monday_of(frame.start),
        end: frame.end,
    };
    let fitted = fit::fit(&observations, frame);
    if let Some(fitted) = fitted {
        plausible.push(Anchor {
            source: TermAnchorSource::PublishedWeekLabels,
            start: fitted.monday,
            end: None,
            confidence: fitted.confidence,
            origin: None,
            end_clipped: false,
            fit_weeks: Some(fitted.weeks),
        });
    }

    // The student's dates come first.
    let origin = if input.dates_confirmed {
        CalendarOrigin::User
    } else {
        CalendarOrigin::Legacy
    };
    let student = match input.calendar {
        Some(in_force) => calendar_anchor(in_force),
        None => student_anchor(data, origin, &ctx, &mut not_used),
    };

    // What another course of the same session lends (§6.4, between 5 and 6): only where this
    // course has no dates of its own, and its own Medium fit doesn't put week 1 elsewhere (a
    // Medium fit always beats dates lent from module unlocks). A course that keeps its own
    // notes a lender that disagrees, naming what its own week 1 comes from; nothing else
    // changes. Lent dates pass the checks of §6.3 for their shape and the session window (not
    // this course's first activity: a course that posts late still keeps its session's weeks):
    // an implausible end lends the start alone, an implausible start nothing, either noted.
    let lent: Option<&LentDates> = input.same_session.and_then(Lend::dates);
    // Where this course's own week 1 is: a calendar may number its first week otherwise.
    let own_first_week = match (&student, input.calendar) {
        (Some(_), Some(in_force)) => in_force
            .calendar
            .segments
            .first()
            .map_or(1, |s| s.first_week_number),
        _ => 1,
    };
    let own_dated = student.is_some()
        || plausible
            .iter()
            .any(|a| a.source != TermAnchorSource::PublishedWeekLabels);
    let mut lent_exams_end = None;
    // The lender's end as this course uses it (checked, maybe replaced by the window's end).
    let mut lent_end = None;
    if let Some(lent) = lent {
        let own = student.as_ref().or_else(|| plausible.first());
        let far = |start: NaiveDate| {
            days_between(week_one_monday(start), lent.monday()).abs() >= DISAGREE_DAYS
        };
        let fit_beats = own.is_some_and(|fit| {
            fit.source == TermAnchorSource::PublishedWeekLabels
                && fit.confidence == Confidence::Medium
                && (lent.kind == DonorKind::ModuleUnlocks || far(fit.start))
        });
        if own_dated || fit_beats {
            if let Some(item) = own.and_then(|own| disagreement(own, own_first_week, lent)) {
                english.push(item.english());
                evidence.push(item);
            }
        } else {
            let lent_ctx = Context {
                first_activity: None,
                session: ctx.session,
                full_year: ctx.full_year,
            };
            let usable = match check(lent.start, lent.end, &lent_ctx) {
                Verdict::Use { end, clipped } => {
                    if let Some((original, reason)) = clipped {
                        not_used.push(RejectedDates {
                            source: TermAnchorSource::SameSession,
                            start: None,
                            end: Some(original),
                            reason,
                            end_only: true,
                        });
                    }
                    Some((end, clipped.is_some()))
                }
                Verdict::Reject(reason) => {
                    // Only the end may be at fault: then the start still lends.
                    let start_alone = lent.end.is_some()
                        && matches!(check(lent.start, None, &lent_ctx), Verdict::Use { .. });
                    not_used.push(RejectedDates {
                        source: TermAnchorSource::SameSession,
                        start: (!start_alone).then_some(lent.start),
                        end: lent.end,
                        reason,
                        end_only: start_alone,
                    });
                    start_alone.then_some((None, false))
                }
            };
            if let Some((end, end_changed)) = usable {
                lent_end = end;
                // Below the school's calendar, above the fit (which then cross-checks it).
                let at = plausible
                    .iter()
                    .position(|a| a.source == TermAnchorSource::PublishedWeekLabels)
                    .unwrap_or(plausible.len());
                plausible.insert(
                    at,
                    Anchor {
                        source: TermAnchorSource::SameSession,
                        start: lent.start,
                        end,
                        confidence: lent.confidence(),
                        origin: None,
                        end_clipped: end_changed,
                        fit_weeks: None,
                    },
                );
                lent_exams_end = lent.exams_end.filter(|_| !end_changed && end.is_some());
            }
        }
    } else if let Some(Lend::Unlent { session }) = input.same_session {
        // A course without dates of its own hears why nothing is lent.
        if !own_dated {
            let item = EvidenceItem::new(EvidenceCode::SameSessionUnlent).text("session", session);
            english.push(item.english());
            evidence.push(item);
        }
    } else if let Some(Lend::Split { session, lenders }) = input.same_session {
        // Every course of the session hears it: a course with dates of its own (the
        // disagreeing lenders among them) by the lenders that put week 1 elsewhere, any other
        // by the split itself.
        let own = student
            .as_ref()
            .or_else(|| plausible.first())
            .filter(|_| own_dated);
        let items: Vec<EvidenceItem> = match own {
            Some(own) => lenders
                .iter()
                .filter_map(|lent| disagreement(own, own_first_week, lent))
                .collect(),
            None => {
                vec![EvidenceItem::new(EvidenceCode::SameSessionSplit).text("session", session)]
            }
        };
        for item in items {
            english.push(item.english());
            evidence.push(item);
        }
    }
    let names = AnchorNames {
        term_name: lms.term_name.as_deref(),
        session: session.as_ref(),
        lent,
        lent_end,
    };

    let lower_index = usize::from(student.is_none());
    let mut anchor = match (student, plausible.first()) {
        (Some(student), _) => Some(student),
        (None, Some(first)) => Some(first.clone()),
        (None, None) => None,
    };

    // The end the anchor's own source states, for the line that names its dates (one that was
    // replaced has a line of its own).
    let mut stated_end = anchor
        .as_ref()
        .filter(|anchor| !anchor.end_clipped)
        .and_then(|anchor| anchor.end);
    // A student end alone replaces only the end of the anchor below.
    let mut student_end = input.calendar.is_none()
        && data.user_term_end.is_some()
        && anchor.as_ref().is_some_and(|anchor| {
            anchor.source == TermAnchorSource::StudentConfirmed && anchor.end == data.user_term_end
        });
    if input.calendar.is_none()
        && data.user_term_start.is_none()
        && let (Some(end), Some(anchor)) = (data.user_term_end, anchor.as_mut())
        && end >= anchor.start
    {
        anchor.end = Some(end);
        anchor.end_clipped = false;
        student_end = true;
        // (The school's calendar does state its own end; its line has no form without one.)
        if anchor.source != TermAnchorSource::InstitutionCalendar {
            stated_end = None;
        }
        evidence.push(EvidenceItem::new(EvidenceCode::StudentEndUsed).date("end", end));
    }
    // A student start without an end borrows a plausible end from below (a calendar's segments
    // say what they mean): a term's, at least 28 days later, or the school's, however close. It
    // is the school's, too, where the other one lies after the school's last class (a site open
    // to the end of the month). An LMS course or a folder without an end takes the school's only,
    // and so does one whose end was replaced by the session window's.
    let mut school_end = false;
    if let Some(anchor) = anchor.as_mut()
        && input.calendar.is_none()
        && (anchor.end.is_none() || anchor.end_clipped)
    {
        let student = anchor.source == TermAnchorSource::StudentConfirmed;
        let usable = |lower: &&Anchor| match (lower.source, lower.end) {
            (source, _) if source == anchor.source => false,
            (TermAnchorSource::InstitutionCalendar, Some(end)) => anchor.start <= end,
            (_, Some(end)) => student && end_reaches(lower, end, anchor),
            (_, None) => false,
        };
        let lower = plausible
            .iter()
            .filter(|lower| !lower.end_clipped)
            .find(usable)
            .or_else(|| plausible.iter().find(usable));
        let school = plausible
            .iter()
            .find(|lower| lower.source == TermAnchorSource::InstitutionCalendar)
            .filter(usable);
        let lower = match (lower, school) {
            (Some(lower), Some(school)) if lower.end > school.end => Some(school),
            (lower, _) => lower,
        };
        if let Some(lower) = lower {
            school_end = lower.source == TermAnchorSource::InstitutionCalendar;
            if school_end && week_one_monday(lower.start) == week_one_monday(anchor.start) {
                evidence.push(anchor_item(lower, &names));
            } else if !lower.end_clipped {
                evidence.push(
                    EvidenceItem::new(EvidenceCode::LastClassFrom)
                        .source(lower.source)
                        .opt_date("end", lower.end),
                );
            }
            anchor.end = lower.end;
            anchor.end_clipped = lower.end_clipped;
        }
    }

    // Nothing to borrow, but a term that had been running for weeks when the student started ends
    // soon after that day: the course may end with it, so nothing is counted beyond.
    let mut doubtful_end = None;
    if let Some(anchor) = anchor.as_ref().filter(|anchor| {
        anchor.end.is_none() && anchor.source == TermAnchorSource::StudentConfirmed
    }) && input.calendar.is_none()
        && let Some((lower, end)) = plausible
            .iter()
            .filter(|lower| !lower.end_clipped)
            .filter(|lower| days_between(lower.start, anchor.start) >= MIN_TERM_DAYS)
            .filter_map(|lower| Some((lower, lower.end?)))
            .find(|(_, end)| *end >= anchor.start)
    {
        doubtful_end = Some((lower.source, end));
        not_used.push(RejectedDates {
            source: lower.source,
            start: None,
            end: Some(end),
            reason: RejectReason::EndsSoonAfterStart,
            end_only: true,
        });
    }

    // One count (§6.4): dates in the school's term that name no breaks (the student's, the LMS's,
    // the folder's) count its reading weeks, and a full-year course's second half; their own
    // start and end stay. The school's exam period follows its own end, or one the LMS or the
    // folder puts next to it.
    let mut from_term_start = None;
    let in_school_term = match (&anchor, &school_term) {
        (Some(anchor), Some(school)) if input.calendar.is_none() => match anchor.source {
            TermAnchorSource::InstitutionCalendar if !student_end => Some(school.clone()),
            TermAnchorSource::InstitutionCalendar => school.within(OwnDates {
                last_class: anchor.end,
                ..OwnDates::default()
            }),
            TermAnchorSource::StudentConfirmed
            | TermAnchorSource::LmsCourseDates
            | TermAnchorSource::LmsTerm
            | TermAnchorSource::FolderConfig => {
                let exams = school_end
                    || !student_end
                        && anchor
                            .end
                            .is_some_and(|end| school.exams_after(end).is_some());
                let own = OwnDates {
                    first_class: Some(anchor.start),
                    last_class: anchor.end.filter(|_| !school_end),
                    exams,
                    whole: student_end && data.user_term_start.is_some(),
                };
                let term = school.within(own);
                // (A start later in the term than its first week: the professor may count the
                // weeks of the whole term.)
                if term.as_ref().is_some_and(|term| {
                    week_one_monday(term.first_class()) > week_one_monday(school.first_class())
                }) {
                    from_term_start = school.within(OwnDates {
                        first_class: None,
                        ..own
                    });
                }
                if term.is_some()
                    && let Some((start, next)) = school.start_in_break(anchor.start)
                {
                    let item = EvidenceItem::new(EvidenceCode::StartInBreak)
                        .date("start", start)
                        .date("date", next);
                    english.push(item.english());
                    evidence.push(item);
                }
                let whole_calendar_said = evidence
                    .iter()
                    .any(|item| item.evidence_code() == Some(EvidenceCode::InstitutionCalendar));
                if !whole_calendar_said
                    && term
                        .as_ref()
                        .is_some_and(|term| !term.breaks.is_empty() || term.segments.len() > 1)
                {
                    evidence.push(
                        EvidenceItem::new(EvidenceCode::InstitutionBreaks)
                            .opt_text("session", session.as_ref().map(|s| s.session.as_str())),
                    );
                }
                term
            }
            _ => None,
        },
        _ => None,
    };

    // A last day that only ends the first half isn't the course's end.
    if let (Some(anchor), Some(term)) = (anchor.as_mut(), &in_school_term)
        && anchor.end != term.last_class()
    {
        if let Some(line) = evidence
            .iter_mut()
            .find(|item| item.evidence_code() == Some(EvidenceCode::StudentEndUsed))
        {
            *line = EvidenceItem::new(EvidenceCode::FirstHalfEnd).opt_date("end", anchor.end);
        }
        anchor.end = term.last_class();
        school_end = true;
    }
    let breaks_known = in_school_term.is_some();
    // The course's own dates start in the second half of a full-year course: they say nothing
    // about the term's week 1.
    let first_half_end = school_term
        .as_ref()
        .filter(|school| school.segments.len() > 1)
        .and_then(|school| school.segments[0].last_class);
    let own_start = match (&in_school_term, &anchor) {
        (Some(term), _) => Some(term.first_class()),
        (None, Some(anchor)) if input.calendar.is_some() => Some(anchor.start),
        _ => None,
    };
    let joined = first_half_end
        .zip(own_start)
        .is_some_and(|(last, start)| last < start);
    // A calendar whose first class is in a later week than week 1 says the same as own dates that
    // start late (the dates form keeps the number they have, `follow_from_own_start`).
    let calendar_late = input.calendar.is_some() && own_first_week > 1;

    // The term as the anchor counts it: the accepted calendar's segments and breaks; the
    // school's; else one segment without breaks. Where the breaks are the school's, the
    // professor's numbers decide whether they count (§6.7 rule 4).
    let mut numbering = Numbering::default();
    let starts_late = from_term_start.is_some();
    let named = fit::named_weeks(input.modules, input.materials, tz, input.today);
    let school_resolution = |term: InstitutionTerm| TermResolution {
        week_one_monday: Some(week_one_monday(term.first_class())),
        teaching: term.segments,
        breaks: term.breaks,
        exams_end: term.exams_end,
        ..TermResolution::default()
    };
    let counted = anchor.as_ref().map(|anchor| {
        if let Some(term) = in_school_term.filter(|_| input.calendar.is_none()) {
            let mut term = school_resolution(term);
            numbering = match from_term_start.map(school_resolution) {
                Some(whole) => {
                    fit::follow_from_own_start(&mut term, whole, &observations, &named, input.today)
                }
                None => fit::follow_numbering(&mut term, &observations, &named, input.today),
            };
            return term;
        }
        let (teaching, breaks, exams_end) = if let Some(in_force) = input.calendar {
            let calendar = &in_force.calendar;
            (
                calendar.segments.clone(),
                calendar.breaks.clone(),
                calendar.exam_period.map(|period| period.end),
            )
        } else {
            (
                vec![TeachingSegment {
                    first_class: anchor.start,
                    last_class: anchor.end,
                    first_week_number: 1,
                }],
                Vec::new(),
                // Lent dates bring the end of exams their course states (never breaks), unless
                // the student gave this course another end.
                lent_exams_end
                    .filter(|_| anchor.source == TermAnchorSource::SameSession && !student_end),
            )
        };
        TermResolution {
            // Week 1, where the calendar numbers its first week otherwise ("Week 0").
            week_one_monday: Some(match input.calendar {
                Some(_) => week_one_of(anchor.start, own_first_week),
                None => week_one_monday(anchor.start),
            }),
            teaching,
            breaks,
            exams_end,
            ..TermResolution::default()
        }
    });

    // A start later in the term, of a course whose folder is missing: how the professor numbers
    // the weeks from there can't be seen.
    let unheard = folder_missing && starts_late;
    numbering.open |= unheard;
    // Where the course's own start isn't the term's week 1, it says nothing against the others'.
    let joined_late = joined || numbering.first_week.is_some() || calendar_late || unheard;
    if joined_late {
        let others =
            |item: &EvidenceItem| item.evidence_code() == Some(EvidenceCode::SameSessionDisagrees);
        let lines: Vec<String> = evidence
            .iter()
            .filter(|item| others(item))
            .map(EvidenceItem::english)
            .collect();
        evidence.retain(|item| !others(item));
        english.retain(|line| !lines.contains(line));
    }

    // Cross-check the anchor against the lower sources.
    if let (Some(anchor), Some(counted)) = (anchor.as_mut(), &counted) {
        // With the end its source states: a borrowed one has a line of its own.
        let stated = Anchor {
            end: stated_end,
            ..anchor.clone()
        };
        evidence.insert(0, anchor_item(&stated, &names));
        // Worth a line of its own: dates the student never checked, and dates of another
        // course (the week line alone wouldn't say where week 1 came from).
        if anchor.origin == Some(CalendarOrigin::Legacy)
            || anchor.source == TermAnchorSource::SameSession
        {
            english.push(evidence[0].english());
        }
        if anchor.source == TermAnchorSource::StudentConfirmed
            && let Some(from) = input.copied_from
        {
            let item = EvidenceItem::new(EvidenceCode::DatesCopiedFrom).text("course", from);
            english.push(item.english());
            evidence.insert(1, item);
        }
        let mut changed = Vec::new();
        if numbering.break_numbered {
            changed.push(EvidenceItem::new(EvidenceCode::BreakNumbered));
        }
        if let Some(week) = numbering.second_half_from {
            changed.push(EvidenceItem::new(EvidenceCode::SecondHalfNumbering).number("week", week));
        }
        if let Some(week) = numbering.first_week.filter(|_| !numbering.one_behind)
            && let Some(first) = counted.teaching.first()
        {
            changed.push(
                EvidenceItem::new(EvidenceCode::FirstWeekNumbered)
                    .date("monday", week_one_monday(first.first_class))
                    .number("week", week),
            );
        }
        for item in changed {
            english.push(item.english());
            evidence.push(item);
        }
        let school_week_one = school_term
            .as_ref()
            .map(|term| week_one_monday(term.first_class()));
        let week_one = counted
            .week_one_monday
            .unwrap_or(week_one_monday(anchor.start));
        // Posted materials name week 1 itself, which a calendar may number from 0; the other
        // sources give a first day of classes.
        let first_class_week = match input.calendar {
            Some(_) => week_one_monday(anchor.start),
            None => week_one,
        };
        let mut disagreed = false;
        let one_behind =
            numbering.one_behind && anchor.source != TermAnchorSource::StudentConfirmed;
        let lower = plausible
            .iter()
            .skip(lower_index)
            .filter(|lower| lower.source != anchor.source)
            // (Where the professor counts the weeks of the whole term, the course's own start
            // isn't week 1. Where they may count one less, it can still be a wrong one, unless the
            // student gave it. Nor do dates that start in the second half of a full-year
            // course say anything about the week 1 the others give.)
            .filter(|_| numbering.first_week.is_none() || one_behind)
            // (A calendar that starts late still has a week 1 for the posted materials.)
            .filter(|lower| !calendar_late || lower.source == TermAnchorSource::PublishedWeekLabels)
            .filter(|lower| !joined || days_between(lower.start, anchor.start) < MIN_TERM_DAYS);
        for lower in lower {
            let mut monday = week_one_monday(lower.start);
            if lower.source == TermAnchorSource::PublishedWeekLabels {
                // (Counted one behind, the materials' week 1 has no place in this term: the
                // breaks before it are unknown. The school's week 1 speaks for itself.)
                if joined || one_behind {
                    continue;
                }
                let Some(fitted) = fit::week_one_in_term(
                    monday,
                    &observations,
                    counted,
                    numbering.open_from,
                    school_week_one == Some(week_one),
                ) else {
                    continue;
                };
                monday = fitted;
            }
            let compared = if lower.source == TermAnchorSource::PublishedWeekLabels {
                week_one
            } else {
                first_class_week
            };
            let days = days_between(compared, monday).abs();
            let item = if days >= DISAGREE_DAYS {
                disagreed = true;
                EvidenceItem::new(EvidenceCode::DatesMayBeWrong)
                    .source(lower.source)
                    .date("monday", monday)
                    .number("days", days)
            } else {
                EvidenceItem::new(EvidenceCode::DatesAgree)
                    .source(lower.source)
                    .date("monday", monday)
            };
            if days >= DISAGREE_DAYS {
                english.push(item.english());
            }
            evidence.push(item);
        }
        if let Some(date) = fit::numbered_after(&named, counted, input.today) {
            let item = EvidenceItem::new(EvidenceCode::PostedAfterEnd).date("date", date);
            english.push(item.english());
            evidence.push(item);
        }
        if disagreed && anchor.source != TermAnchorSource::StudentConfirmed {
            anchor.confidence = one_level_down(anchor.confidence);
        }
    } else {
        // A last day of classes with nothing else: an end-only date (§6.6).
        let only = match data.user_term_end.filter(|_| input.calendar.is_none()) {
            Some(end) => EvidenceItem::new(EvidenceCode::StudentDates).date("end", end),
            None => EvidenceItem::new(EvidenceCode::NoCourseDates),
        };
        evidence.insert(0, only);
    }

    // What was not used, and why.
    for rejected in &not_used {
        let until = anchor.as_ref().and_then(|anchor| anchor.end);
        let item = rejected_item(rejected, lms.term_name.as_deref(), until);
        english.push(item.english());
        evidence.push(item);
    }

    let student_dates_confirmed =
        input.dates_confirmed || (data.user_term_start.is_none() && data.user_term_end.is_none());
    let resolution = TermResolution {
        anchor: anchor
            .as_ref()
            .map_or(TermAnchorSource::NoAnchor, |anchor| anchor.source),
        anchor_confidence: anchor
            .as_ref()
            .map_or(Confidence::Low, |anchor| anchor.confidence),
        anchor_origin: anchor.as_ref().and_then(|anchor| anchor.origin),
        ai_label: input
            .calendar
            .filter(|_| anchor.is_some())
            .and_then(|in_force| in_force.ai_label.clone()),
        outer_frame,
        not_used,
        student_start: data.user_term_start,
        student_end: data.user_term_end,
        student_dates_confirmed,
        // (No week of the course is week 1 then, as for own dates that start late.)
        week_one_monday: counted
            .as_ref()
            .and_then(|counted| counted.week_one_monday)
            .filter(|_| !calendar_late),
        final_exam_on: input
            .calendar
            .and_then(|in_force| in_force.calendar.final_exam_on),
        own_calendar: input.calendar.is_some(),
        copied_calendar: input.calendar.is_some_and(|in_force| in_force.copied),
        ..counted.unwrap_or_default()
    };
    let plausible_lms_start = plausible
        .iter()
        .find(|a| a.source == TermAnchorSource::LmsCourseDates)
        .map(|a| a.start);
    // The course's own dates only: a lent end, or the school's, ends the course through its
    // phase, not as a strong end signal of its own (lifecycle rule 2). Nor does an end the
    // anchor couldn't take, too soon after its start.
    let plausible_end = plausible
        .iter()
        .filter(|a| {
            !matches!(
                a.source,
                TermAnchorSource::PublishedWeekLabels
                    | TermAnchorSource::SameSession
                    | TermAnchorSource::InstitutionCalendar
            ) && !a.end_clipped
        })
        .filter_map(|a| Some((a, a.end?)))
        .find(|(a, end)| {
            anchor
                .as_ref()
                .is_none_or(|anchor| end_reaches(a, *end, anchor))
        })
        .map(|(a, end)| (a.source, end));
    let student_last_class = match input.calendar {
        Some(in_force) => in_force
            .calendar
            .segments
            .last()
            .and_then(|segment| segment.last_class),
        // The student's own end, when it is the end in force (a legacy end may be dropped), or
        // the only date there is (an end-only date).
        None => data.user_term_end.filter(|end| match &anchor {
            Some(anchor) => anchor.end == Some(*end),
            None => true,
        }),
    };
    // The school's exams, where the course ends with that term, whoever gave its last day (the
    // LMS or the folder, where the dates in force have none). After the student's own last day
    // the exams are still to come, however early it is.
    let school_exams_end = school_term.as_ref().and_then(|school| {
        let last = resolution.teaching.last().and_then(|s| s.last_class);
        match student_last_class {
            Some(last) => school.exams_following(last),
            None => school.exams_after(last.or(plausible_end.map(|(_, end)| end))?),
        }
    });
    ResolvedTerm {
        calendar: if input.calendar.is_some() {
            CalendarStatus::Accepted
        } else {
            CalendarStatus::NoCalendar
        },
        student_last_class,
        resolution,
        tz,
        event_tz: input.event_time_zone(),
        plausible_end,
        end_clipped: anchor.as_ref().is_some_and(|a| a.end_clipped),
        school_end,
        school_exams_end,
        numbering_open: numbering.open,
        breaks_known,
        joined_late,
        doubtful_end,
        session,
        full_year,
        first_activity,
        last_activity,
        notes_week: fit::notes_week(&observations),
        institution: school_term,
        observations,
        fitted,
        plausible_lms_start,
        evidence,
        english,
    }
}

/// The student's dates as an anchor (they always win when a start is set). A legacy end that
/// fails a plausibility check is dropped and noted.
fn student_anchor(
    data: &CourseTermData,
    origin: CalendarOrigin,
    ctx: &Context<'_>,
    not_used: &mut Vec<RejectedDates>,
) -> Option<Anchor> {
    let start = data.user_term_start?;
    let mut end = data.user_term_end;
    if origin == CalendarOrigin::Legacy
        && let Some(legacy_end) = end
        && let Some(reason) = end_problem(start, legacy_end, ctx)
    {
        not_used.push(RejectedDates {
            source: TermAnchorSource::StudentConfirmed,
            start: None,
            end: Some(legacy_end),
            reason,
            end_only: true,
        });
        end = None;
    }
    Some(Anchor {
        source: TermAnchorSource::StudentConfirmed,
        start,
        end,
        confidence: Confidence::High,
        origin: Some(origin),
        end_clipped: false,
        fit_weeks: None,
    })
}

/// The accepted calendar as the anchor: the student confirmed it, whoever read the dates.
fn calendar_anchor(in_force: &CalendarInForce) -> Option<Anchor> {
    let segments = &in_force.calendar.segments;
    let first = segments.first()?;
    Some(Anchor {
        source: TermAnchorSource::StudentConfirmed,
        start: first.first_class,
        end: segments.last().and_then(|s| s.last_class),
        // The student confirmed it, whoever read the dates (a scan too); V8 disagreement at
        // acceptance, or a quote gone from a changed material since, caps it at Medium, here
        // and in a course it is copied to.
        confidence: if in_force.in_doubt() {
            Confidence::Medium
        } else {
            Confidence::High
        },
        origin: Some(in_force.origin),
        end_clipped: false,
        fit_weeks: None,
    })
}

/// A course of the same session that puts week 1 a week or more from `own`'s, named with what
/// this course's own week 1 comes from; `None` when they agree.
fn disagreement(own: &Anchor, own_first_week: u32, lent: &LentDates) -> Option<EvidenceItem> {
    let days = days_between(week_one_of(own.start, own_first_week), lent.monday()).abs();
    (days >= DISAGREE_DAYS).then(|| {
        EvidenceItem::new(EvidenceCode::SameSessionDisagrees)
            .opt_text("course", lent.course.as_deref())
            .source(own.source)
            .date("monday", lent.monday())
            .number("days", days)
    })
}

/// The plausibility checks of §6.3.
fn check(start: NaiveDate, end: Option<NaiveDate>, ctx: &Context<'_>) -> Verdict {
    if let Some(end) = end {
        if start > end {
            return Verdict::Reject(RejectReason::StartsAfterEnd);
        }
        let days = days_between(start, end) + 1;
        let max = if ctx.full_year {
            MAX_YEAR_TERM_DAYS
        } else {
            MAX_TERM_DAYS
        };
        if days > max {
            return Verdict::Reject(RejectReason::LongerThanTeachingTerm);
        }
        if days < MIN_TERM_DAYS {
            return Verdict::Reject(RejectReason::ShorterThanTeachingTerm);
        }
    }
    if let Some(first) = ctx.first_activity
        && days_between(start, first) > MAX_DAYS_BEFORE_ACTIVITY
    {
        return Verdict::Reject(RejectReason::StartsLongBeforeActivity);
    }
    if let Some(session) = ctx.session
        && days_between(start, session.window.start) > MAX_DAYS_BEFORE_WINDOW
    {
        return Verdict::Reject(RejectReason::StartsBeforeSessionWindow);
    }
    let clipped = match (end, ctx.session) {
        (Some(end), Some(session)) if end_outside_window(end, session) => {
            Some((end, RejectReason::EndOutsideSessionWindow))
        }
        _ => None,
    };
    let end = match clipped {
        Some(_) => ctx.session.map(|s| s.window.end),
        None => end,
    };
    Verdict::Use { end, clipped }
}

/// §6.3 end clause: more than 28 days after the window, or (full-year section) more than 28
/// days before its end.
fn end_outside_window(end: NaiveDate, session: &SessionHint) -> bool {
    let after = days_between(session.window.end, end);
    after > MAX_END_DAYS_OUTSIDE_WINDOW
        || (session.full_year && -after > MAX_END_DAYS_OUTSIDE_WINDOW)
}

/// Why a legacy start → end fails (the start itself is always kept).
fn end_problem(start: NaiveDate, end: NaiveDate, ctx: &Context<'_>) -> Option<RejectReason> {
    if start > end {
        return Some(RejectReason::StartsAfterEnd);
    }
    let days = days_between(start, end) + 1;
    let max = if ctx.full_year {
        MAX_YEAR_TERM_DAYS
    } else {
        MAX_TERM_DAYS
    };
    if days > max {
        return Some(RejectReason::LongerThanTeachingTerm);
    }
    if days < MIN_TERM_DAYS {
        return Some(RejectReason::ShorterThanTeachingTerm);
    }
    match ctx.session {
        Some(session) if end_outside_window(end, session) => {
            Some(RejectReason::EndOutsideSessionWindow)
        }
        _ => None,
    }
}

/// Whether `end`, the last class by `source`, can be the one of a course that starts on
/// `anchor`'s day: its own, or one at least 28 days later.
fn end_reaches(source: &Anchor, end: NaiveDate, anchor: &Anchor) -> bool {
    source.source == anchor.source || days_between(anchor.start, end) >= MIN_TERM_DAYS
}

fn one_level_down(confidence: Confidence) -> Confidence {
    match confidence {
        Confidence::High => Confidence::Medium,
        Confidence::Medium | Confidence::Low => Confidence::Low,
    }
}

fn union(a: Option<DateSpan>, b: Option<DateSpan>) -> Option<DateSpan> {
    match (a, b) {
        (Some(a), Some(b)) => Some(DateSpan {
            start: a.start.min(b.start),
            end: a.end.max(b.end),
        }),
        (a, b) => a.or(b),
    }
}

/// Earliest and latest activity on or before today: materials (incl. announcements) and module
/// unlocks as course-local dates, events as the student's.
fn activity(input: &TermInput<'_>, tz: Option<Tz>) -> (Option<NaiveDate>, Option<NaiveDate>) {
    let event_tz = input.event_time_zone();
    let dates = input
        .materials
        .iter()
        .filter_map(|m| m.published_at)
        .chain(input.modules.iter().filter_map(|m| m.unlock_at))
        .map(|instant| course_date(instant, tz))
        .chain(
            (input.events.iter())
                .filter_map(|e| e.when())
                .map(|instant| course_date(instant, event_tz)),
        )
        .filter(|date| *date <= input.today);
    let mut first = None;
    let mut last = None;
    for date in dates {
        first = Some(first.map_or(date, |f: NaiveDate| f.min(date)));
        last = Some(last.map_or(date, |l: NaiveDate| l.max(date)));
    }
    (first, last)
}

/// What `anchor_item` names besides the dates.
struct AnchorNames<'a> {
    term_name: Option<&'a str>,
    session: Option<&'a SessionHint>,
    lent: Option<&'a LentDates>,
    /// The lender's end as used here (`None`: it states none, or it wasn't plausible here).
    lent_end: Option<NaiveDate>,
}

/// The item naming the dates used.
fn anchor_item(anchor: &Anchor, names: &AnchorNames<'_>) -> EvidenceItem {
    let end = anchor.end;
    let term_name = names.term_name;
    match anchor.source {
        TermAnchorSource::StudentConfirmed => {
            let code = if anchor.origin == Some(CalendarOrigin::Legacy) {
                EvidenceCode::LegacyDates
            } else {
                EvidenceCode::StudentDates
            };
            EvidenceItem::new(code)
                .date("start", anchor.start)
                .opt_date("end", end)
        }
        TermAnchorSource::LmsCourseDates => EvidenceItem::new(EvidenceCode::LmsCourseDates)
            .date("start", anchor.start)
            .opt_date("end", end),
        TermAnchorSource::LmsTerm => EvidenceItem::new(EvidenceCode::LmsTermDates)
            .opt_text("term_name", term_name)
            .date("start", anchor.start)
            .opt_date("end", end),
        TermAnchorSource::PublishedWeekLabels => EvidenceItem::new(EvidenceCode::WeekLabelsFit)
            .date("monday", anchor.start)
            .number(
                "weeks",
                i64::try_from(anchor.fit_weeks.unwrap_or_default()).unwrap_or_default(),
            ),
        TermAnchorSource::InstitutionCalendar => {
            EvidenceItem::new(EvidenceCode::InstitutionCalendar)
                .opt_text("session", names.session.map(|s| s.session.as_str()))
                .date("start", anchor.start)
                .opt_date("end", end)
        }
        // The lender's own dates, as it states them (this course's own end, if any, has a line
        // of its own: `student_end_used`).
        TermAnchorSource::SameSession => {
            let monday = week_one_monday(anchor.start);
            match names.lent {
                Some(lent) if lent.kind == DonorKind::ModuleUnlocks => {
                    EvidenceItem::new(EvidenceCode::SameSessionUnlocks)
                        .opt_text("course", lent.course.as_deref())
                        .text("session", &lent.session)
                        .date("monday", monday)
                }
                Some(lent) => EvidenceItem::new(EvidenceCode::SameSessionAnchor)
                    .opt_text("course", lent.course.as_deref())
                    .text("session", &lent.session)
                    .date("monday", monday)
                    .date("start", lent.start)
                    .opt_date("end", names.lent_end),
                None => EvidenceItem::new(EvidenceCode::SameSessionAnchor)
                    .date("monday", monday)
                    .date("start", anchor.start)
                    .opt_date("end", end),
            }
        }
        TermAnchorSource::FolderConfig | TermAnchorSource::NoAnchor => {
            EvidenceItem::new(EvidenceCode::FolderDates)
                .date("start", anchor.start)
                .opt_date("end", end)
        }
    }
}

fn rejected_item(
    rejected: &RejectedDates,
    term_name: Option<&str>,
    until: Option<NaiveDate>,
) -> EvidenceItem {
    if rejected.end_only {
        return EvidenceItem::new(EvidenceCode::EndNotUsed)
            .source(rejected.source)
            .opt_date("end", rejected.end)
            .opt_date(
                "until",
                until.filter(|_| {
                    rejected.reason == RejectReason::EndOutsideSessionWindow
                        && rejected.source != TermAnchorSource::StudentConfirmed
                }),
            )
            .reason(rejected.reason);
    }
    if rejected.is_enrollment_window()
        && let (Some(start), Some(end)) = (rejected.start, rejected.end)
    {
        let weeks = (days_between(start, end) + 1 + 6) / 7;
        return EvidenceItem::new(EvidenceCode::TermLooksLikeEnrollmentWindow)
            .opt_text("term_name", term_name)
            .date("start", start)
            .date("end", end)
            .number("weeks", weeks);
    }
    EvidenceItem::new(EvidenceCode::DatesNotUsed)
        .source(rejected.source)
        .opt_date("start", rejected.start)
        .opt_date("end", rejected.end)
        .reason(rejected.reason)
}
