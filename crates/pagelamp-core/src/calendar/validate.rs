//! Checking what a reader extracted against the course's own text (docs/design/
//! v0.3-course-calendar.md §7.5). Shared by the model path, the student's AI app over MCP and
//! the deterministic scan; pure, each step tested.
//!
//! This part covers:
//! - V2 the source resolves to one of the course's materials (`unknown_source`);
//! - V3 the quote (8–300 characters) is in that material's rebuilt text, in matching form
//!   (`text`); a header quote the same (`unsupported_quote`; never retried);
//! - V4 the date parses from the quote (`dates::parse`; a range supports both ends) and stands
//!   beside words that fit it, not a deadline's (`wording`); a week row needs a week token, or
//!   its number in the Week column of a header found earlier in the same material; a row's date
//!   is the one in its own date column, or follows from the table's dated rows, marked
//!   `derived`: counted in calendar weeks past the breaks the table doesn't number, and left
//!   out where the count isn't certain (`date_not_in_quote`);
//! - V5 years (§7.5): a year in the quote must match; otherwise the first class's year comes
//!   from a dated claim, the stated term, the session window, the resolved week 1, the LMS
//!   term or today, and every other date takes the smallest year from the first class; a
//!   weekday that fits no year makes the claim a `syllabus_from_another_year` finding (never
//!   recommended), two fitting years drop it (`ambiguous_year`), as does a stated term of
//!   another year. A material whose own dated years are all outside the frame is another
//!   year's: its dates without a year are of that year (`own_year`);
//! - V6 every date within the outer frame −30 … +45 days (`outside_frame`);
//! - V10 (the part that needs no assembly): no first class at all, or more than half the claims
//!   dropped → the whole run is bad output; a week table losing more than half its rows is
//!   dropped as a whole (`table_dropped`);
//! - V11 labels (80) and topics (120) as plain text.
//!
//! A break row ("7  Oct 26–30  Reading week") also states a break, kept apart from the claims
//! (`row_breaks`) and only where no claim names that week's break.
//!
//! V7 (consistency and conflicts), V8 (cross-checks), V9 (alternatives) and assembly follow.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::assemble::{LONG_BREAK_WEEKDAYS, SEGMENT_GAP_DAYS, weekdays};
use super::candidates::{OwnName, outline_year};
use super::extraction::{CalendarExtraction, ClaimKind, ExtractedClaim, ExtractedWeek, WeekKind};
use super::forms::{self, Work};
use super::lists::{self, RowPlace};
use super::scan::{break_phrase, stated_terms};
use super::text::{
    OriginalWords, TextPart, find_quote, match_form, original_words, quote_position,
};
use super::wording::{self, OffDay};
use crate::dates::parse::{
    DateMention, NumericOrder, PartialDate, Placement, dates_in, leading_week_number, normalise,
    numeric_order, place_after, place_end, place_first, week_number,
};
use crate::dates::{add_days, days_between, monday_of, week_one_monday};
use crate::model::Timestamp;
use crate::term::DateSpan;
use crate::term::evidence::plain_text;
use crate::term::phase::makes_break_week;

/// Quotes shorter than this can't tie a date to its text; longer ones are not a quote.
pub const MIN_QUOTE_CHARS: usize = 8;
pub const MAX_QUOTE_CHARS: usize = 300;
/// V11 limits.
pub const MAX_LABEL_CHARS: usize = 80;
pub const MAX_TOPIC_CHARS: usize = 120;
/// More rows or claims than this are no outline of one course (four materials of a full-year
/// course with a lecture, a lab and a tutorial a week have fewer), and each is looked up in the
/// text.
const MAX_STATEMENTS: usize = 400;
/// V6: dates this far outside the outer frame are dropped.
const FRAME_BEFORE_DAYS: i64 = 30;
const FRAME_AFTER_DAYS: i64 = 45;
/// Without an outer frame: today ± this many days.
const FALLBACK_FRAME_DAYS: i64 = 240;
/// The days from the start of an outline's own term in which its dates are.
const OLDER_TERM_DAYS: i64 = 120;
/// A stated term further than this from the course's own session is another year's.
const STATED_TERM_TOLERANCE_DAYS: i64 = 120;
/// A course ends about this long after its first class: more in a full year, less in one term.
const END_AFTER_DAYS: i64 = 120;
/// Highest week a schedule row may name.
const MAX_ROW_WEEK: i64 = 40;
/// A table starts again (a second half) when its numbers fall back to 0 or 1 from here on.
pub(super) const MIN_RUN_WEEKS: u32 = 4;
/// How many of a material's first lines may give its term.
const HEADING_LINES: usize = 5;
/// A header line is at most this long.
const MAX_HEADER_CHARS: usize = 80;

/// One of the course's materials, as the validator reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceMaterial {
    pub material_id: String,
    pub title: String,
    pub url: Option<String>,
    pub published_at: Option<Timestamp>,
    /// The text rebuilt from its chunks (`text::calendar_parts`).
    pub parts: Vec<TextPart>,
}

/// What the validator knows about the course besides its materials.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ValidationContext {
    pub today: Option<NaiveDate>,
    /// The first class when it is known already (a second look at the same materials): dates
    /// without a year are near it.
    pub first_class: Option<NaiveDate>,
    pub outer_frame: Option<DateSpan>,
    /// V5 year hints for the first class, after the extraction's own (in this order).
    pub session_start: Option<NaiveDate>,
    pub week_one_monday: Option<NaiveDate>,
    pub lms_term_start: Option<NaiveDate>,
    /// What tells the year of an outline by its title, as `candidates` read it.
    pub own_name: OwnName,
    pub teaching_start: Option<NaiveDate>,
}

impl ValidationContext {
    /// The days the course's dates may be in (V6).
    fn frame(&self) -> DateSpan {
        let today = self.today.unwrap_or(NaiveDate::MIN);
        let frame = self.outer_frame.unwrap_or(DateSpan {
            start: add_days(today, -FALLBACK_FRAME_DAYS),
            end: add_days(today, FALLBACK_FRAME_DAYS),
        });
        DateSpan {
            start: add_days(frame.start, -FRAME_BEFORE_DAYS),
            end: add_days(frame.end, FRAME_AFTER_DAYS),
        }
    }
}

/// Where a date's words are (design §4 `DateEvidence`). The quote is material text: shown to
/// the student only, never in structure outputs (§7.11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DateEvidence {
    pub material_id: String,
    pub title: String,
    pub locator: Option<String>,
    pub quote: Option<String>,
    pub url: Option<String>,
    /// The date follows from other rows of a validated table, not from this row's words.
    pub derived: bool,
}

impl DateEvidence {
    /// The quote as the rules read it. (A reader quotes its material as it stands, with
    /// ideographic spaces and full-width digits.)
    pub(super) fn words(&self) -> String {
        normalise(self.quote.as_deref().unwrap_or_default())
    }
}

/// Why a claim or row was dropped.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DropReason {
    UnknownSource,
    UnsupportedQuote,
    DateNotInQuote,
    AmbiguousYear,
    OutsideFrame,
    Inconsistent,
    TableDropped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DropCount {
    pub reason: DropReason,
    pub count: u32,
}

/// A validated claim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidDate {
    pub kind: ClaimKind,
    pub date: NaiveDate,
    pub end: Option<NaiveDate>,
    pub label: String,
    pub evidence: DateEvidence,
    /// When the material was published (V9: the later one is the default).
    pub published_at: Option<Timestamp>,
    /// For a first or last class: the words name its week, not its day ("the week of
    /// September 7").
    pub week_of: bool,
    /// For a break: the words around the date name one.
    pub named: bool,
    /// For a break worked out from one day in it ("October 26 (reading week)"): that day.
    pub day: Option<NaiveDate>,
}

impl ValidDate {
    /// The days it names; one date is a day.
    pub(super) fn span(&self) -> DateSpan {
        DateSpan {
            start: self.date,
            end: self.end.unwrap_or(self.date),
        }
    }
}

/// A validated schedule row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidWeek {
    pub week: u32,
    /// Which pass through the week numbers the row belongs to: 1 after the material's table
    /// started again at Week 0 or 1 (the second half of a full-year course), else 0.
    pub run: u32,
    pub starts_on: Option<NaiveDate>,
    /// The Monday of the week that starts on `starts_on` (`week_of`).
    pub monday: Option<NaiveDate>,
    pub kind: WeekKind,
    /// Whether the row's words say that the whole week is off; `None` when they leave it open.
    pub week_off: Option<bool>,
    /// For a row that calls off some days of its week: whether `starts_on` is one of them.
    pub called_off: Option<bool>,
    /// The date is the row's own, not just one that occurs in its words.
    pub own_date: bool,
    /// The date is no day of class by itself: it may stand for its week (a stretch of days, a
    /// Sunday, a column "Week of", or most of the table's dates are Mondays and nothing says
    /// that classes are on Mondays), or be a lab's or a tutorial's.
    pub week_of: bool,
    /// A row that names only work ("Final paper due") numbers its week, but its day is no first
    /// and no last class. Not in a schedule whose every row names some.
    pub work: Work,
    /// It stands in a list beside the schedule (`lists::beside`): its day is no first and no last
    /// class either, whatever it names.
    pub beside: bool,
    /// Its line holds another day than its own, which a quote of a long line may not reach: "Week 12
    /// (December 1 & 3)" may be two classes, two sections, or a class and a lab.
    pub two_days: bool,
    /// Where it is in its material, when it is found there.
    pub place: Option<RowPlace>,
    pub topic: Option<String>,
    pub evidence: DateEvidence,
    /// When the material was published (V9).
    pub published_at: Option<Timestamp>,
}

/// A break row without a number of its own, between two numbered rows of its table: the
/// numbers go on past it, or leave one out for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotedBreak {
    /// When the break is, where the row says it.
    pub span: Option<DateSpan>,
    pub numbered: bool,
}

/// A claim whose weekday fits no year near the course (V5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnotherYear {
    pub kind: Option<ClaimKind>,
    pub evidence: DateEvidence,
}

/// The result of checking one extraction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Validated {
    pub dates: Vec<ValidDate>,
    pub weeks: Vec<ValidWeek>,
    /// Breaks that only a break row of the table states (none when the table was dropped).
    pub row_breaks: Vec<ValidDate>,
    /// The same for break rows whose break a claim names already.
    pub confirming_rows: Vec<ValidDate>,
    /// What break rows without a number tell about the numbering.
    pub noted_breaks: Vec<NotedBreak>,
    pub dropped: Vec<DropCount>,
    /// V5 findings: dates or the stated term from another year's syllabus.
    pub another_year: Vec<AnotherYear>,
    pub stated_term_another_year: bool,
    /// The materials of another year, by id: their words say nothing about this one.
    pub elsewhere: Vec<String>,
    /// One date of each material whose dates are read without a word about their year: no term,
    /// no year and no weekday.
    pub without_year: Vec<DateEvidence>,
    /// V10: nothing gives the first class, or more than half the claims were dropped.
    pub bad_output: bool,
    /// V10: the week table lost more than half its rows and was dropped whole.
    pub table_dropped: bool,
}

/// Check `extraction` against `sources` (keyed by the handle or material id the reader used).
pub fn validate(
    extraction: &CalendarExtraction,
    sources: &HashMap<String, SourceMaterial>,
    ctx: &ValidationContext,
) -> Validated {
    let mut out = Validated::default();
    if extraction.weeks.len().max(extraction.claims.len()) > MAX_STATEMENTS {
        out.bad_output = true;
        return out;
    }
    let mut dropped: BTreeMap<DropReason, u32> = BTreeMap::new();
    let mut drop = |reason: DropReason| *dropped.entry(reason).or_default() += 1;

    // V2–V4: claims.
    let mut claims: Vec<(&ExtractedClaim, &SourceMaterial, Found)> = Vec::new();
    for claim in &extraction.claims {
        match check_claim(claim, sources) {
            Ok((source, found)) => claims.push((claim, source, found)),
            Err(reason) => drop(reason),
        }
    }
    // V2–V4: rows (a row's own date, if any; derived dates come after placement).
    let mut rows: Vec<(CheckedRow<'_>, u32, Option<Found>)> = Vec::new();
    // Dated rows without a number of their own: a week's second lecture, perhaps.
    let mut unnumbered: Vec<(CheckedRow<'_>, u32, Found)> = Vec::new();
    let mut break_rows: Vec<CheckedRow<'_>> = Vec::new();
    let mut tables = Tables::default();
    let (mut rows_total, mut rows_dropped) = (0usize, 0usize);
    // A row given twice may stand in two lists.
    let mut given: HashMap<(&str, &str), usize> = HashMap::new();
    for row in &extraction.weeks {
        let before = given.entry((&row.source, &row.quote)).or_default();
        let checked = check_row(row, *before, sources);
        *before += 1;
        // A break row without a number of its own states a break; it isn't a week.
        if let Ok(checked) = &checked
            && checked.kind == WeekKind::Break
        {
            break_rows.push(checked.clone());
            if !checked.numbered {
                continue;
            }
        }
        // (The number above a row that has none is no reading of it: where it doesn't fit, nothing
        // was read wrong.)
        rows_total += usize::from(!row.carried);
        // A dropped row's number is still taken.
        let run = tables.list(row, checked.as_ref().ok());
        match checked {
            Ok(mut checked) if checked.numbered => {
                let found = checked.found.take();
                rows.push((checked, run, found));
            }
            Ok(mut checked) => match checked.found.take() {
                Some(found) => unnumbered.push((checked, run, found)),
                None if row.carried => {}
                None => {
                    drop(DropReason::DateNotInQuote);
                    rows_dropped += 1;
                }
            },
            Err(_) if row.carried => {}
            Err(reason) => {
                drop(reason);
                rows_dropped += 1;
            }
        }
    }

    // "Week | Due | Topic", and nothing else says when a week is: the deadlines do. They only stand
    // for their weeks, so the student is asked about the first and the last class.
    let gives_first = |(claim, ..): &(&ExtractedClaim, _, _)| claim.kind == ClaimKind::FirstClass;
    let has_day = rows.iter().any(|(.., found)| found.is_some()) || claims.iter().any(gives_first);
    if !has_day {
        for (row, _, found) in &mut rows {
            *found = row.due.take();
            row.own_date = found.is_some();
        }
    }

    let frame = ctx.frame();
    let in_frame = |date: NaiveDate| frame.start <= date && date <= frame.end;
    // Last year's outline: its dates without a year are of its own year.
    let used: Vec<(&str, PartialDate)> = claims
        .iter()
        .map(|(_, from, found)| (from.material_id.as_str(), found.start))
        .chain(rows.iter().filter_map(|(row, _, found)| {
            Some((row.source.material_id.as_str(), found.as_ref()?.start))
        }))
        .collect();
    let quotes = claims
        .iter()
        .map(|(claim, from, found)| evidence(from, found.part, &claim.quote, false))
        .chain(
            // A list of topics without dates needs no year.
            rows.iter()
                .filter(|(_, _, found)| found.is_some())
                .map(|(row, ..)| row.evidence(false)),
        );
    for quote in quotes {
        let Some(source) = sources
            .values()
            .find(|s| s.material_id == quote.material_id)
        else {
            continue;
        };
        let mut own = used.iter().filter(|(from, _)| *from == quote.material_id);
        let says_year = own.any(|(_, on)| on.year.is_some() || on.weekday.is_some())
            || own_terms(source).iter().any(|start| in_frame(*start));
        let listed = out
            .without_year
            .iter()
            .any(|e| e.material_id == quote.material_id);
        if !says_year && !listed {
            out.without_year.push(quote);
        }
    }
    let mut elsewhere: HashMap<&str, NaiveDate> = sources
        .values()
        .filter_map(|source| {
            let id = source.material_id.as_str();
            let own = used.iter().filter(|(from, _)| *from == id);
            let full =
                own.filter_map(|(_, on)| NaiveDate::from_ymd_opt(on.year?, on.month, on.day));
            Some((id, own_year(source, &full.collect::<Vec<_>>(), &in_frame)?))
        })
        .collect();
    // With nothing else to go by, an outline under an old heading is read as this year's (and
    // flagged: `stated_term_another_year`).
    if used.iter().all(|(id, _)| elsewhere.contains_key(id)) {
        elsewhere.retain(|id, _| {
            used.iter()
                .any(|(from, on)| from == id && on.year.is_some())
        });
    }
    out.elsewhere = elsewhere.keys().map(|id| id.to_string()).collect();
    let of_this_year = |source: &SourceMaterial| !elsewhere.contains_key(&*source.material_id);

    // The first class: the earliest first-class claim, else a dated week 0/1 row.
    let first_of = |is_of: &dyn Fn(&SourceMaterial) -> bool, around: NaiveDate| {
        let claims = claims.iter();
        let stated = claims
            .filter(|(claim, source, _)| claim.kind == ClaimKind::FirstClass && is_of(source))
            .map(|(_, _, found)| found.start);
        let first_rows = rows
            .iter()
            .filter(|(row, ..)| row.week <= 1 && is_of(row.source))
            .filter_map(|(_, _, found)| found.as_ref().map(|f| f.start));
        let placed = stated.chain(first_rows);
        placed
            .filter_map(|partial| match place_first(partial, around) {
                Placement::Date(date) => Some(date),
                _ => None,
            })
            .min()
    };

    // V5: the anchor for the first class's year, not a date of another year's material.
    let dates = claims.iter().map(|(claim, source, found)| {
        use ClaimKind::{ExamPeriod, FinalExam, LastClass};
        let is_end = matches!(claim.kind, LastClass | ExamPeriod | FinalExam);
        (source, found.start, is_end)
    });
    let row_dates = rows
        .iter()
        .filter_map(|(row, _, found)| Some((&row.source, found.as_ref()?.start, false)));
    let explicit = dates
        .chain(row_dates)
        .filter(|(source, ..)| of_this_year(source))
        .find_map(|(_, day, is_end)| {
            let date = NaiveDate::from_ymd_opt(day.year?, day.month, day.day)?;
            // Not where it ended before this course.
            let before = Some(add_days(date, -END_AFTER_DAYS))
                .filter(|around| is_end && first_of(&of_this_year, *around).is_some_and(in_frame));
            Some(before.unwrap_or(date))
        });
    let stated = extraction
        .stated_term
        .text
        .as_deref()
        .and_then(stated_term_start);
    // The term of last year's file isn't the course's when another material states one now.
    let stated = stated.filter(|start| in_frame(*start)).or_else(|| {
        let mut terms: Vec<NaiveDate> = sources.values().flat_map(own_terms).collect();
        terms.retain(|start| in_frame(*start));
        terms.into_iter().min().or(stated)
    });
    let course_reference = ctx
        .session_start
        .or(ctx.week_one_monday)
        .or(ctx.lms_term_start);
    if let (Some(stated), Some(reference)) = (stated, course_reference)
        && (stated - reference).num_days().abs() > STATED_TERM_TOLERANCE_DAYS
    {
        out.stated_term_another_year = true;
    }
    let anchor = ctx
        .first_class
        .or(explicit)
        .or(stated.filter(|_| !out.stated_term_another_year))
        .or(course_reference)
        .or(ctx.today)
        .unwrap_or(NaiveDate::MIN);

    let first_class = first_of(&of_this_year, anchor);
    // Another year's material has its own.
    let elsewhere: HashMap<&str, NaiveDate> = elsewhere
        .iter()
        .map(|(id, own)| {
            let first = first_of(&|source| source.material_id == *id, *own);
            (*id, first.unwrap_or(*own))
        })
        .collect();
    let reference = ctx.first_class.or(first_class).unwrap_or(anchor);
    let reference_of = |source: &SourceMaterial| {
        let own = elsewhere.get(source.material_id.as_str());
        own.copied().unwrap_or(reference)
    };

    // V5, V6 and V11 for claims.
    for (claim, source, found) in claims {
        let placed = match elsewhere.get(source.material_id.as_str()) {
            Some(own) => place_after(found.start, *own),
            None if claim.kind == ClaimKind::FirstClass => place_first(found.start, anchor),
            None => place_after(found.start, reference),
        };
        let quote = match claim.kind {
            ClaimKind::FinalExam | ClaimKind::ExamPeriod => with_line_ends(source, &claim.quote),
            _ => claim.quote.clone(),
        };
        let evidence = evidence(source, found.part, &quote, found.whole_week.is_some());
        let date = match placed {
            Placement::Date(date) => date,
            Placement::WeekdayMismatch => {
                out.another_year.push(AnotherYear {
                    kind: Some(claim.kind),
                    evidence,
                });
                continue;
            }
            Placement::AmbiguousYear => {
                drop(DropReason::AmbiguousYear);
                continue;
            }
            Placement::Invalid => {
                drop(DropReason::DateNotInQuote);
                continue;
            }
        };
        let end = match found.end.map(|end| place_end(end, date)) {
            None => None,
            Some(Placement::Date(end)) => Some(end),
            Some(Placement::WeekdayMismatch) => {
                out.another_year.push(AnotherYear {
                    kind: Some(claim.kind),
                    evidence,
                });
                continue;
            }
            Some(_) => {
                drop(DropReason::DateNotInQuote);
                continue;
            }
        };
        if !found.weekdays.is_empty() && !found.weekdays.contains(&date.weekday()) {
            drop(DropReason::DateNotInQuote);
            continue;
        }
        // "Classes resume on Monday, November 2": off until Friday.
        let is_weekend = |day: NaiveDate| matches!(day.weekday(), Weekday::Sat | Weekday::Sun);
        let end = end.map(|end| match found.until_return {
            true => (0..2).fold(end, |day, _| match is_weekend(day) && day > date {
                true => add_days(day, -1),
                false => day,
            }),
            false => end,
        });
        let day = (found.whole_week == Some(WeekOff::Around)).then_some(date);
        let (date, end) = match found.whole_week {
            Some(week) => {
                let span = week.around(date);
                (span.start, Some(span.end))
            }
            None => (date, end),
        };
        if !in_frame(date) || end.is_some_and(|end| !in_frame(end)) {
            drop(DropReason::OutsideFrame);
            continue;
        }
        // A break without a label goes by the name its words give it.
        let named = wording::break_week(&claim.quote).or_else(|| break_phrase(&claim.quote));
        let label = match claim.label.trim() {
            "" if claim.kind == ClaimKind::Break => named.unwrap_or_default(),
            label => label,
        };
        out.dates.push(ValidDate {
            kind: claim.kind,
            date,
            end,
            label: clean(label, MAX_LABEL_CHARS),
            evidence,
            published_at: source.published_at,
            week_of: found.week_of,
            named: found.named,
            day,
        });
    }

    // V5, V6 and V11 for rows; dates that aren't in a row's words follow from the others.
    let mut placed_rows: Vec<ValidWeek> = Vec::new();
    let mut undated: Vec<(CheckedRow<'_>, u32)> = Vec::new();
    let mut in_words: Vec<(CheckedRow<'_>, u32, NaiveDate)> = Vec::new();
    let mut days_off: Vec<ValidDate> = Vec::new();
    for (row, run, found) in rows {
        let Some(found) = found else {
            undated.push((row, run));
            continue;
        };
        match place_after(found.start, reference_of(row.source)) {
            Placement::Date(date) if in_frame(date) => {
                if row.own_date {
                    tables.add_date(&row, run, date);
                } else {
                    in_words.push((row.clone(), run, date));
                }
                days_off.extend(row.breaks_in_week(date, &found));
                placed_rows.push(row.dated(run, date, &found));
            }
            Placement::Date(_) => {
                drop(DropReason::OutsideFrame);
                rows_dropped += 1;
            }
            Placement::WeekdayMismatch => {
                out.another_year.push(AnotherYear {
                    kind: None,
                    evidence: row.evidence(false),
                });
                rows_dropped += 1;
            }
            Placement::AmbiguousYear => {
                drop(DropReason::AmbiguousYear);
                rows_dropped += 1;
            }
            Placement::Invalid => {
                drop(DropReason::DateNotInQuote);
                rows_dropped += 1;
            }
        }
    }
    // Without any date of a row's own, the dates in the rows' words are all there is.
    if !placed_rows.iter().any(|row| row.own_date) {
        for (row, run, date) in &in_words {
            tables.add_date(row, *run, *date);
        }
    }
    // A row without a number is its week's second lecture when the table's numbered row for
    // that week is in the same calendar week; else its number isn't in its words (V4).
    for (row, run, found) in unnumbered {
        match place_after(found.start, reference_of(row.source)) {
            Placement::Date(date) if in_frame(date) && tables.has_week_of(&row, run, date) => {
                placed_rows.push(row.dated(run, date, &found));
            }
            _ if row.row.carried => {}
            _ => {
                drop(DropReason::DateNotInQuote);
                rows_dropped += 1;
            }
        }
    }
    // The breaks of break rows, where no claim names that week's break.
    for row in &break_rows {
        let reference = reference_of(row.source);
        if let Some(found) = &row.found
            && !row.numbered
            && let Placement::Date(date) = place_after(found.start, reference)
        {
            days_off.extend(row.breaks_in_week(date, found));
        }
        let stated = row_break(row, reference)
            .filter(|found| in_frame(found.date) && found.end.is_none_or(in_frame));
        if !row.numbered
            && let Some(numbered) = tables.number_left_out(row)
        {
            out.noted_breaks.push(NotedBreak {
                span: stated.as_ref().map(ValidDate::span),
                numbered,
            });
        }
        days_off.extend(stated);
    }
    for stated in days_off {
        if out.dates.iter().any(|claim| covers_break(claim, &stated)) {
            out.confirming_rows.push(stated);
        } else {
            out.row_breaks.push(stated);
        }
    }
    let known = KnownDates::of(&out);
    for (row, run) in undated {
        let derived = tables.derive_start(&row, run, &known);
        let starts_on = match (derived, row.claimed) {
            // The reader gave a date the table's other rows don't support.
            (Some(derived), Some((_, month, day)))
                if (derived.month(), derived.day()) != (month, day) =>
            {
                drop(DropReason::DateNotInQuote);
                rows_dropped += 1;
                continue;
            }
            (derived, _) => derived,
        };
        placed_rows.push(ValidWeek {
            starts_on,
            monday: starts_on.map(week_of),
            evidence: row.evidence(starts_on.is_some()),
            ..row.undated(run)
        });
    }
    placed_rows.sort_by_key(|row| (row.run, row.week));
    let weekdays: HashMap<&str, Vec<Weekday>> = sources
        .values()
        .map(|source| {
            (
                &*source.material_id,
                forms::class_weekdays(&material_text(source)),
            )
        })
        .collect();
    let all_weekdays: Vec<Weekday> = weekdays.values().flatten().copied().collect();
    let rows: Vec<&ValidWeek> = placed_rows.iter().collect();
    let said = lists::Said {
        weekdays: &all_weekdays,
        ..lists::Said::default()
    };
    let (beside, _) = lists::beside(&rows, &said);
    for (row, beside) in placed_rows.iter_mut().zip(beside) {
        row.beside = beside;
    }
    lists::count_halves(&mut placed_rows);
    placed_rows.sort_by_key(|row| (row.run, row.week));
    lists::mark_weeks(placed_rows.iter_mut(), |material| &weekdays[material]);

    let mut tables: BTreeMap<(String, u32), Vec<&mut ValidWeek>> = BTreeMap::new();
    for row in placed_rows.iter_mut().filter(|row| !row.beside) {
        let table = (row.evidence.material_id.clone(), row.run);
        tables.entry(table).or_default().push(row);
    }
    for rows in tables.into_values() {
        let table: Vec<&ValidWeek> = rows.iter().map(|row| &**row).collect();
        if lists::is_practice(&table) {
            rows.into_iter().for_each(|row| row.work = Work::No);
        }
    }

    // V10: a table that lost more than half its rows goes as a whole.
    if rows_dropped * 2 > rows_total {
        *dropped.entry(DropReason::TableDropped).or_default() +=
            u32::try_from(placed_rows.len()).unwrap_or(u32::MAX);
        placed_rows.clear();
        out.row_breaks.clear();
        out.confirming_rows.clear();
        out.noted_breaks.clear();
        out.table_dropped = true;
    }
    out.weeks = placed_rows;

    // V10: the run as a whole.
    let has_first_class = out.dates.iter().any(|d| d.kind == ClaimKind::FirstClass)
        || out
            .weeks
            .iter()
            .any(|w| w.week <= 1 && w.starts_on.is_some());
    let claims_total = extraction.claims.len();
    let claims_kept =
        out.dates.len() + out.another_year.iter().filter(|a| a.kind.is_some()).count();
    let claims_lost = claims_total.saturating_sub(claims_kept);
    out.bad_output = !has_first_class || (claims_total > 0 && claims_lost * 2 > claims_total);

    out.dropped = dropped
        .into_iter()
        .map(|(reason, count)| DropCount { reason, count })
        .collect();
    out
}

/// When a material of another year was written: the term it states, when none it states is in
/// the course's frame; without one, the first of its full dates that a claim or a row uses,
/// when all of them are outside the frame.
fn own_year(
    source: &SourceMaterial,
    used: &[NaiveDate],
    in_frame: &impl Fn(NaiveDate) -> bool,
) -> Option<NaiveDate> {
    if used.iter().any(|date| in_frame(*date)) {
        return None;
    }
    let terms = own_terms(source);
    if terms.iter().any(|start| in_frame(*start)) {
        return None;
    }
    terms.first().or(used.iter().min()).copied()
}

/// Whether a material is the outline of an earlier year: its title or its heading gives an older
/// term as its own ("Syllabus_F25.pdf" does too), and nothing in it is of the course's year.
/// "Offered again in Fall 2026" and two full dates in the older term leave no doubt either. In doubt
/// it isn't: then it is read, and its year is listed.
pub(super) fn is_earlier_outline(source: &SourceMaterial, ctx: &ValidationContext) -> bool {
    // Between the start of the line or a mark, a course's code or a word for an outline, and the
    // same: "DEMO101, Fall 2025", "Syllabus Fall 2025", "Fall 2025 important dates". Not "first
    // taught in Fall 2025", "(curriculum of Fall 2025)", "the Fall 2025 award".
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:^|[,;:|–—·(-]|(?-u:\b)[a-z]{2,}\s?\d{2,}\w{0,4}|outline|syllabus|schedule|plan|timetable|calendar|dates|semester|cours|calendrier|horaire|大[纲綱]|\p{Han}\s)[\s*_#]*$",
        )
        .expect("valid regex")
    });
    static AFTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^[\s*_)]*(?:$|[.,;:|–—·-]|[\w\s]{0,30}(?:outline|syllabus|schedule|plan|timetable|calendar|dates)(?-u:\b)|\p{Han}{0,12}(?:大[纲綱]|日[历曆]))",
        )
        .expect("valid regex")
    });
    static OF_SOMETHING_ELSE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            concat!(
                r"(?i)(?-u:\b)(?:taught|offered|approved|revised|updated|adapted|curriculum|requirements|templates?|text|textbook|book|edition|printing|press|exams?|award",
                r"|mod[èe]les?|gabarit|plantilla|muster\w*|ausgabe|edici[óo]n)(?-u:\b)",
                // (Also "Kursvorlage"; "é" is no letter for that border.)
                r"|(?:vorlage|édition)(?-u:\b)|版|修[订訂]|制定|方案|模板",
            ),
        )
        .expect("valid regex")
    });
    // ("Syllabus_textbook_2024.pdf": a border is there only between words.)
    let title_words = ctx.own_name.title_words(&source.title).join(" ");
    static OFFERED_AGAIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\b(?:offered|given|taught|held|available|runs?|running)\b[\w\s]{0,20}\b(?:again|next)\b|\b(?:again|next)\s(?:\w+\s){0,2}(?:offered|given|taught|held|available|offering|runs?)\b|wieder\s+angeboten|(?:à|de)\s+nouveau\s+(?:offert|donné)|(?:offert|donné)\s+(?:à|de)\s+nouveau|(?:再次|下次|下一次)[开開]",
        )
        .expect("valid regex")
    });
    let heading = |line: &str| {
        let term = stated_terms(line).next()?;
        let (before, after) = line.split_once(term)?;
        let aside = before.rsplit_once('(').map_or("", |(_, aside)| aside);
        let own = BEFORE.is_match(before)
            && AFTER.is_match(after)
            && (aside.trim().is_empty() || aside.contains(')'))
            && !OF_SOMETHING_ELSE.is_match(line);
        own.then(|| stated_term_start(term))?
    };
    let text = material_text(source);
    let lines = || {
        let lines = text.lines().filter(|line| !line.trim().is_empty());
        std::iter::once(source.title.as_str()).chain(lines)
    };
    let frame = ctx.frame();
    let in_frame = |date: NaiveDate| frame.start <= date && date <= frame.end;
    // The last term or year in its title, whether that is over when this course begins, and
    // whether it is this course's.
    let by_title = ctx.teaching_start.and_then(|start| {
        let year = outline_year(&source.title, &ctx.own_name, start)?;
        let before = add_days(start, -FRAME_BEFORE_DAYS);
        Some((year, before, year.begins_by < before, year.is_of(start)))
    });
    let own = match (lines().take(HEADING_LINES + 1).find_map(heading), by_title) {
        // "Syllabus_F26.pdf": its heading is a leftover. ("Syllabus_W26.pdf" says nothing for one
        // of the fall before.)
        (Some(own), Some((year, _, _, true))) if !year.is_of(own) => None,
        (Some(own), _) => Some(own).filter(|own| *own < frame.start),
        (None, Some((year, _, true, _))) if !OF_SOMETHING_ELSE.is_match(&title_words) => {
            Some(year.from)
        }
        (None, _) => None,
    };
    let Some(own) = own else {
        return false;
    };
    let full =
        |on: &DateMention| NaiveDate::from_ymd_opt(on.start.year?, on.start.month, on.start.day);
    // (The frame of a course without a known term may begin inside the older one.)
    let (older, others): (Vec<_>, Vec<_>) = dates_in(&normalise(&text), numeric_order(&text))
        .iter()
        .filter_map(full)
        .partition(|date| {
            (0..OLDER_TERM_DAYS).contains(&days_between(own, *date))
                || by_title.is_some_and(|(year, before, ..)| year.has(*date) && *date < before)
        });
    let this_years = |line: &&str| {
        stated_terms(line)
            .filter_map(stated_term_start)
            .any(in_frame)
    };
    let named =
        |line: &str| heading(line).is_some() || older.len() < 2 && !OFFERED_AGAIN.is_match(line);
    !others.into_iter().any(in_frame) && !lines().filter(this_years).any(named)
}

/// When the terms a material states begin.
fn own_terms(source: &SourceMaterial) -> Vec<NaiveDate> {
    let text = format!("{}\n{}", source.title, material_text(source));
    stated_terms(&text).filter_map(stated_term_start).collect()
}

/// A quote and the date(s) it states.
#[derive(Clone, Debug)]
struct Found {
    start: PartialDate,
    end: Option<PartialDate>,
    /// One date that stands for a whole week off.
    whole_week: Option<WeekOff>,
    /// `ValidDate::week_of`.
    week_of: bool,
    /// The words around the date name a break.
    named: bool,
    /// The end is the day before the classes go on.
    until_return: bool,
    /// The date is one of these days of a row's week ("no class on Monday").
    weekdays: Vec<Weekday>,
    part: Option<usize>,
}

/// How one date names a whole week off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WeekOff {
    /// "Spring break: March 9": its first day perhaps, or the only one.
    Around,
    /// "Reading week: October 27", "no class the week of October 26": the week it is in.
    Whole,
    /// "Reading week begins October 25".
    Begins,
}

impl WeekOff {
    /// The week of one mention, by the words before it.
    fn of(text: &str, mention: &DateMention) -> WeekOff {
        if wording::says_begins(text, mention) {
            WeekOff::Begins
        } else if wording::is_week_of(text, mention) || wording::is_named_week(text) {
            WeekOff::Whole
        } else {
            WeekOff::Around
        }
    }

    /// Monday to Friday of the week; one that begins later in its week, from that day.
    fn around(self, date: NaiveDate) -> DateSpan {
        let monday = match (self, date.weekday()) {
            (WeekOff::Begins, Weekday::Thu | Weekday::Fri | Weekday::Sat) => {
                add_days(monday_of(date), 7)
            }
            _ => week_of(date),
        };
        let start = match self {
            WeekOff::Begins => date.max(monday),
            WeekOff::Around | WeekOff::Whole => monday,
        };
        DateSpan {
            start,
            end: add_days(monday, 4),
        }
    }
}

/// The Monday of a schedule row's week. "Sat Sept 19 – Fri Sept 25" is the week that starts on
/// Monday; "Sat Sept 19" isn't.
pub(super) fn rows_monday(own: DateSpan) -> NaiveDate {
    if own.start.weekday() == Weekday::Sat && days_between(own.start, own.end) >= 2 {
        add_days(own.start, 2)
    } else {
        week_of(own.start)
    }
}

/// The Monday of the week a day of class belongs to: Monday to Saturday; a Sunday opens the
/// next one, as in the app's count (`week_one_monday`).
fn week_of(date: NaiveDate) -> NaiveDate {
    if date.weekday() == Weekday::Sun {
        add_days(date, 1)
    } else {
        monday_of(date)
    }
}

/// V2–V4 for one claim.
fn check_claim<'a>(
    claim: &ExtractedClaim,
    sources: &'a HashMap<String, SourceMaterial>,
) -> Result<(&'a SourceMaterial, Found), DropReason> {
    let source = sources
        .get(&claim.source)
        .ok_or(DropReason::UnknownSource)?;
    let part = supported_quote(source, &claim.quote)?;
    let claimed = parse_claimed(&claim.date).ok_or(DropReason::DateNotInQuote)?;
    let claimed_end = match &claim.end_date {
        Some(end) => Some(parse_claimed(end).ok_or(DropReason::DateNotInQuote)?),
        None => None,
    };
    // A stretch of one day says no more than the day.
    let claimed_end = claimed_end.filter(|end| *end != claimed);
    let order = numeric_order(&material_text(source));
    let words = original_text(source, &claim.quote);
    let text = &words.text;
    let mut found = claim_dates(claim.kind, text, order, claimed, claimed_end)
        .or_else(|| {
            claim_dates(
                claim.kind,
                &normalise(&claim.quote),
                order,
                claimed,
                claimed_end,
            )
        })
        .ok_or(DropReason::DateNotInQuote)?;
    found.part = part;
    // "… during reading week, from October 26 to October 30": the quote may be the days only.
    let statement = wording::statement(&words.before, text, &words.after);
    let dates = dates_in(&statement, order);
    let own = dates
        .iter()
        .find(|m| (m.start.month, m.start.day) == (found.start.month, found.start.day));
    let is_class = matches!(claim.kind, ClaimKind::FirstClass | ClaimKind::LastClass);
    if let Some(own) = own.filter(|_| is_class) {
        found.week_of = wording::is_week_of(&statement, own);
    }
    if claim.kind == ClaimKind::Break {
        found.named = wording::mentions_break(&statement);
    }
    Ok((source, found))
}

/// The day before, without a weekday (one of a year without a leap day, when none is written).
fn day_before(date: PartialDate) -> Option<PartialDate> {
    let day = NaiveDate::from_ymd_opt(date.year.unwrap_or(2001), date.month, date.day)?;
    let before = day.pred_opt()?;
    Some(PartialDate {
        year: date.year.map(|_| before.year()),
        month: before.month(),
        day: before.day(),
        weekday: None,
    })
}

/// The words of a quote as the material writes them, and what stands around them (a quote that
/// spans pages: the quote as it is).
fn original_text(source: &SourceMaterial, quote: &str) -> OriginalWords {
    match original_words(&source.parts, quote) {
        Some(words) => OriginalWords {
            before: normalise(&words.before),
            text: normalise(&words.text),
            after: normalise(&words.after),
        },
        None => OriginalWords {
            before: String::new(),
            text: normalise(quote),
            after: String::new(),
        },
    }
}

/// A quote with the ends of its lines, where a long line of the material goes on in the next one:
/// what stands beside an exam's name there may be about something else (`forms::exam_date`).
fn with_line_ends(source: &SourceMaterial, quote: &str) -> String {
    let words = original_text(source, quote);
    let mut line = words.before.lines().next_back().unwrap_or_default().len();
    if words.before.ends_with('\n') {
        line = 0;
    }
    let all = [&words.before[..], &words.text].concat();
    let mut line = words.before.len() - line;
    let mut cut = String::new();
    let mut runs_on = false;
    for (at, c) in words.text.char_indices() {
        let end = words.before.len() + at;
        if c == '\n' {
            let goes_on = wording::runs_on(&all[line..end]);
            line = end + 1;
            runs_on |= goes_on;
            cut.push(if goes_on { '\n' } else { ' ' });
        } else {
            cut.push(c);
        }
    }
    // (A date that the line's end cuts in two is one.)
    let dates = |text: &str| dates_in(text, None).len();
    match runs_on && dates(&cut) == dates(&cut.replace('\n', " ")) {
        true => cut,
        false => quote.to_string(),
    }
}

/// V4: the dates in `text` that a claim names, beside words that fit it. A day on which
/// something is due is no class and no break.
fn claim_dates(
    kind: ClaimKind,
    text: &str,
    order: Option<NumericOrder>,
    claimed: Claimed,
    claimed_end: Option<Claimed>,
) -> Option<Found> {
    let all = dates_in(text, order);
    let mentions: Vec<&DateMention> = all
        .iter()
        .filter(|mention| !wording::is_deadline_for(kind, text, mention))
        .collect();
    let found = |start, end, whole_week| Found {
        start,
        end,
        whole_week,
        week_of: false,
        named: true,
        until_return: false,
        weekdays: Vec::new(),
        part: None,
    };
    // "Week 6 (Oct 12–16): Cells; no class on October 12": that day only.
    if kind == ClaimKind::Break {
        let row = wording::week_dates(text, None, order);
        let own = row.dates.first();
        let mut off = wording::days_off_in(text, &row, order);
        off.retain(|off| off.beside);
        if !off.is_empty() {
            let date = off.iter().find_map(|off| match &off.day {
                OffDay::Date(day) if same_day(&day.start, claimed) => Some(day),
                _ => None,
            });
            let weekdays = off.iter().filter_map(|off| match off.day {
                OffDay::Weekday(day) => Some(day),
                OffDay::Date(_) => None,
            });
            let weekdays: Vec<Weekday> = weekdays.collect();
            let (year, month, day) = claimed;
            let on = PartialDate {
                year,
                month,
                day,
                weekday: None,
            };
            let in_week = |own: Option<&DateMention>| {
                let near = |from, to| days_to(from, to).is_some_and(|days| days < 7);
                own.is_some_and(|own| near(&own.start, &on) || near(&on, &own.start))
            };
            return match date {
                Some(date) => Some(found(date.start, date.end, None)),
                None if weekdays.is_empty() || !in_week(own) => None,
                None => Some(Found {
                    weekdays,
                    ..found(on, None, None)
                }),
            };
        }
    }
    let Some(start) = mentions.iter().find(|m| same_day(&m.start, claimed)) else {
        // "Lectures run from September 9 to December 9": the last class is the range's end.
        let ends = matches!(kind, ClaimKind::LastClass | ClaimKind::TermEnd);
        let mut range_ends = mentions.iter().filter_map(|m| m.end);
        return range_ends
            .find(|end| ends && claimed_end.is_none() && same_day(end, claimed))
            .map(|end| found(end, None, None));
    };
    // "Fall break begins October 26, and classes resume on October 29", or "ends on October 28".
    let begins = wording::says_begins(text, start);
    if kind == ClaimKind::Break && start.end.is_none() && (begins || !wording::is_named_week(text))
    {
        let mut later = all.iter().filter(|m| m.range.start > start.range.end);
        if let Some(back) = later.clone().find(|m| wording::is_return(text, m)) {
            return day_before(back.start).map(|end| Found {
                until_return: true,
                ..found(start.start, Some(end), None)
            });
        }
        if let Some(last) = later.find(|m| begins && wording::says_ends(text, m)) {
            return Some(found(start.start, Some(last.start), None));
        }
    }
    let names_week = kind == ClaimKind::Break
        && start.end.is_none()
        && (wording::is_break_weeks_date(text, start, &all)
            || wording::is_break_rows_date(text, start, order));
    let whole_week = || names_week.then(|| WeekOff::of(text, start));
    match claimed_end {
        None if kind == ClaimKind::Break => Some(found(start.start, start.end, whole_week())),
        None => Some(found(start.start, None, None)),
        Some(end) => {
            if let Some(range_end) = start.end.filter(|e| same_day(e, end)) {
                return Some(found(start.start, Some(range_end), None));
            }
            if let Some(separate) = mentions.iter().find(|m| same_day(&m.start, end)) {
                return Some(found(start.start, Some(separate.start), None));
            }
            // "Reading week: October 26", read as the 26th to the 30th.
            let (_, month, day) = end;
            let end = PartialDate {
                year: None,
                month,
                day,
                weekday: None,
            };
            let days = days_to(&start.start, &end).filter(|days| (1..7).contains(days));
            days.and_then(|_| whole_week())
                .map(|week| found(start.start, None, Some(week)))
        }
    }
}

/// Days from one date to the next time the other comes.
pub(super) fn days_to(from: &PartialDate, to: &PartialDate) -> Option<i64> {
    // Any common year: only days close together are asked about.
    let year = from.year.unwrap_or(2027);
    let start = NaiveDate::from_ymd_opt(year, from.month, from.day)?;
    let Placement::Date(end) = place_end(
        PartialDate {
            year: None,
            weekday: None,
            ..*to
        },
        start,
    ) else {
        return None;
    };
    Some(days_between(start, end))
}

/// A row that passed V2 and V3, and whose words state its week (or no week at all).
#[derive(Clone, Debug)]
struct CheckedRow<'a> {
    row: &'a ExtractedWeek,
    source: &'a SourceMaterial,
    week: u32,
    /// The week number is in the row's words.
    numbered: bool,
    kind: WeekKind,
    /// `ValidWeek::week_off`.
    week_off: Option<bool>,
    /// The row's date, when its words state it.
    found: Option<Found>,
    /// `ValidWeek::own_date`.
    own_date: bool,
    /// The date the reader gave, unless the row's words say it is something else's.
    claimed: Option<Claimed>,
    /// The break its words state, if it is a break's row.
    states: Option<Found>,
    /// The days it calls off in its week of classes.
    days_off: Vec<wording::DayOff>,
    /// `ValidWeek::two_days`.
    two_days: bool,
    /// The last day in its words, where none of them is the week's.
    last: Option<PartialDate>,
    /// By when something is due, where that stands right after the number (`WeekDates::due`).
    due: Option<Found>,
    /// Where the row is in its material (`quote_position`).
    position: Option<usize>,
    place: Option<RowPlace>,
    part: Option<usize>,
}

impl CheckedRow<'_> {
    fn evidence(&self, derived: bool) -> DateEvidence {
        evidence(self.source, self.part, &self.row.quote, derived)
    }

    fn undated(&self, run: u32) -> ValidWeek {
        let topic = self.row.topic.as_deref();
        ValidWeek {
            week: self.week,
            run,
            starts_on: None,
            monday: None,
            kind: self.kind,
            week_off: self.week_off,
            called_off: None,
            own_date: false,
            week_of: false,
            work: forms::work(&normalise(&self.row.quote)),
            beside: false,
            two_days: self.two_days,
            place: self.place.clone(),
            topic: topic.map(|topic| clean(topic, MAX_TOPIC_CHARS)),
            evidence: self.evidence(false),
            published_at: self.source.published_at,
        }
    }

    /// The Monday of the week that starts on `date`.
    fn monday(date: NaiveDate, found: &Found) -> NaiveDate {
        let end = match found.end.map(|end| place_end(end, date)) {
            Some(Placement::Date(end)) => end,
            _ => date,
        };
        rows_monday(DateSpan { start: date, end })
    }

    /// The days its words call off in its week (`found`, from `date` on).
    fn breaks_in_week(&self, date: NaiveDate, found: &Found) -> Vec<ValidDate> {
        let monday = Self::monday(date, found);
        let quote = &self.row.quote;
        let (name, phrase) = (wording::break_week(quote), break_phrase(quote));
        let days = self.days_off.iter().filter_map(|off| {
            let (date, end) = off.day.placed(monday)?;
            // A week off keeps its name: "No classes (reading week)". One day of it has none.
            let start = date;
            let is_long = weekdays(DateSpan {
                start,
                end: end.unwrap_or(date),
            }) >= LONG_BREAK_WEEKDAYS;
            let label = match is_long {
                true => name.or(phrase),
                false => phrase.or(name),
            };
            Some(ValidDate {
                kind: ClaimKind::Break,
                date,
                end,
                label: clean(label.unwrap_or(quote), MAX_LABEL_CHARS),
                evidence: self.evidence(false),
                published_at: self.source.published_at,
                week_of: false,
                named: true,
                day: None,
            })
        });
        days.collect()
    }

    /// The row with the date its words state.
    fn dated(&self, run: u32, date: NaiveDate, found: &Found) -> ValidWeek {
        let monday = Self::monday(date, found);
        let mut off = self
            .days_off
            .iter()
            .filter_map(|off| off.day.placed(monday));
        let is_off = off.any(|(start, end)| start <= date && date <= end.unwrap_or(start));
        ValidWeek {
            called_off: (!self.days_off.is_empty()).then_some(is_off),
            starts_on: Some(date),
            monday: Some(monday),
            own_date: self.own_date,
            week_of: found.week_of || found.end.is_some() || date.weekday() == Weekday::Sun,
            ..self.undated(run)
        }
    }
}

/// V2–V4 for one row: the week number, and the row's own date when its words state it. The
/// reader gave it `times` before.
fn check_row<'a>(
    row: &'a ExtractedWeek,
    times: usize,
    sources: &'a HashMap<String, SourceMaterial>,
) -> Result<CheckedRow<'a>, DropReason> {
    let source = sources.get(&row.source).ok_or(DropReason::UnknownSource)?;
    let part = supported_quote(source, &row.quote)?;
    if !(0..=MAX_ROW_WEEK).contains(&row.week) {
        return Err(DropReason::DateNotInQuote);
    }
    let week = u32::try_from(row.week).map_err(|_| DropReason::DateNotInQuote)?;
    let claimed = match row.starts_on.as_deref().map(parse_claimed) {
        Some(None) => return Err(DropReason::DateNotInQuote),
        claimed => claimed.flatten(),
    };
    // The week: a token in the row, or a bare leading number under a Week header found in
    // the same material before the row (review finding 4).
    let position = quote_position(&source.parts, &row.quote);
    let header = match &row.header_quote {
        Some(header) => {
            supported_quote(source, header)?;
            let before = quote_position(&source.parts, header)
                .zip(position)
                .is_some_and(|(header, row)| header < row);
            before.then(|| header.clone())
        }
        // The reader left it out: the text's own header line before the row.
        None if week_number(&row.quote).is_none() => week_header_before(source, &row.quote),
        None => None,
    };
    let order = numeric_order(&material_text(source));
    let OriginalWords {
        text,
        before,
        after,
    } = original_text(source, &row.quote);
    // (A quote ends with its line, or where it has no room for more.)
    let rest = after.lines().next().filter(|_| !text.contains('\n'));
    let line = [&text[..], rest.unwrap_or_default()].concat();
    let given = row.header_quote.as_ref().filter(|_| header.is_some());
    let headings = given
        .and_then(|given| wording::heading_cells(&original_text(source, given).text))
        .or_else(|| wording::headings_of(&text, &before));
    let title = wording::title(&before);
    let mentions = dates_in(&text, order);
    let opens_with_date = mentions
        .first()
        .is_some_and(|first| !text[..first.range.start].chars().any(char::is_alphanumeric));
    // "28 oct. | Semaine de lecture": 28 is a day.
    let named = || {
        leading_week_number(&row.quote, header.as_deref())
            .filter(|_| !opens_with_date || week_number(&row.quote).is_some())
    };
    let number = wording::row_number(&text, headings.as_deref()).or_else(named);
    if number.is_some_and(|number| number != week) {
        return Err(DropReason::DateNotInQuote);
    }
    let week_dates = wording::week_dates(&text, headings.as_deref(), order);
    // "Cells; no class on Monday": classes, and a day off.
    let mut days_off = wording::days_off_in(&text, &week_dates, order);
    days_off.retain(|off| off.beside);
    let kind = match row.kind {
        _ if !days_off.is_empty() => WeekKind::Teaching,
        // A reading week the reader took for a week of classes.
        WeekKind::Teaching if wording::names_week_off(&text, order) => WeekKind::Break,
        kind => kind,
    };
    let wording::WeekDates { dates, own, due } = week_dates;
    let last = mentions.last().filter(|_| dates.is_empty());
    let last = last.map(|mention| mention.start);
    let of = |mention: &DateMention| Found {
        start: mention.start,
        end: mention.end,
        whole_week: None,
        week_of: false,
        named: true,
        until_return: false,
        weekdays: Vec::new(),
        part,
    };
    let (found, claimed) = match claimed {
        None => (None, None),
        Some(day) => match dates.iter().find(|m| same_day(&m.start, day)) {
            Some(mention) => {
                let week_of = forms::is_a_weeks(&text, mention, headings.as_deref(), title);
                let found = of(mention);
                (Some(Found { week_of, ..found }), claimed)
            }
            // The date in the row's words is when something is due: not the week's.
            None if mentions.iter().any(|m| same_day(&m.start, day)) => (None, None),
            None => (None, claimed),
        },
    };
    Ok(CheckedRow {
        row,
        source,
        week,
        numbered: number.is_some(),
        kind,
        week_off: wording::week_off(kind, &text),
        found,
        own_date: own,
        claimed,
        states: (kind == WeekKind::Break)
            .then(|| break_words(&text, headings.as_deref(), order))
            .flatten(),
        days_off,
        two_days: has_two_days(&line),
        last,
        due: due.map(|mention| Found {
            week_of: true,
            ..of(&mention)
        }),
        position,
        place: position.map(|_| {
            let mut again = after.match_indices(&text).map(|(at, _)| at);
            match times.checked_sub(1).and_then(|times| again.nth(times)) {
                Some(at) => RowPlace::of(&[&before, &text, &after[..at]].concat(), &text, order),
                None => RowPlace::of(&before, &text, order),
            }
        }),
        part,
    })
}

/// Whether a row's words hold more than one day.
fn has_two_days(line: &str) -> bool {
    // (The order of "12/1 & 12/3" is the material's; here they only have to be two.)
    let orders = [
        None,
        Some(NumericOrder::MonthFirst),
        Some(NumericOrder::DayFirst),
    ];
    orders.into_iter().any(|order| {
        let dates = dates_in(line, order);
        let days = dates.iter().flat_map(|date| [Some(date.start), date.end]);
        let days: HashSet<(u32, u32)> = days.flatten().map(|day| (day.month, day.day)).collect();
        days.len() > 1
    })
}

/// Whether a line heads a week column: it starts with the word for week and has no number ("Week |
/// Topic | Date", "Week  Date", "周次"). Between bars or tabs, its other cells may be long or have
/// numbers ("Week | Date | Readings (2 a week)"), but not be numbers or days ("Week | Oct 26–30 |
/// Reading week"). The columns before it may have no heading.
pub(super) fn heads_week_column(line: &str) -> bool {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^[\s|*#_]*(?:(?:week|wk|semaine|sem)(?-u:\b)|[周週])[^\d]*$")
            .expect("valid regex")
    });
    let cells = line.trim_matches(['|', ' ']).split(['|', '\t']);
    let mut cells = cells.skip_while(|cell| cell.trim().is_empty());
    let first = cells.next().unwrap_or_default();
    let is_day = |cell: &str| {
        let day = dates_in(cell, None).into_iter().next();
        day.is_some_and(|day| !cell[..day.range.start].contains(char::is_alphabetic))
    };
    let is_value = |cell: &str| wording::cell_number(cell).is_some() || is_day(cell);
    first.chars().count() <= MAX_HEADER_CHARS && HEADER.is_match(first) && !cells.any(is_value)
}

/// The nearest line before `row` that heads a week column.
fn week_header_before(source: &SourceMaterial, row: &str) -> Option<String> {
    let row_at = quote_position(&source.parts, row)?;
    let mut before = 0;
    let mut header = None;
    for line in source.parts.iter().flat_map(|part| part.text.lines()) {
        if before >= row_at {
            break;
        }
        if heads_week_column(line) {
            header = Some(line.trim().to_string());
        }
        before += match_form(line)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count();
    }
    header
}

/// The break a row of kind `break` states in its own words: its one range; or its one date (or
/// the class days of one week), as the week around it when the words name a week's break, else
/// as that day when they say there is no class.
fn break_words(
    text: &str,
    headings: Option<&[String]>,
    order: Option<NumericOrder>,
) -> Option<Found> {
    let mentions = wording::break_dates(text, headings, order);
    let found = |mention: &DateMention, whole_week| Found {
        start: mention.start,
        end: mention.end,
        whole_week,
        week_of: false,
        named: wording::mentions_break(text),
        until_return: false,
        weekdays: Vec::new(),
        part: None,
    };
    let ranges: Vec<&DateMention> = mentions.iter().filter(|m| m.end.is_some()).collect();
    if let [range] = ranges[..] {
        return Some(found(range, None));
    }
    let (first, last) = (mentions.first()?, mentions.last()?);
    let one_week = || days_to(&first.start, &last.start).is_some_and(|days| days < 7);
    if ranges.is_empty() && wording::break_week(text).is_some() && one_week() {
        return Some(found(first, Some(WeekOff::of(text, first))));
    }
    (ranges.is_empty() && mentions.len() == 1 && wording::mentions_break(text))
        .then(|| found(first, None))
}

/// The break of a break row, with its years (V5).
fn row_break(row: &CheckedRow<'_>, reference: NaiveDate) -> Option<ValidDate> {
    let words = row.states.as_ref()?;
    let Placement::Date(date) = place_after(words.start, reference) else {
        return None;
    };
    let end = match words.end.map(|end| place_end(end, date)) {
        None => None,
        Some(Placement::Date(end)) => Some(end),
        Some(_) => return None,
    };
    let day = (words.whole_week == Some(WeekOff::Around)).then_some(date);
    let (date, end) = match words.whole_week {
        Some(week) => {
            let span = week.around(date);
            (span.start, Some(span.end))
        }
        None => (date, end),
    };
    // The words that name the break: the reader's topic, or the row's own.
    let quote = &row.row.quote;
    let topic = row.row.topic.as_deref().filter(|t| !t.trim().is_empty());
    let label = topic
        .filter(|topic| wording::mentions_break(topic))
        .or_else(|| wording::break_week(quote))
        .or_else(|| break_phrase(quote))
        .or(topic);
    Some(ValidDate {
        kind: ClaimKind::Break,
        date,
        end,
        label: clean(label.unwrap_or(quote), MAX_LABEL_CHARS),
        evidence: row.evidence(words.whole_week.is_some()),
        published_at: row.source.published_at,
        week_of: false,
        named: words.named,
        day,
    })
}

/// Whether a claim already names the break a row states. A row that writes out a whole week
/// where the claim has a day says something else: both are kept, for the student to choose.
fn covers_break(claim: &ValidDate, row: &ValidDate) -> bool {
    let (claimed, stated) = (claim.span(), row.span());
    let makes_week = |span: &DateSpan| makes_break_week(span, monday_of(stated.start));
    claim.kind == ClaimKind::Break
        && claimed.start <= stated.end
        && stated.start <= claimed.end
        && (row.evidence.derived || makes_week(&claimed) || !makes_week(&stated))
}

/// V3: the quote's length, and where it is in the material.
fn supported_quote(source: &SourceMaterial, quote: &str) -> Result<Option<usize>, DropReason> {
    let length = quote.trim().chars().count();
    if !(MIN_QUOTE_CHARS..=MAX_QUOTE_CHARS).contains(&length) {
        return Err(DropReason::UnsupportedQuote);
    }
    find_quote(&source.parts, quote)
        .map(|found| found.part)
        .ok_or(DropReason::UnsupportedQuote)
}

fn material_text(source: &SourceMaterial) -> String {
    source
        .parts
        .iter()
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A date as the reader gave it: year, month and day.
pub(super) type Claimed = (Option<i32>, u32, u32);

/// "2026-09-08", "09-08" or "--09-08" → (year, month, day).
pub(super) fn parse_claimed(text: &str) -> Option<Claimed> {
    static CLAIMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?:(?P<y>\d{4})-|--)?(?P<m>\d{1,2})-(?P<d>\d{1,2})\s*$")
            .expect("valid regex")
    });
    let captures = CLAIMED.captures(text)?;
    let year = captures.name("y").and_then(|m| m.as_str().parse().ok());
    let month: u32 = captures["m"].parse().ok()?;
    let day: u32 = captures["d"].parse().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((year, month, day))
}

/// Whether the words state the claimed day. A year written in them must equal a claimed one.
fn same_day(words: &PartialDate, (year, month, day): Claimed) -> bool {
    (words.month, words.day) == (month, day)
        && match (words.year, year) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
}

/// What a derived week must fit: it is no break week the table leaves out, and stays in its
/// half of the course.
struct KnownDates {
    breaks: Vec<DateSpan>,
    /// The first class of each half (other readings of the same one left out).
    firsts: Vec<NaiveDate>,
    lasts: Vec<NaiveDate>,
}

/// One table (a material's rows; a second half that starts again at Week 1 is its own), for the
/// dates its rows don't state.
#[derive(Debug, Default)]
struct Table {
    /// The numbers the reader listed: whether the row's week is off (`ValidWeek::week_off`).
    numbers: BTreeMap<u32, Option<bool>>,
    /// The rows that state their own date.
    dated: BTreeMap<u32, NaiveDate>,
}

/// The tables of an extraction, by material and run.
#[derive(Debug, Default)]
struct Tables {
    tables: BTreeMap<(String, u32), Table>,
    /// The last number and run listed, by material.
    last: HashMap<String, (u32, u32)>,
    /// The last own date of each run, as the rows give it.
    last_day: HashMap<(String, u32), PartialDate>,
    /// Where each numbered row is: its material, its place there, its number.
    places: Vec<(String, usize, u32)>,
}

impl Tables {
    /// List a row's number, in the reader's order; the run it belongs to.
    fn list(&mut self, row: &ExtractedWeek, checked: Option<&CheckedRow<'_>>) -> u32 {
        let week = u32::try_from(row.week).unwrap_or(0);
        let (before, mut run) = self.last.get(&row.source).copied().unwrap_or((0, 0));
        let own = checked.filter(|checked| checked.own_date);
        let day = own.and_then(|checked| Some(checked.found.as_ref()?.start));
        // A second half begins after the first one ends. (Deadlines above the schedule, which may
        // have no other days.)
        let last_day = self.last_day.get(&(row.source.clone(), run));
        let is_later = day.as_ref().zip(last_day).is_none_or(|(day, last)| {
            let day_of_year = |date: &PartialDate| i64::from(date.month) * 31 + i64::from(date.day);
            (1..=186).contains(&(day_of_year(day) - day_of_year(last)).rem_euclid(12 * 31))
        });
        // Rows without any day are a half if they number most of its weeks ("Week | Assessment | Due"
        // above the schedule has a few).
        let numbers = self.tables.get(&(row.source.clone(), run));
        let numbers = numbers.map_or(0, |table| table.numbers.len());
        let is_half = last_day.is_some() || numbers * 2 >= before as usize;
        if week <= 1 && before >= MIN_RUN_WEEKS && is_later && is_half {
            run += 1;
        }
        self.last.insert(row.source.clone(), (week, run));
        if let Some(day) = day.or(checked.and_then(|checked| checked.last)) {
            self.last_day.insert((row.source.clone(), run), day);
        }
        let week_off = match checked {
            Some(checked) => checked.week_off,
            None => wording::week_off(row.kind, &normalise(&row.quote)),
        };
        if let Some(checked) = checked.filter(|checked| checked.numbered)
            && let Some(place) = checked.position
        {
            let material = checked.source.material_id.clone();
            self.places.push((material, place, week));
        }
        let table = self.tables.entry((row.source.clone(), run)).or_default();
        table
            .numbers
            .entry(week)
            .and_modify(|known| *known = known.filter(|known| week_off == Some(*known)))
            .or_insert(week_off);
        run
    }

    /// What a break row without a number tells: the rows around it leave a number out for the
    /// break (true), or go on past it (false).
    fn number_left_out(&self, row: &CheckedRow<'_>) -> Option<bool> {
        let at = row.position?;
        let rows = || {
            let of_material =
                |(material, ..): &&(String, usize, u32)| *material == row.source.material_id;
            self.places.iter().filter(of_material)
        };
        let before = rows()
            .filter(|(_, place, _)| *place < at)
            .max_by_key(|(_, place, _)| *place)?;
        let after = rows()
            .filter(|(_, place, _)| *place > at)
            .min_by_key(|(_, place, _)| *place)?;
        match after.2.checked_sub(before.2)? {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    fn add_date(&mut self, row: &CheckedRow<'_>, run: u32, date: NaiveDate) {
        let key = (row.row.source.clone(), run);
        let dated = &mut self.tables.entry(key).or_default().dated;
        let first = dated.entry(row.week).or_insert(date);
        *first = (*first).min(date);
    }

    /// Whether the table's own row for the week of `row` is in the calendar week of `date`.
    fn has_week_of(&self, row: &CheckedRow<'_>, run: u32, date: NaiveDate) -> bool {
        self.tables
            .get(&(row.row.source.clone(), run))
            .and_then(|table| table.dated.get(&row.week))
            .is_some_and(|first| week_of(*first) == week_of(date))
    }

    /// The start of a row without a date from the dated rows of its table. From both sides when
    /// there are rows on both; they must agree.
    fn derive_start(
        &self,
        row: &CheckedRow<'_>,
        run: u32,
        known: &KnownDates,
    ) -> Option<NaiveDate> {
        let week = row.week;
        let table = self.tables.get(&(row.row.source.clone(), run))?;
        if let Some(same_week) = table.dated.get(&week) {
            return Some(*same_week);
        }
        let on = match table.dated.range(..week).next_back() {
            Some((from, date)) => Some(table.count_on((*from, *date), week, known)?),
            None => None,
        };
        let back = match table.dated.range(week..).next() {
            Some((from, date)) => Some(table.count_back((*from, *date), week, known)?),
            None => None,
        };
        match (on, back) {
            (Some(on), Some(back)) => (week_of(on) == week_of(back)).then_some(on),
            (on, back) => on.or(back),
        }
    }
}

impl Table {
    /// Whether the table numbers a break week that would be week `number`: its row says so. A
    /// number the table doesn't list may be the break's or just left out: not known.
    fn numbers_break(&self, number: u32) -> Option<bool> {
        self.numbers.get(&number).copied().flatten()
    }

    /// Weeks after a dated row: one number a week, past the breaks the table doesn't number.
    fn count_on(
        &self,
        (mut number, from): (u32, NaiveDate),
        week: u32,
        known: &KnownDates,
    ) -> Option<NaiveDate> {
        let mut date = from;
        while number < week {
            date = add_days(date, 7);
            if !known.is_break_week(date) || self.numbers_break(number + 1)? {
                number += 1;
            }
        }
        known.same_half(from, date).then_some(date)
    }

    /// Weeks before a dated row, the same way.
    fn count_back(
        &self,
        (mut number, from): (u32, NaiveDate),
        week: u32,
        known: &KnownDates,
    ) -> Option<NaiveDate> {
        let mut date = from;
        while number > week {
            date = add_days(date, -7);
            if !known.is_break_week(date) || self.numbers_break(number - 1)? {
                number -= 1;
            }
        }
        known.same_half(date, from).then_some(date)
    }
}

impl KnownDates {
    fn of(validated: &Validated) -> KnownDates {
        let dates = |kind: ClaimKind| -> Vec<NaiveDate> {
            let of_kind = validated.dates.iter().filter(|d| d.kind == kind);
            of_kind.map(|d| d.date).collect()
        };
        let mut firsts = dates(ClaimKind::FirstClass);
        firsts.sort();
        let mut halves: Vec<NaiveDate> = Vec::new();
        let mut last_read = None;
        for first in firsts {
            if last_read.is_none_or(|last| days_between(last, first) > SEGMENT_GAP_DAYS) {
                halves.push(first);
            }
            last_read = Some(first);
        }
        KnownDates {
            breaks: validated
                .dates
                .iter()
                .chain(&validated.row_breaks)
                .filter(|d| d.kind == ClaimKind::Break)
                .map(ValidDate::span)
                .collect(),
            firsts: halves,
            lasts: dates(ClaimKind::LastClass),
        }
    }

    fn is_break_week(&self, date: NaiveDate) -> bool {
        let monday = week_of(date);
        self.breaks
            .iter()
            .any(|span| makes_break_week(span, monday))
    }

    /// Whether no last class ends, and no half starts, between two weeks of one table: a count
    /// doesn't go on past the last class, into the other half, or before the first class.
    fn same_half(&self, earlier: NaiveDate, later: NaiveDate) -> bool {
        // As the first class's week is counted: a Saturday course's first day opens its week.
        let (first_week, last_week) = (week_one_monday(earlier), week_of(later));
        let ended = |last: &NaiveDate| *last >= earlier && *last < last_week;
        let started = |first: &NaiveDate| {
            let week = week_one_monday(*first);
            week > first_week && week <= last_week
        };
        !self.lasts.iter().any(ended) && !self.firsts.iter().any(started)
    }
}

pub(super) fn evidence(
    source: &SourceMaterial,
    part: Option<usize>,
    quote: &str,
    derived: bool,
) -> DateEvidence {
    DateEvidence {
        material_id: source.material_id.clone(),
        title: source.title.clone(),
        locator: part
            .and_then(|i| source.parts.get(i))
            .and_then(|part| part.locator.clone()),
        quote: Some(quote.trim().to_string()),
        url: source.url.clone(),
        derived,
    }
}

/// V11: plain text, at most `max` characters.
fn clean(text: &str, max: usize) -> String {
    let plain = plain_text(text);
    if plain.chars().count() <= max {
        return plain;
    }
    let mut cut: String = plain.chars().take(max).collect();
    cut.push('…');
    cut
}

/// The first day of a stated term such as "Fall 2026", "Winter 2027", "Summer 2026",
/// "2026 Fall", "2026-2027 Fall" (2026), "2026-2027 Winter" (2027), "2026秋季", "Fall/Winter 2026-27" (the fall's), "Winter 2026-27" (2027),
/// "Wintersemester 2026/27", "2026—2027学年第二学期" (February 2027).
pub(super) fn stated_term_start(text: &str) -> Option<NaiveDate> {
    static SCHOOL_YEAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?P<y>(?:19|20)\d{2})\s*[-–—/]\s*(?:19|20)\d{2}\s*[学學]年\s*第(?P<half>[一二12])[学學]期")
            .expect("valid regex")
    });
    static GERMAN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:(?P<winter>wintersemester|wise)|sommersemester|sose)\s+(?P<y>(?:19|20)\d{2})",
        )
        .expect("valid regex")
    });
    if let Some(found) = SCHOOL_YEAR.captures(text) {
        let year: i32 = found["y"].parse().ok()?;
        return match &found["half"] {
            "一" | "1" => NaiveDate::from_ymd_opt(year, 9, 1),
            _ => NaiveDate::from_ymd_opt(year + 1, 2, 1),
        };
    }
    if let Some(found) = GERMAN.captures(text) {
        let month = if found.name("winter").is_some() {
            10
        } else {
            4
        };
        return NaiveDate::from_ymd_opt(found["y"].parse().ok()?, month, 1);
    }
    static TERM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:(?P<fall>fall|autumn|automne)\s*(?:/|-|–|&|and|et)\s*)?(?P<s1>fall|autumn|winter|spring|summer|automne|hiver|printemps|été|秋|冬|春|夏)(?:\s+(?:term|semester|session|trimester|quarter))?\D{0,3}(?P<y1>(?:19|20)\d{2})(?:\s*[-–—/]\s*(?:20)?(?P<next>\d{2})(?-u:\b))?|(?P<y2>(?:19|20)\d{2})(?:\s*[-–—/]\s*(?:20)?(?P<next2>\d{2}))?\D{0,3}(?P<s2>fall|autumn|winter|spring|summer|秋|冬|春|夏)")
            .expect("valid regex")
    });
    let captures = TERM.captures(text)?;
    let season = captures
        .name("fall")
        .or_else(|| captures.name("s1"))
        .or_else(|| captures.name("s2"))?
        .as_str()
        .to_lowercase();
    let year: i32 = captures
        .name("y1")
        .or_else(|| captures.name("y2"))?
        .as_str()
        .parse()
        .ok()?;
    let month = match season.as_str() {
        "fall" | "autumn" | "automne" | "秋" => 9,
        "winter" | "hiver" | "冬" => 1,
        "spring" | "printemps" | "春" => 1,
        _ => 5,
    };
    // A school year's winter is in its second year.
    let next = captures
        .name("next")
        .or_else(|| captures.name("next2"))
        .and_then(|next| next.as_str().parse().ok());
    let later = month < 9 && next == Some((year + 1) % 100);
    NaiveDate::from_ymd_opt(year + i32::from(later), month, 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::extraction::StatedTerm;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// The synthetic outline every test reads.
    const OUTLINE: &str = "DEM332 Demo Methods, Fall 2026. Classes begin Tuesday, September 8. \
        Reading week: Oct 26–30 (no classes). Last day of classes: Dec 8. \
        Final exam period: December 10-22.";

    const SCHEDULE: &str = "Schedule\nWeek | Topic | Date\n1 Demo basics Sept 8\n2 Sampling \
        Sept 15\n3 Methods\nWeek 4: Review (Sept 29)";

    fn sources() -> HashMap<String, SourceMaterial> {
        let material = |id: &str, title: &str, locator: &str, text: &str| {
            (
                id.to_string(),
                SourceMaterial {
                    material_id: format!("demo/file/{id}"),
                    title: title.into(),
                    url: None,
                    published_at: None,
                    parts: vec![TextPart {
                        locator: Some(locator.into()),
                        text: text.into(),
                    }],
                },
            )
        };
        HashMap::from([
            material("m1", "Course outline", "p. 1", OUTLINE),
            material("m2", "Schedule", "§ Schedule", SCHEDULE),
        ])
    }

    fn context() -> ValidationContext {
        ValidationContext {
            today: Some(date(2026, 9, 28)),
            first_class: None,
            outer_frame: Some(DateSpan {
                start: date(2026, 5, 4),
                end: date(2027, 1, 31),
            }),
            session_start: Some(date(2026, 9, 1)),
            week_one_monday: None,
            lms_term_start: Some(date(2026, 5, 4)),
            ..ValidationContext::default()
        }
    }

    fn claim(kind: ClaimKind, date: &str, end: Option<&str>, quote: &str) -> ExtractedClaim {
        ExtractedClaim {
            kind,
            date: date.into(),
            end_date: end.map(Into::into),
            label: "Label".into(),
            quote: quote.into(),
            source: "m1".into(),
        }
    }

    fn extraction(claims: Vec<ExtractedClaim>, weeks: Vec<ExtractedWeek>) -> CalendarExtraction {
        CalendarExtraction {
            stated_term: StatedTerm {
                text: Some("Fall 2026".into()),
                quote: Some("Fall 2026".into()),
                source: Some("m1".into()),
            },
            claims,
            weeks,
            not_found: Vec::new(),
        }
    }

    fn dropped(result: &Validated, reason: DropReason) -> u32 {
        result
            .dropped
            .iter()
            .find(|d| d.reason == reason)
            .map_or(0, |d| d.count)
    }

    fn good_claims() -> Vec<ExtractedClaim> {
        vec![
            claim(
                ClaimKind::FirstClass,
                "2026-09-08",
                None,
                "Classes begin Tuesday, September 8",
            ),
            claim(
                ClaimKind::Break,
                "10-26",
                Some("10-30"),
                "Reading week: Oct 26–30 (no classes)",
            ),
            claim(
                ClaimKind::LastClass,
                "12-08",
                None,
                "Last day of classes: Dec 8",
            ),
            claim(
                ClaimKind::ExamPeriod,
                "12-10",
                Some("12-22"),
                "Final exam period: December 10-22",
            ),
        ]
    }

    #[test]
    fn claims_with_their_quotes_are_placed_in_the_course_year() {
        let result = validate(
            &extraction(good_claims(), Vec::new()),
            &sources(),
            &context(),
        );
        assert!(!result.bad_output, "{result:?}");
        assert!(result.dropped.is_empty(), "{:?}", result.dropped);
        let by_kind = |kind| result.dates.iter().find(|d| d.kind == kind).unwrap();
        assert_eq!(by_kind(ClaimKind::FirstClass).date, date(2026, 9, 8));
        let reading = by_kind(ClaimKind::Break);
        assert_eq!(
            (reading.date, reading.end),
            (date(2026, 10, 26), Some(date(2026, 10, 30)))
        );
        assert_eq!(by_kind(ClaimKind::LastClass).date, date(2026, 12, 8));
        assert_eq!(by_kind(ClaimKind::ExamPeriod).end, Some(date(2026, 12, 22)));
        let evidence = &by_kind(ClaimKind::FirstClass).evidence;
        assert_eq!(evidence.material_id, "demo/file/m1");
        assert_eq!(evidence.locator.as_deref(), Some("p. 1"));
        assert!(!evidence.derived);
    }

    #[test]
    fn invented_quotes_unknown_sources_and_dates_not_in_the_quote_are_dropped() {
        let mut claims = good_claims();
        claims.push(claim(
            ClaimKind::FinalExam,
            "12-15",
            None,
            "Final exam: December 15", // not in the outline
        ));
        claims.push(ExtractedClaim {
            source: "m9".into(),
            ..claim(ClaimKind::FinalExam, "12-15", None, "Final exam period")
        });
        // The quote exists but says another date.
        claims.push(claim(
            ClaimKind::LastClass,
            "12-09",
            None,
            "Last day of classes: Dec 8",
        ));
        // Too short to tie a date to its words.
        claims.push(claim(ClaimKind::FinalExam, "12-10", None, "Dec 10"));
        let result = validate(&extraction(claims, Vec::new()), &sources(), &context());
        assert_eq!(dropped(&result, DropReason::UnsupportedQuote), 2);
        assert_eq!(dropped(&result, DropReason::UnknownSource), 1);
        assert_eq!(dropped(&result, DropReason::DateNotInQuote), 1);
        assert_eq!(result.dates.len(), 4);
        assert!(!result.bad_output, "4 of 8 dropped is not more than half");
    }

    #[test]
    fn more_than_half_dropped_or_no_first_class_is_bad_output() {
        let mut claims = good_claims();
        for i in 0..5 {
            claims.push(claim(
                ClaimKind::FinalExam,
                "12-15",
                None,
                &format!("Invented exam text number {i}"),
            ));
        }
        let result = validate(&extraction(claims, Vec::new()), &sources(), &context());
        assert!(result.bad_output);
        let without_first = good_claims().into_iter().skip(1).collect();
        let result = validate(
            &extraction(without_first, Vec::new()),
            &sources(),
            &context(),
        );
        assert!(result.bad_output, "no first class");
    }

    /// CAL-42 (the validator part): last year's syllabus.
    #[test]
    fn last_years_syllabus_is_flagged() {
        let mut sources = sources();
        sources.get_mut("m1").unwrap().parts[0].text =
            "Classes begin Tuesday, September 9. Last day of classes: Dec 9.".into();
        let claims = vec![
            claim(
                ClaimKind::FirstClass,
                "09-09",
                None,
                "Classes begin Tuesday, September 9",
            ),
            claim(
                ClaimKind::LastClass,
                "12-09",
                None,
                "Last day of classes: Dec 9",
            ),
        ];
        let result = validate(&extraction(claims, Vec::new()), &sources, &context());
        assert_eq!(result.another_year.len(), 1);
        assert_eq!(result.another_year[0].kind, Some(ClaimKind::FirstClass));
        // A stated term of another year is flagged too.
        let mut stale = extraction(good_claims(), Vec::new());
        stale.stated_term.text = Some("Fall 2025".into());
        let mut sources = super::tests::sources();
        let text = &mut sources.get_mut("m1").unwrap().parts[0].text;
        *text = text.replace("Fall 2026", "Fall 2025");
        let result = validate(&stale, &sources, &context());
        assert!(result.stated_term_another_year);
        assert_eq!(
            result.dates[0].date.year(),
            2026,
            "the course's year still wins"
        );
    }

    #[test]
    fn dates_far_outside_the_frame_are_dropped() {
        let mut sources = sources();
        sources.get_mut("m1").unwrap().parts[0].text =
            "Classes begin Tuesday, September 8, 2026. Makeup test: 2027-06-15.".into();
        let claims = vec![
            claim(
                ClaimKind::FirstClass,
                "2026-09-08",
                None,
                "Classes begin Tuesday, September 8, 2026",
            ),
            claim(
                ClaimKind::FinalExam,
                "2027-06-15",
                None,
                "Makeup test: 2027-06-15",
            ),
        ];
        let result = validate(&extraction(claims, Vec::new()), &sources, &context());
        assert_eq!(dropped(&result, DropReason::OutsideFrame), 1);
    }

    fn row(week: i64, starts_on: Option<&str>, quote: &str, header: Option<&str>) -> ExtractedWeek {
        ExtractedWeek {
            week,
            starts_on: starts_on.map(Into::into),
            kind: WeekKind::Teaching,
            topic: Some("A topic\nwith a line break".into()),
            quote: quote.into(),
            header_quote: header.map(Into::into),
            source: "m2".into(),
            carried: false,
        }
    }

    /// CAL-37 (the validator part): table rows with bare numbers use the header quote.
    #[test]
    fn schedule_rows_use_the_header_quote_and_derive_dates() {
        let weeks = vec![
            row(
                1,
                Some("09-08"),
                "1 Demo basics Sept 8",
                Some("Week | Topic | Date"),
            ),
            row(
                2,
                Some("09-15"),
                "2 Sampling Sept 15",
                Some("Week | Topic | Date"),
            ),
            row(3, Some("09-22"), "3 Methods", Some("Week | Topic | Date")),
            row(4, Some("09-29"), "Week 4: Review (Sept 29)", None),
        ];
        let result = validate(&extraction(good_claims(), weeks), &sources(), &context());
        assert!(!result.table_dropped);
        let rows: Vec<(u32, Option<NaiveDate>, bool)> = result
            .weeks
            .iter()
            .map(|w| (w.week, w.starts_on, w.evidence.derived))
            .collect();
        assert_eq!(
            rows,
            [
                (1, Some(date(2026, 9, 8)), false),
                (2, Some(date(2026, 9, 15)), false),
                (3, Some(date(2026, 9, 22)), true),
                (4, Some(date(2026, 9, 29)), false),
            ]
        );
        assert_eq!(
            result.weeks[0].topic.as_deref(),
            Some("A topic with a line break")
        );
    }

    #[test]
    fn a_table_losing_most_rows_is_dropped_whole() {
        let mut sources = sources();
        // No header anywhere: a bare number may count anything.
        let text = &mut sources.get_mut("m2").unwrap().parts[0].text;
        *text = text.replace("Week | Topic | Date", "Topic | Date");
        let weeks = vec![
            row(1, Some("09-08"), "1 Demo basics Sept 8", None),
            row(2, Some("09-15"), "2 Sampling Sept 15", None),
            row(3, None, "3 Methods", None),
            row(4, Some("09-29"), "Week 4: Review (Sept 29)", None),
        ];
        let result = validate(
            &extraction(good_claims(), weeks.clone()),
            &sources,
            &context(),
        );
        assert!(result.table_dropped);
        assert!(result.weeks.is_empty());
        assert_eq!(dropped(&result, DropReason::TableDropped), 1);
        assert!(!result.bad_output, "the claims still give the first class");

        // Rows that the scan gave the number above them don't outweigh the lost ones.
        let mut more = weeks;
        more.extend((0..4).map(|_| ExtractedWeek {
            carried: true,
            ..row(4, Some("09-29"), "Week 4: Review (Sept 29)", None)
        }));
        let result = validate(&extraction(good_claims(), more), &sources, &context());
        assert!(result.table_dropped);
    }

    /// The scan gave a row the number above it: where that doesn't fit, nothing was read wrong.
    #[test]
    fn a_number_from_above_that_does_not_fit_loses_nothing() {
        let header = Some("Week | Topic | Date");
        let mut sources = sources();
        let text = &mut sources.get_mut("m2").unwrap().parts[0].text;
        text.push_str("\n| Guest talk | Oct 29\n| Open studio |\n");
        for (day, quote) in [
            (Some("10-29"), "| Guest talk | Oct 29"),
            (None, "| Open studio |"),
            (Some("09-29"), "| In no text | Sept 29"),
        ] {
            let mut weeks = vec![
                row(1, Some("09-08"), "1 Demo basics Sept 8", header),
                row(2, Some("09-15"), "2 Sampling Sept 15", header),
            ];
            weeks.extend((0..5).map(|_| ExtractedWeek {
                carried: true,
                ..row(2, day, quote, header)
            }));
            let result = validate(&extraction(good_claims(), weeks), &sources, &context());
            assert!(!result.table_dropped, "{quote}");
            assert_eq!(result.weeks.len(), 2, "{quote}");
            assert!(result.dropped.is_empty(), "{quote} {:?}", result.dropped);
        }
    }

    #[test]
    fn a_header_after_the_row_does_not_count() {
        let mut sources = sources();
        sources.get_mut("m2").unwrap().parts[0].text =
            "1 Demo basics Sept 8\nWeek | Topic | Date".into();
        let weeks = vec![row(
            1,
            Some("09-08"),
            "1 Demo basics Sept 8",
            Some("Week | Topic | Date"),
        )];
        let result = validate(&extraction(good_claims(), weeks), &sources, &context());
        assert!(result.weeks.is_empty());
    }

    /// `sources()` with `schedule` as the schedule page.
    fn with_schedule(schedule: &str) -> HashMap<String, SourceMaterial> {
        let mut sources = sources();
        sources.get_mut("m2").unwrap().parts[0].text = schedule.into();
        sources
    }

    fn starts(result: &Validated) -> Vec<(u32, Option<NaiveDate>)> {
        let weeks = result.weeks.iter();
        weeks.map(|w| (w.week, w.starts_on)).collect()
    }

    /// Only the first cell says that a column has the weeks' numbers.
    #[test]
    fn the_other_headings_may_be_long_or_have_numbers() {
        for heading in [
            "Week\tDate\tTopic\tReadings (2 a week)",
            "| Week | Date | Topic | What to read, and what to bring to the studio, for the class of this day |",
            "Week  Date",
            "\u{5468}\u{6b21}\t\u{65e5}\u{671f}",
            // Nothing heads the column of the units.
            "\tWeek\tDate\tTopic",
            "| | Week | Date | Topic |",
        ] {
            assert!(heads_week_column(heading), "{heading}");
        }
        for line in [
            "Week 3\tDate\tTopic",
            "Week\t1\t2\t3",
            "| Week | 1 | 2 |",
            "Topic\tWeek",
            "Week\tOct 26\u{2013}30\tReading week",
            "Week | Oct 26\u{2013}30 | Reading week",
            "Week by week, the course goes from the pit to the kiln and from there to the museum shelf",
        ] {
            assert!(!heads_week_column(line), "{line}");
        }
    }

    /// The reader left the header out, or the table is written in Markdown: the text itself
    /// says the number is a week.
    #[test]
    fn a_bare_number_counts_under_the_texts_own_header() {
        let table = "Schedule\n\n| Week | Date | Topic |\n|---|---|---|\n\
            | 1 | Sept 8 | Demo basics |\n| 2 | Sept 15 | Sampling |";
        let weeks = || {
            vec![
                row(1, Some("09-08"), "| 1 | Sept 8 | Demo basics |", None),
                row(2, Some("09-15"), "| 2 | Sept 15 | Sampling |", None),
            ]
        };
        let both = [(1, Some(date(2026, 9, 8))), (2, Some(date(2026, 9, 15)))];
        let result = validate(
            &extraction(good_claims(), weeks()),
            &with_schedule(table),
            &context(),
        );
        assert_eq!(starts(&result), both);
        // With the header quoted, the same.
        let mut quoted = weeks();
        for row in &mut quoted {
            row.header_quote = Some("| Week | Date | Topic |".into());
        }
        let result = validate(
            &extraction(good_claims(), quoted),
            &with_schedule(table),
            &context(),
        );
        assert_eq!(starts(&result), both);
        // A header after the rows, another column's header, or a header the reader made up.
        for text in [
            "1 Demo basics Sept 8\nWeek | Topic | Date",
            "Week 3 is easy\nUnit | Topic | Date\n1 Demo basics Sept 8",
        ] {
            let weeks = vec![row(1, Some("09-08"), "1 Demo basics Sept 8", None)];
            let extraction = extraction(good_claims(), weeks);
            let result = validate(&extraction, &with_schedule(text), &context());
            assert!(result.weeks.is_empty(), "{text}");
        }
        let mut invented = weeks();
        invented[0].header_quote = Some("Week by week".into());
        let result = validate(
            &extraction(good_claims(), invented),
            &with_schedule(table),
            &context(),
        );
        assert_eq!(dropped(&result, DropReason::UnsupportedQuote), 1);
        // A row whose words give another week's number.
        let mut other = weeks();
        other[1].week = 3;
        let result = validate(
            &extraction(good_claims(), other),
            &with_schedule(table),
            &context(),
        );
        assert_eq!(starts(&result), [both[0]]);
        assert_eq!(dropped(&result, DropReason::DateNotInQuote), 1);
    }

    /// Only week 1 has a date; the reading week (Oct 26–30) is a claim.
    fn topics_table(break_row: Option<u32>, rows: u32) -> (String, Vec<ExtractedWeek>) {
        let mut text = "Week Topic\n".to_string();
        let mut weeks = Vec::new();
        for number in 1..=rows {
            let quote = match number {
                1 => "Week 1 (Sept 8): Demo basics".to_string(),
                n if Some(n) == break_row => format!("Week {n}: Reading week"),
                n => format!("Week {n}: Topic number {n}"),
            };
            text.push_str(&quote);
            text.push('\n');
            let mut week = row(
                i64::from(number),
                (number == 1).then_some("09-08"),
                &quote,
                None,
            );
            if Some(number) == break_row {
                week.kind = WeekKind::Break;
            }
            weeks.push(week);
        }
        (text, weeks)
    }

    #[test]
    fn counted_weeks_pass_over_a_break_the_table_does_not_number() {
        // Twelve rows of topics: the reading week after week 7 has no row.
        let (text, weeks) = topics_table(None, 12);
        let counted = extraction(good_claims(), weeks.clone());
        let result = validate(&counted, &with_schedule(&text), &context());
        let by_week: BTreeMap<u32, NaiveDate> = starts(&result)
            .into_iter()
            .filter_map(|(week, starts)| Some((week, starts?)))
            .collect();
        assert_eq!(by_week[&7], date(2026, 10, 20));
        assert_eq!(by_week[&8], date(2026, 11, 3), "not in the reading week");
        assert_eq!(by_week[&12], date(2026, 12, 1));
        assert!(result.weeks[7].evidence.derived);

        // The reading week has a row of its own, so it takes a number.
        let (text, weeks) = topics_table(Some(8), 13);
        let counted = extraction(good_claims(), weeks);
        let result = validate(&counted, &with_schedule(&text), &context());
        assert_eq!(starts(&result)[7], (8, Some(date(2026, 10, 27))));
        assert_eq!(starts(&result)[8], (9, Some(date(2026, 11, 3))));

        // Without the break claim nothing says there is a week to pass over.
        let (text, weeks) = topics_table(None, 12);
        let claims = good_claims()
            .into_iter()
            .filter(|c| c.kind != ClaimKind::Break)
            .collect();
        let result = validate(
            &extraction(claims, weeks),
            &with_schedule(&text),
            &context(),
        );
        assert_eq!(starts(&result)[7], (8, Some(date(2026, 10, 27))));
    }

    /// A few rows with their days are a half of their own; without a day, they are no half.
    #[test]
    fn numbers_start_again_after_dated_rows() {
        let runs = |dated: bool| {
            let day = |date: &'static str| dated.then_some(date);
            let first = match dated {
                true => ["Week 1 (Sept 8)", "Week 12 (Dec 1)"],
                false => ["Week 1: Sampling", "Week 12: Review"],
            };
            let text = format!(
                "{}\n{}\nWeek 1 (Jan 5)\nWeek 2 (Jan 12)",
                first[0], first[1]
            );
            let weeks = vec![
                row(1, day("09-08"), first[0], None),
                row(12, day("12-01"), first[1], None),
                row(1, Some("01-05"), "Week 1 (Jan 5)", None),
                row(2, Some("01-12"), "Week 2 (Jan 12)", None),
            ];
            let halves = extraction(good_claims(), weeks);
            let weeks = validate(&halves, &with_schedule(&text), &context()).weeks;
            let runs = weeks.iter().map(|week| (week.run, week.week));
            runs.collect::<Vec<_>>()
        };
        assert_eq!(runs(true), [(0, 1), (0, 12), (1, 1), (1, 2)]);
        assert!(runs(false).iter().all(|(run, _)| *run == 0));
        // A day named in passing isn't one of theirs; one by which something is due is.
        let runs = |words: &str, first: &str, on| {
            let text = format!("Week 3: {words}\nWeek 12: Review\n{first}");
            let weeks = vec![
                row(3, None, text.lines().next().unwrap(), None),
                row(12, None, "Week 12: Review", None),
                row(1, Some(on), first, None),
            ];
            let result = validate(
                &extraction(good_claims(), weeks),
                &with_schedule(&text),
                &context(),
            );
            result
                .weeks
                .iter()
                .map(|week| week.run)
                .collect::<HashSet<_>>()
                .len()
        };
        assert_eq!(
            runs("see the list of September 2", "Week 1 (Sept 8)", "09-08"),
            1
        );
        assert_eq!(
            runs("essay due September 25", "Week 1 (Sept 8)", "09-08"),
            1
        );
        assert_eq!(runs("essay due September 25", "Week 1 (Jan 5)", "01-05"), 2);
    }

    #[test]
    fn an_uncertain_count_gives_no_date() {
        // Number 8 isn't listed: the reading week's, or a row the reader left out.
        let (text, mut weeks) = topics_table(None, 12);
        weeks.remove(7);
        let counted = extraction(good_claims(), weeks);
        let result = validate(&counted, &with_schedule(&text), &context());
        assert_eq!(starts(&result)[6], (7, Some(date(2026, 10, 20))));
        assert_eq!(starts(&result)[7], (9, None));

        // A row that names the reading week is the break's, whatever the reader made of it.
        let (text, mut weeks) = topics_table(Some(8), 12);
        weeks[7].kind = WeekKind::Teaching;
        let counted = extraction(good_claims(), weeks.clone());
        let result = validate(&counted, &with_schedule(&text), &context());
        assert_eq!(starts(&result)[7], (8, Some(date(2026, 10, 27))));
        assert_eq!(result.weeks[7].kind, WeekKind::Break);
        // One that mentions the break among other things leaves it open.
        let open = "Week 8: Film night, essay workshop and reading week";
        let text = text.replace(&weeks[7].quote, open);
        weeks[7].quote = open.into();
        let counted = extraction(good_claims(), weeks);
        let result = validate(&counted, &with_schedule(&text), &context());
        assert_eq!(starts(&result)[7], (8, None));
        assert_eq!(result.weeks[7].week_off, None);

        // Dated rows on both sides that no known break explains.
        let text = "Week 1 (Sept 8)\nWeek 2: Sampling\nWeek 3 (Sept 29)\nWeek 4: Review";
        let weeks = vec![
            row(1, Some("09-08"), "Week 1 (Sept 8)", None),
            row(2, None, "Week 2: Sampling", None),
            row(3, Some("09-29"), "Week 3 (Sept 29)", None),
            row(4, None, "Week 4: Review", None),
        ];
        let counted = extraction(good_claims(), weeks);
        let result = validate(&counted, &with_schedule(text), &context());
        assert_eq!(
            starts(&result),
            [
                (1, Some(date(2026, 9, 8))),
                (2, None),
                (3, Some(date(2026, 9, 29))),
                (4, Some(date(2026, 10, 6))),
            ]
        );
    }

    #[test]
    fn a_count_stays_between_the_first_and_the_last_class() {
        // The last class is December 8: weeks 14 and 15 of the table have no date.
        let (text, weeks) = topics_table(None, 15);
        let counted = extraction(good_claims(), weeks);
        let result = validate(&counted, &with_schedule(&text), &context());
        assert_eq!(starts(&result)[12], (13, Some(date(2026, 12, 8))));
        assert_eq!(starts(&result)[13], (14, None));
        // Back from a dated week 3 (Sept 22), week 1 is the first class's; with week 3 a
        // week earlier it would come before it.
        for (third, first) in [("Sept 22", Some(date(2026, 9, 8))), ("Sept 15", None)] {
            let quote = format!("Week 3 ({third})");
            let claimed = format!("09-{}", &third[5..]);
            let text = format!("Week 1: Demo basics\n{quote}");
            let weeks = vec![
                row(1, None, "Week 1: Demo basics", None),
                row(3, Some(&claimed), &quote, None),
            ];
            let counted = extraction(good_claims(), weeks);
            let result = validate(&counted, &with_schedule(&text), &context());
            assert_eq!(starts(&result)[0], (1, first), "{third}");
        }
    }

    #[test]
    fn a_second_half_without_dates_is_a_table_of_its_own() {
        let mut text = String::new();
        let mut weeks = Vec::new();
        for (half, dated) in [("Fall", true), ("Winter", false)] {
            for number in 1..=5 {
                let quote = if dated {
                    format!("Week {number}: {half} (Sept {})", 7 * number + 1)
                } else {
                    format!("Week {number}: {half} topic")
                };
                let claimed = format!("09-{:02}", 7 * number + 1);
                if dated && number > 3 {
                    continue;
                }
                text.push_str(&format!("{quote}\n"));
                weeks.push(row(number, dated.then_some(claimed.as_str()), &quote, None));
            }
        }
        weeks.insert(3, row(4, None, "Week 4: Fall topic", None));
        text.push_str("Week 4: Fall topic");
        let result = validate(
            &extraction(good_claims(), weeks),
            &with_schedule(&text),
            &context(),
        );
        let halves: Vec<(u32, u32, bool)> = result
            .weeks
            .iter()
            .map(|w| (w.run, w.week, w.starts_on.is_some()))
            .collect();
        assert_eq!(
            halves,
            [
                (0, 1, true),
                (0, 2, true),
                (0, 3, true),
                (0, 4, true),
                (1, 1, false),
                (1, 2, false),
                (1, 3, false),
                (1, 4, false),
                (1, 5, false),
            ],
            "the winter weeks don't take the fall's dates"
        );
    }

    /// Two lectures a week, the second without a number of its own.
    #[test]
    fn a_weeks_second_lecture_belongs_to_the_numbered_row() {
        let text = "Week 1  Tue Sept 8  Demo basics\nThu Sept 10  More basics\n\
            Week 2  Tue Sept 15  Sampling\nThu Sept 17  Methods";
        let weeks = |second: i64| {
            vec![
                row(1, Some("09-08"), "Week 1  Tue Sept 8  Demo basics", None),
                row(1, Some("09-10"), "Thu Sept 10  More basics", None),
                row(2, Some("09-15"), "Week 2  Tue Sept 15  Sampling", None),
                row(second, Some("09-17"), "Thu Sept 17  Methods", None),
            ]
        };
        let result = validate(
            &extraction(good_claims(), weeks(2)),
            &with_schedule(text),
            &context(),
        );
        assert!(result.dropped.is_empty(), "{:?}", result.dropped);
        assert_eq!(result.weeks.len(), 4);
        // A number neither its words nor its calendar week support.
        let result = validate(
            &extraction(good_claims(), weeks(1)),
            &with_schedule(text),
            &context(),
        );
        assert_eq!(dropped(&result, DropReason::DateNotInQuote), 1);
        assert_eq!(result.weeks.len(), 3);
    }

    fn break_row(week: i64, starts_on: &str, quote: &str, topic: &str) -> ExtractedWeek {
        ExtractedWeek {
            kind: WeekKind::Break,
            topic: Some(topic.into()),
            ..row(week, Some(starts_on), quote, None)
        }
    }

    fn no_break_claims() -> Vec<ExtractedClaim> {
        let mut claims = good_claims();
        claims.retain(|claim| claim.kind != ClaimKind::Break);
        claims
    }

    #[test]
    fn a_break_row_states_its_break() {
        let text = "Week 7 | Oct 20 | Review\nWeek 8 | Oct 26–30 | Reading week\n\
            Week 9 | Nov 4 | Fall break\nWeek 10 | Nov 11 | No class (holiday)\n\
            Week 11 | Nov 18 | Department conference\n– | Nov 23–27 | Study week";
        let cases = [
            // The row's range.
            (
                break_row(
                    8,
                    "10-26",
                    "Week 8 | Oct 26–30 | Reading week",
                    "Reading week",
                ),
                Some((date(2026, 10, 26), Some(date(2026, 10, 30)), false)),
            ),
            // One date, and words that name a whole week: the week around it, worked out.
            (
                break_row(9, "11-04", "Week 9 | Nov 4 | Fall break", "Fall break"),
                Some((date(2026, 11, 2), Some(date(2026, 11, 6)), true)),
            ),
            // One date without class: that day.
            (
                break_row(10, "11-11", "Week 10 | Nov 11 | No class (holiday)", ""),
                Some((date(2026, 11, 11), None, false)),
            ),
            // Nothing in its words says there is no class.
            (
                break_row(
                    11,
                    "11-18",
                    "Week 11 | Nov 18 | Department conference",
                    "Conference",
                ),
                None,
            ),
            // No number: a break, not a week, and nothing was dropped.
            (
                break_row(0, "11-23", "– | Nov 23–27 | Study week", "Study week"),
                Some((date(2026, 11, 23), Some(date(2026, 11, 27)), false)),
            ),
        ];
        for (row, expected) in cases {
            let quote = row.quote.clone();
            let numbered = row.week > 0;
            let result = validate(
                &extraction(no_break_claims(), vec![row]),
                &with_schedule(text),
                &context(),
            );
            let found: Vec<_> = result
                .row_breaks
                .iter()
                .map(|b| (b.date, b.end, b.evidence.derived))
                .collect();
            assert_eq!(found, Vec::from_iter(expected), "{quote}");
            assert_eq!(result.weeks.len(), usize::from(numbered), "{quote}");
            assert!(result.dropped.is_empty(), "{quote}");
        }
    }

    #[test]
    fn a_week_off_keeps_its_name_and_one_day_of_it_has_none() {
        for (line, week, day, label) in [
            (
                "Week 8 | Oct 26–30 | No classes (term break)",
                8,
                "10-26",
                "term break",
            ),
            (
                "Week 8 | Oct 26 | No classes October 26–30 (term break)",
                8,
                "10-26",
                "term break",
            ),
            (
                "Week 10 | Nov 9 | No class on November 11 (fall break)",
                10,
                "11-09",
                "No class",
            ),
        ] {
            let result = validate(
                &extraction(no_break_claims(), vec![break_row(week, day, line, "")]),
                &with_schedule(line),
                &context(),
            );
            let breaks = result.row_breaks.iter();
            let found: Vec<_> = breaks.map(|b| (b.label.as_str(), b.date, b.end)).collect();
            assert_eq!(found.first().map(|b| b.0), Some(label), "{line}");
        }
    }

    #[test]
    fn a_break_claim_comes_before_the_break_row() {
        let text = "Week 8 | Oct 26–30 | Reading week\nWeek 9 | Oct 28 | Reading week";
        // The claim has the same days, or the row only a day in them.
        for row in [
            break_row(
                8,
                "10-26",
                "Week 8 | Oct 26–30 | Reading week",
                "Reading week",
            ),
            break_row(9, "10-28", "Week 9 | Oct 28 | Reading week", "Reading week"),
        ] {
            let result = validate(
                &extraction(good_claims(), vec![row]),
                &with_schedule(text),
                &context(),
            );
            assert!(result.row_breaks.is_empty(), "{:?}", result.row_breaks);
        }
        // The claim has one day of the week the row writes out: both are kept.
        let text = "Week 8 | Oct 26–30 | Reading week\nNo class on October 28.";
        let mut claims = no_break_claims();
        claims.push(ExtractedClaim {
            source: "m2".into(),
            ..claim(ClaimKind::Break, "10-28", None, "No class on October 28.")
        });
        let row = break_row(
            8,
            "10-26",
            "Week 8 | Oct 26–30 | Reading week",
            "Reading week",
        );
        let result = validate(
            &extraction(claims, vec![row]),
            &with_schedule(text),
            &context(),
        );
        assert_eq!(result.row_breaks.len(), 1);
        // A table that is dropped takes its breaks with it.
        let mut weeks = vec![break_row(
            8,
            "10-26",
            "Week 8 | Oct 26–30 | Reading week",
            "Reading week",
        )];
        for week in 1..4 {
            weeks.push(row_in_no_text(week));
        }
        let result = validate(
            &extraction(no_break_claims(), weeks),
            &with_schedule(text),
            &context(),
        );
        assert!(result.table_dropped && result.row_breaks.is_empty());
    }

    fn row_in_no_text(week: i64) -> ExtractedWeek {
        row(week, None, &format!("Week {week}: invented topic"), None)
    }

    /// French claims, a month named once at the end of its range, and a word broken at a line
    /// end, each with the quote as a reader copies it.
    #[test]
    fn dates_readers_copied_right_are_kept() {
        let mut sources = sources();
        sources.get_mut("m1").unwrap().parts[0].text =
            "Le cours commence le mardi 8 septembre 2026. La semaine de lecture va du 26 au 30 \
             octobre. Reading week is from the 26th to the 30th of October. The last class is on \
             Decem-\nber 8. Exams are December 10 to 22: see the registrar."
                .into();
        let claims = vec![
            claim(
                ClaimKind::FirstClass,
                "2026-09-08",
                None,
                "Le cours commence le mardi 8 septembre 2026.",
            ),
            claim(
                ClaimKind::Break,
                "10-26",
                Some("10-30"),
                "La semaine de lecture va du 26 au 30 octobre.",
            ),
            claim(
                ClaimKind::Break,
                "10-26",
                Some("10-30"),
                "Reading week is from the 26th to the 30th of October.",
            ),
            claim(
                ClaimKind::LastClass,
                "12-08",
                None,
                "The last class is on December 8.",
            ),
            claim(
                ClaimKind::ExamPeriod,
                "12-10",
                Some("12-22"),
                "Exams are December 10 to 22: see the registrar.",
            ),
        ];
        let result = validate(&extraction(claims, Vec::new()), &sources, &context());
        assert!(result.dropped.is_empty(), "{:?}", result.dropped);
        assert_eq!(result.dates.len(), 5);
        assert_eq!(result.dates[1].end, Some(date(2026, 10, 30)));
    }

    #[test]
    fn labels_are_plain_and_short() {
        let mut claims = good_claims();
        claims[1].label = format!("Reading\nweek {}", "x".repeat(200));
        let result = validate(&extraction(claims, Vec::new()), &sources(), &context());
        let label = &result
            .dates
            .iter()
            .find(|d| d.kind == ClaimKind::Break)
            .unwrap()
            .label;
        assert!(!label.contains('\n'));
        assert!(label.chars().count() <= MAX_LABEL_CHARS + 1);
    }

    #[test]
    fn stated_terms_parse() {
        assert_eq!(stated_term_start("Fall 2026"), Some(date(2026, 9, 1)));
        assert_eq!(
            stated_term_start("2027 Winter term"),
            Some(date(2027, 1, 1))
        );
        assert_eq!(stated_term_start("2026 秋季"), Some(date(2026, 9, 1)));
        assert_eq!(stated_term_start("Summer 2026 (F)"), Some(date(2026, 5, 1)));
        assert_eq!(stated_term_start("the course"), None);
        for (text, start) in [
            ("Wintersemester 2026/27", date(2026, 10, 1)),
            ("SoSe 2027", date(2027, 4, 1)),
            ("2026—2027学年第一学期", date(2026, 9, 1)),
            ("2026-2027學年第二學期", date(2027, 2, 1)),
            ("2027年春季", date(2027, 1, 1)),
            ("2026-2027 Fall", date(2026, 9, 1)),
            ("2026/27 Autumn", date(2026, 9, 1)),
            ("2026–2027 Winter", date(2027, 1, 1)),
        ] {
            assert_eq!(stated_term_start(text), Some(start), "{text}");
        }
    }
}
