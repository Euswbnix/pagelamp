//! From a course's materials to a proposal that isn't stored yet (docs/design/
//! v0.3-course-calendar.md §7.2–§7.6). Every reader shares this path: the deterministic scan,
//! an AI reading and the student's AI app each hand back a `CalendarExtraction`, which is
//! checked against the course's own text (`validate`) and assembled (`assemble`).
//!
//! `reading_inputs` reads the store once: the candidates (§7.1) and their text, the year
//! hints the validator needs (V5, V6) and PageLamp's own evidence to cross-check with (V8).
//! Everything after that is pure.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};

use chrono::NaiveDate;

use super::CourseCalendar;
use super::answered::is_announcement;
use super::assemble::{
    AssembleInput, Assembled, BadOutput, CrossChecks, DateKind, KeptDate, ProposedDate, assemble,
};
use super::candidates::{
    CandidateSignals, OwnName, ScoredCandidate, candidates_in, teaching_start,
};
use super::exam_days;
use super::extraction::{CalendarExtraction, ClaimKind, StatedTerm};
use super::proof::NotShown;
use super::scan::{all_text, plain_statements, scan, without_earlier_years};
use super::schedule::{OffWhenRead, Schedule};
use super::text::calendar_parts;
use super::validate::{
    DateEvidence, SourceMaterial, ValidDate, ValidWeek, Validated, ValidationContext, validate,
};
use super::{lists, proof};
use crate::ai_gate::{GatedContext, ManifestEntry};
use crate::calendar_entry::deadline_kind;
use crate::dates::course_date;
use crate::dates::parse::normalise;
use crate::diagnostics::expect_panics;
use crate::ingest::sha256_hex;
use crate::model::{Course, EventKind, Timestamp};
use crate::store::Store;
use crate::term::institution::InstitutionTerm;
use crate::term::{CoursePhase, ResolvedTerm};
use crate::views::{AsOf, CourseData};

/// What every reader of one course's calendar shares.
#[derive(Clone, Debug)]
pub struct ReadingInputs {
    pub course_id: String,
    pub candidates: Vec<ScoredCandidate>,
    /// The text of the candidates that are read, keyed by material id.
    pub sources: HashMap<String, SourceMaterial>,
    /// The candidates that are read: their content hash and every chunk.
    pub manifest: Vec<ManifestEntry>,
    /// The texts of all the course's materials (without chunks), and whether the student took
    /// the material out of the readings.
    pub texts: Vec<(ManifestEntry, bool)>,
    /// The breaks and the exams of the calendar in force whose words the course still has, and
    /// that aren't read now: the announcement that gave one has no place any more (§7.1). A card
    /// keeps them (`scan_for_card`).
    pub kept: Vec<KeptDate>,
    /// What the materials with those words leave open: a doubt stays with the date.
    pub(super) open_in_kept: Vec<NotShown>,
    /// The announcements by which the calendar in force has no final exam, if they aren't read now,
    /// and when they were posted: an older day for it stays away too.
    pub(super) no_exam_kept: Vec<(DateEvidence, Timestamp)>,
    /// `leave_out_refused`.
    pub(super) no_exam_refused: BTreeSet<String>,
    /// For a sync: the days for the final exam that the student was told, and by which material, if
    /// it still has the words (`leave_out_unclear_exams`).
    pub(super) exams_told: Option<BTreeSet<(NaiveDate, String)>>,
    pub validation: ValidationContext,
    pub checks: CrossChecks,
    /// Today's week and phase as the course shows them now (for "what accepting changes").
    pub current_week: Option<u32>,
    pub current_phase: CoursePhase,
    pub today: NaiveDate,
    pub full_year: bool,
}

/// Read what a calendar reading of `course` needs.
pub fn reading_inputs(
    store: &Store,
    course: &Course,
    at: AsOf,
    signals: &CandidateSignals,
) -> crate::Result<ReadingInputs> {
    let data = CourseData::load(store, course)?;
    // The week the views show today (none for a course that is over or hasn't started). What
    // is read here may go to a model: a hidden course of the session isn't named.
    let lend = data.session_lend(store, course, at, false)?;
    let (resolved, timeline, lifecycle) = data.state(course, at, lend.as_ref(), false);
    let candidates = candidates_in(store, course, &data, &resolved, &lifecycle, signals)?;
    let mut sources = HashMap::new();
    let mut manifest = Vec::new();
    for scored in candidates.iter().filter(|c| c.candidate.included) {
        let id = &scored.candidate.material_id;
        let Some(material) = data.materials.iter().find(|m| &m.id == id) else {
            continue;
        };
        let chunks = store.get_chunks(id, 0, None)?;
        manifest.push(ManifestEntry {
            material_id: id.clone(),
            content_hash: material.content_hash.clone(),
            chunk_ords: chunks.iter().map(|c| c.ord).collect(),
        });
        sources.insert(
            id.clone(),
            SourceMaterial {
                material_id: id.clone(),
                title: material.title.clone(),
                url: material.url.clone(),
                published_at: material.published_at,
                parts: calendar_parts(&chunks),
            },
        );
    }
    let materials = data.materials.iter();
    let texts = materials
        .map(|material| {
            let entry = ManifestEntry {
                material_id: material.id.clone(),
                content_hash: material.content_hash.clone(),
                chunk_ords: Vec::new(),
            };
            (entry, signals.choice_of(material) == Some(false))
        })
        .collect();
    let resolution = &resolved.resolution;
    let lms = &data.term_data.lms;
    let school = resolved.institution.as_ref();
    let first_class_event = data
        .events
        .iter()
        // Work to hand in is no class: with only that in the calendar, the first due date would
        // pass for the first class.
        .filter(|event| event.kind == EventKind::ClassEvent && deadline_kind(event).is_none())
        .filter_map(|event| event.starts_at.or(event.due_at))
        .map(|instant| class_day(instant, &resolved, at))
        .min();
    let mut inputs = ReadingInputs {
        course_id: course.id.clone(),
        candidates,
        sources,
        manifest,
        texts,
        kept: Vec::new(),
        open_in_kept: Vec::new(),
        no_exam_kept: Vec::new(),
        no_exam_refused: BTreeSet::new(),
        exams_told: None,
        validation: ValidationContext {
            today: Some(at.today),
            first_class: None,
            outer_frame: resolution.outer_frame,
            session_start: resolved.session.as_ref().map(|s| s.window.start),
            week_one_monday: resolution.week_one_monday,
            lms_term_start: lms.term_start.or(data.term_data.synced_term_start),
            own_name: OwnName::of(course),
            teaching_start: teaching_start(&resolved),
        },
        checks: CrossChecks {
            fit: resolved.fitted.map(|fit| (fit.monday, fit.weeks)),
            lms_course_start: resolved.plausible_lms_start,
            first_class_event,
            observations: resolved
                .observations
                .iter()
                .map(|o| (o.day, o.week))
                .collect(),
            school_reading_weeks: school
                .into_iter()
                .flat_map(InstitutionTerm::reading_weeks)
                .collect(),
            school_first_class: school.map(InstitutionTerm::first_class),
            ..CrossChecks::default()
        },
        current_week: timeline.current_week,
        current_phase: timeline.phase,
        today: at.today,
        full_year: resolved.full_year,
    };
    if let Some(in_force) = store.accepted_calendar(&course.id)? {
        let answered = store.answered_calendars(&course.id)?;
        inputs.kept = inputs.not_read_of(store, &in_force, &answered)?;
        inputs.open_in_kept = inputs.doubts_of_kept(store)?;
        inputs.no_exam_kept = inputs.no_exam_not_read(store, &in_force, &answered)?;
    }
    Ok(inputs)
}

/// The day of a class event. One with a time is on the school's clock, like the first class of a
/// syllabus. An all-day one is stored as the end of its day on the student's clock
/// (`AsOf::end_of_day`), which may be another day at the school.
pub(crate) fn class_day(instant: Timestamp, resolved: &ResolvedTerm, at: AsOf) -> NaiveDate {
    let own = course_date(instant, resolved.event_tz);
    if at.end_of_day(own) == instant {
        own
    } else {
        course_date(instant, resolved.tz)
    }
}

/// What `f` gives, or none when it panics.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(|| expect_panics(f))).ok()
}

impl ReadingInputs {
    /// The candidate set's fingerprint: the same materials with the same text give the same one.
    /// Without the name of a course's own folder, which starts the ids of its files: a new name
    /// is no new material. (Whether the student has decided about what a scan finds in them:
    /// `since`.)
    pub fn fingerprint(&self) -> String {
        let folder = self
            .course_id
            .split_once("/course/")
            .map(|(source, key)| format!("{source}/file/{key}/"));
        let mut lines: Vec<String> = self
            .manifest
            .iter()
            .map(|entry| {
                let id = &entry.material_id;
                let in_folder = folder.as_ref().and_then(|start| id.strip_prefix(start));
                format!(
                    "{}\t{}",
                    in_folder.map_or(id.clone(), |path| format!("./{path}")),
                    entry.content_hash.as_deref().unwrap_or("")
                )
            })
            .collect();
        lines.sort();
        sha256_hex(lines.join("\n").as_bytes())
    }

    /// Check `extraction` against `sources` (keyed by the handles or material ids it names)
    /// and assemble a proposal (V2–V11, §7.6); `BadOutput` when the run as a whole isn't
    /// usable (V10). `current` is the calendar in force, if any. The same materials are looked
    /// through again without the reader (`second_look`): what they state in plain words, and
    /// what they show of the proposal. An answer that makes this panic may have been paid for: it
    /// is a `BadOutput` too, so that its run is recorded.
    pub fn propose(
        &self,
        extraction: &CalendarExtraction,
        sources: &HashMap<String, SourceMaterial>,
        current: Option<&CourseCalendar>,
    ) -> Result<Assembled, BadOutput> {
        guarded(|| self.propose_unguarded(extraction, sources, current)).unwrap_or(Err(BadOutput))
    }

    fn propose_unguarded(
        &self,
        extraction: &CalendarExtraction,
        sources: &HashMap<String, SourceMaterial>,
        current: Option<&CourseCalendar>,
    ) -> Result<Assembled, BadOutput> {
        let extraction = &extraction.without_addresses();
        let validated = validate(extraction, sources, &self.validation);
        if validated.bad_output {
            return Err(BadOutput);
        }
        // Only materials the course's reading includes: an extra dated chunk of another one was
        // sent for its dates, not as an outline.
        let outlines = sources
            .values()
            .filter(|source| self.sources.contains_key(&source.material_id))
            .map(|source| (source.material_id.clone(), source.clone()));
        let mut assembled = self.assemble_after(&validated, current, || {
            self.second_look(&validated, outlines.collect())
        })?;
        let off_when_read = guarded(|| off_when_read(&assembled.dates, sources));
        assembled.off_when_read = off_when_read.unwrap_or_default();
        Ok(assembled)
    }

    /// A second look that panics takes nothing from the answer. Then nothing shows its dates
    /// either, so it doesn't pass.
    fn assemble_after(
        &self,
        validated: &Validated,
        current: Option<&CourseCalendar>,
        second_look: impl FnOnce() -> CrossChecks,
    ) -> Result<Assembled, BadOutput> {
        match guarded(second_look) {
            Some(checks) => self.assemble(validated, checks, current),
            None => {
                let assembled = self.assemble(validated, self.checks.clone(), current)?;
                Ok(Assembled {
                    low_quality: true,
                    passing: false,
                    ..assembled
                })
            }
        }
    }

    /// What the materials the reader had (`read`, by their ids) state in plain words
    /// (`scan::plain_statements`) and what they show (`proof::facts`), with years near the
    /// reading's own first class.
    fn second_look(
        &self,
        reading: &Validated,
        read: HashMap<String, SourceMaterial>,
    ) -> CrossChecks {
        let of_kind = |d: &&ValidDate| d.kind == ClaimKind::FirstClass;
        let first_row = reading.weeks.iter().filter(|w| w.week <= 1 && w.run == 0);
        let first_class = reading
            .dates
            .iter()
            .filter(of_kind)
            .map(|d| d.date)
            .min()
            .or_else(|| first_row.filter_map(|w| w.starts_on).min());
        let mut statements = plain_statements(&read);
        statements.stated_term = StatedTerm::default();
        let context = ValidationContext {
            first_class,
            ..self.validation.clone()
        };
        let looked = validate(&statements, &read, &context);
        let mut this_year = read;
        this_year.retain(|id, _| !reading.elsewhere.contains(id));
        let near = first_class.or(self.validation.today).unwrap_or(self.today);
        let mut facts = proof::facts(&this_year, near);
        let is_own = |code: &str| self.validation.own_name.has_code(code);
        facts.no_final_exam.retain(|none| {
            let source = this_year.get(&none.material_id);
            let text = source.map(|source| normalise(&all_text(source)));
            let text = text.unwrap_or_default();
            exam_days::is_of_this_course(&text, &none.words(), is_own)
                && !(is_announcement(&self.course_id, &none.material_id)
                    && exam_days::is_moved(&text))
        });
        CrossChecks {
            stated: looked.dates,
            rows: looked.weeks,
            facts,
            posted: self.posted(&this_year),
            ..self.checks.clone()
        }
    }

    /// When each announcement among these was posted.
    fn posted(&self, sources: &HashMap<String, SourceMaterial>) -> BTreeMap<String, Timestamp> {
        let posted = sources.iter().filter_map(|(id, source)| {
            let is_one = is_announcement(&self.course_id, id);
            Some((id.clone(), source.published_at.filter(|_| is_one)?))
        });
        posted.collect()
    }

    fn assemble(
        &self,
        validated: &Validated,
        mut checks: CrossChecks,
        current: Option<&CourseCalendar>,
    ) -> Result<Assembled, BadOutput> {
        // Which list is the schedule, by the rows of both readers: the scan's say where the
        // lists are in the text, whatever order another reader gives its rows in.
        let mut validated = validated.clone();
        let rows: Vec<&ValidWeek> = checks.rows.iter().chain(&validated.weeks).collect();
        let stated = [false, true].map(|last| checks.facts.stated_class(last));
        let dates = checks.stated.iter().chain(&validated.dates);
        let exams = dates.filter(|d| d.kind == ClaimKind::ExamPeriod);
        let said = lists::Said {
            weekdays: &checks.facts.weekdays,
            stated,
            exams: exams.map(|d| d.date).max(),
            marks: &checks.facts.marks,
        };
        let (beside, unclear) = lists::beside(&rows, &said);
        let rows = checks.rows.iter_mut().chain(&mut validated.weeks);
        for (row, beside) in rows.zip(beside) {
            row.beside = beside;
        }
        checks.unclear = unclear;
        // What `validate` worked out from its own choice.
        let rows = checks.rows.iter_mut().chain(&mut validated.weeks);
        lists::mark_weeks(rows, |_| &checks.facts.weekdays);
        assemble(&AssembleInput {
            validated: &validated,
            checks,
            current,
            current_week: self.current_week,
            current_phase: self.current_phase,
            today: self.today,
            full_year: self.full_year,
        })
    }

    /// `sources` keyed by the citation handles of `context`, as a model names materials. A
    /// material that isn't a read candidate (an extra dated chunk's) is read from `store`.
    pub fn sources_by_handle(
        &self,
        store: &Store,
        context: &GatedContext,
    ) -> crate::Result<HashMap<String, SourceMaterial>> {
        let handles = context.citations();
        self.sources_for(
            store,
            handles.map(|(handle, target)| (handle.to_string(), target.material_id.as_str())),
        )
    }

    /// `sources_by_handle` for a reading made before, by the manifest it was stored with: the
    /// context numbered its handles (`c1`, `c2`…) over the chunks of that manifest, in order
    /// (`ai_gate::builders::push_chunks`). The materials are read as they are now; a material
    /// that is gone has no handle any more.
    pub fn sources_by_manifest(
        &self,
        store: &Store,
        manifest: &[ManifestEntry],
    ) -> crate::Result<HashMap<String, SourceMaterial>> {
        let chunks = manifest.iter().flat_map(|entry| {
            let id = entry.material_id.as_str();
            entry.chunk_ords.iter().map(move |_| id)
        });
        let handles = chunks
            .enumerate()
            .map(|(index, id)| (format!("c{}", index + 1), id));
        self.sources_for(store, handles)
    }

    fn sources_for<'a>(
        &self,
        store: &Store,
        handles: impl Iterator<Item = (String, &'a str)>,
    ) -> crate::Result<HashMap<String, SourceMaterial>> {
        let mut extra: HashMap<String, SourceMaterial> = HashMap::new();
        let mut by_handle = HashMap::new();
        for (handle, id) in handles {
            let source = match self.sources.get(id) {
                Some(source) => source.clone(),
                None => match extra.get(id) {
                    Some(source) => source.clone(),
                    None => {
                        let Some(material) = store.get_material(id)? else {
                            continue;
                        };
                        let source = SourceMaterial {
                            material_id: id.to_string(),
                            title: material.title.clone(),
                            url: material.url.clone(),
                            published_at: material.published_at,
                            parts: calendar_parts(&store.get_chunks(id, 0, None)?),
                        };
                        extra.insert(id.to_string(), source.clone());
                        source
                    }
                },
            };
            by_handle.insert(handle, source);
        }
        Ok(by_handle)
    }

    /// The deterministic scan of the candidates that are read (§7.2); `None` when it finds
    /// nothing usable (no first class).
    pub fn scan(&self, current: Option<&CourseCalendar>) -> Option<Assembled> {
        self.scan_of(&self.sources, current)
    }

    /// `scan`, with what of the dates in force only isn't read: accepting a card replaces them all.
    /// (What is news is told by `scan`.)
    pub fn scan_for_card(&self, current: Option<&CourseCalendar>) -> Option<Assembled> {
        self.scan_with(&self.sources, true, current)
    }

    /// Whether `scan_for_card` can give something else than `scan`.
    pub fn keeps_something(&self) -> bool {
        !self.kept.is_empty() || !self.no_exam_kept.is_empty()
    }

    /// `scan`, of these materials only. An outline of an earlier year among them is left out as
    /// long as the others give a proposal.
    pub(super) fn scan_of(
        &self,
        sources: &HashMap<String, SourceMaterial>,
        current: Option<&CourseCalendar>,
    ) -> Option<Assembled> {
        self.scan_with(sources, false, current)
    }

    fn scan_with(
        &self,
        sources: &HashMap<String, SourceMaterial>,
        for_card: bool,
        current: Option<&CourseCalendar>,
    ) -> Option<Assembled> {
        let of = |sources: &HashMap<String, SourceMaterial>| {
            let mut validated = validate(&scan(sources), sources, &self.validation);
            let is_told = |date: &ValidDate| self.is_plain_or_told(date);
            validated.dates.retain(is_told);
            let mut checks = self.second_look(&validated, sources.clone());
            checks.no_exam_refused = self.no_exam_refused.clone();
            if for_card {
                checks.kept = self.kept.clone();
                checks.open_in_kept = self.open_in_kept.clone();
                checks.no_exam_kept = self.no_exam_kept.clone();
            }
            self.assemble(&validated, checks, current).ok()
        };
        of(&without_earlier_years(sources, &self.validation)).or_else(|| of(sources))
    }
}

/// What the row of each week said of days off in the materials as they were read.
fn off_when_read(
    dates: &[ProposedDate],
    sources: &HashMap<String, SourceMaterial>,
) -> Vec<OffWhenRead> {
    let mut schedules: HashMap<&str, Schedule> = HashMap::new();
    let mut off: Vec<OffWhenRead> = Vec::new();
    for date in dates.iter().filter(|date| date.kind == DateKind::WeekStart) {
        let Some(week) = date.week else { continue };
        for words in &date.evidence {
            // (The keys can be the handles of the answer.)
            let mut sources = sources.values();
            let is_its = |source: &&SourceMaterial| source.material_id == words.material_id;
            let Some(source) = sources.find(is_its) else {
                continue;
            };
            let schedule = schedules
                .entry(&source.material_id)
                .or_insert_with(|| Schedule::of(&source.parts));
            off.extend(schedule.off_when_read(week, date.date, words));
        }
    }
    off
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::calendar::assemble::{AlternativeDate, CalendarConflict, resolution_of};
    use crate::calendar::candidates::tests::store_of_course;
    use crate::calendar::extraction::{ExtractedClaim, ExtractedWeek, WeekKind};
    use crate::calendar::proof::NotShownCode;
    use crate::calendar::text::TextPart;
    use crate::calendar::wording;
    use crate::dates::add_days;
    use crate::dates::parse::{NumericOrder, find_dates, normalise};
    use crate::term::DateSpan;
    use crate::term::phase::teaching_week_on;

    pub(in crate::calendar) fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn material(id: &str, text: &str) -> (String, SourceMaterial) {
        let part = TextPart {
            locator: None,
            text: text.into(),
        };
        let source = SourceMaterial {
            material_id: id.into(),
            title: id.into(),
            url: None,
            published_at: None,
            parts: vec![part],
        };
        (id.into(), source)
    }

    /// A course with these materials, read on `today`; a fall session unless `today` is later.
    pub(in crate::calendar) fn inputs(materials: &[(&str, &str)], today: &str) -> ReadingInputs {
        ReadingInputs {
            course_id: "demo".into(),
            candidates: Vec::new(),
            sources: materials
                .iter()
                .map(|(id, text)| material(id, text))
                .collect(),
            manifest: Vec::new(),
            texts: Vec::new(),
            kept: Vec::new(),
            open_in_kept: Vec::new(),
            no_exam_kept: Vec::new(),
            no_exam_refused: BTreeSet::new(),
            exams_told: None,
            validation: ValidationContext {
                today: Some(day(today)),
                ..ValidationContext::default()
            },
            checks: CrossChecks::default(),
            current_week: None,
            current_phase: CoursePhase::Unknown,
            today: day(today),
            full_year: false,
        }
    }

    pub(in crate::calendar) const FALL: &str = "2026-09-28";
    /// How many texts `any_text_is_read_…` makes up.
    const TEXTS: usize = 2_000;

    pub(in crate::calendar) fn scanned(text: &str) -> Assembled {
        inputs(&[("outline", text)], FALL)
            .scan(None)
            .unwrap_or_else(|| panic!("no proposal: {text}"))
    }

    pub(in crate::calendar) fn claim(
        kind: ClaimKind,
        date: &str,
        end: Option<&str>,
        quote: &str,
    ) -> ExtractedClaim {
        ExtractedClaim {
            kind,
            date: date.into(),
            end_date: end.map(str::to_string),
            label: String::new(),
            quote: quote.into(),
            source: "outline".into(),
        }
    }

    fn row(week: i64, date: Option<&str>, kind: WeekKind, quote: &str) -> ExtractedWeek {
        ExtractedWeek {
            week,
            starts_on: date.map(str::to_string),
            kind,
            topic: None,
            quote: quote.into(),
            header_quote: None,
            source: "outline".into(),
            carried: false,
        }
    }

    fn answer(claims: Vec<ExtractedClaim>, weeks: Vec<ExtractedWeek>) -> CalendarExtraction {
        CalendarExtraction {
            stated_term: StatedTerm::default(),
            claims,
            weeks,
            not_found: Vec::new(),
        }
    }

    /// What a reader's answer about one outline becomes.
    pub(in crate::calendar) fn read(
        text: &str,
        claims: Vec<ExtractedClaim>,
        weeks: Vec<ExtractedWeek>,
    ) -> Assembled {
        let inputs = inputs(&[("outline", text)], FALL);
        inputs
            .propose(&answer(claims, weeks), &inputs.sources, None)
            .unwrap_or_else(|_| panic!("no proposal: {text}"))
    }

    /// A reader may quote a row only up to its topic. What the row says of days off is known later,
    /// also behind the 300 characters of a quote, and whether the week was plainly off. The quote
    /// and the dates stay as they are.
    #[test]
    fn a_week_that_is_off_when_it_is_read_is_known() {
        // What the rows said, and whether plainly, with the answer's quotes of weeks 1 and 2.
        let off = |text: &str, quoted: [&str; 2]| -> Vec<(Vec<String>, bool)> {
            let last = "The last day of classes is Tuesday, December 1, 2026.";
            let inputs = inputs(&[("outline", &format!("{last}\n{text}"))], FALL);
            let quoted_days = ["2026-09-08", "2026-09-15"];
            let weeks = vec![
                row(1, Some(quoted_days[0]), WeekKind::Teaching, quoted[0]),
                row(2, Some(quoted_days[1]), WeekKind::Teaching, quoted[1]),
            ];
            let claims = vec![claim(ClaimKind::LastClass, "2026-12-01", None, last)];
            // (An answer names its materials by handles.)
            let mut answer = answer(claims, weeks);
            answer
                .claims
                .iter_mut()
                .for_each(|c| c.source = "c1".into());
            answer.weeks.iter_mut().for_each(|w| w.source = "c1".into());
            let sources = inputs.sources.values().cloned();
            let by_handle = sources.map(|source| ("c1".to_string(), source)).collect();
            let proposal = inputs
                .propose(&answer, &by_handle, None)
                .unwrap_or_else(|_| panic!("no proposal: {text}"));
            let segment = &proposal.calendar.segments[0];
            let first = (segment.first_class.to_string(), segment.first_week_number);
            assert_eq!(first, ("2026-09-08".to_string(), 1), "{text}");
            let weeks = proposal.dates.iter();
            let weeks = weeks.filter(|date| date.kind == DateKind::WeekStart);
            let kept: Vec<&str> = weeks
                .map(|week| week.evidence[0].quote.as_deref().unwrap())
                .collect();
            assert_eq!(kept, quoted, "{text}");
            let read = proposal.off_when_read.into_iter();
            read.map(|read| {
                let expected = quoted_days[read.week as usize - 1];
                let its = (&read.material_id[..], &read.day.to_string()[..]);
                assert_eq!(its, ("outline", expected));
                (read.words, read.plainly)
            })
            .collect()
        };
        let plain = |two: &str, three: &str| {
            format!(
                "Week 1 (September 8): {two}\nWeek 2 (September 15): {three}\nWeek 3 (September 22): Sand\n"
            )
        };
        let table = |three: &str| {
            format!(
                "Week\tDate\tTopic\tReading\n1\tSept 8\tKiln\tChapter 2\n{three}\n\
                 3\tSept 22\tSand\tChapter 4\n"
            )
        };
        let cells = |three: &str| {
            format!("Week\nDate\nTopic\n1\nSept 8\nKiln\n{three}\n3\nSept 22\nSand\n")
        };
        let short = ["Week 1 (September 8)", "Week 2 (September 15)"];
        // (With a list of readings that is longer than a quote may be.)
        let long = |note: &str| {
            let readings = "Read on. ".repeat(40);
            format!(
                "Week\nDate\nReading\nNotes\n1\nSept 8\nKiln\nRoom 1\n\
                 2\nSept 15\n{readings}\n{note}\n3\nSept 22\nSand\nRoom 1\n"
            )
        };
        let rows = ["1 Sept 8 Kiln", "2 Sept 15"];
        let whole = [short[0], "Week 2 (September 15): Glass - class cancelled"];
        let two = |row: &str| table(&format!("2\tSept 15\t{row}"));
        for (text, quoted, said, plainly) in [
            (plain("Kiln", "Glass"), short, vec![], false),
            (
                plain("Kiln", "Glass - quiz 1 cancelled"),
                short,
                vec![],
                false,
            ),
            (
                plain("Kiln", "Glass - Class cancelled"),
                short,
                vec!["week 2 (september 15): glass - class cancelled"],
                true,
            ),
            // (Also where the quote says so itself.)
            (
                plain("Kiln", "Glass - class cancelled"),
                whole,
                vec!["week 2 (september 15): glass - class cancelled"],
                true,
            ),
            (
                two("Glass - CANCELLED\tChapter 3"),
                rows,
                vec!["glass - cancelled"],
                false,
            ),
            (
                two("Glass\tClass cancelled"),
                rows,
                vec!["class cancelled"],
                true,
            ),
            (
                two("Glass\tNo class Sept 17"),
                rows,
                vec!["no class sept 17"],
                false,
            ),
            (cells("2\nSept 15\nNo class"), rows, vec!["no class"], true),
            (long("Class cancelled"), rows, vec!["class cancelled"], true),
            (long("Room 1"), rows, vec![], false),
            // (With another class of the week.)
            (
                two("No class\tRoom 1\n2\tSept 17\tClass cancelled\tRoom 2"),
                rows,
                vec!["no class", "class cancelled"],
                true,
            ),
        ] {
            let said: Vec<String> = said.into_iter().map(String::from).collect();
            let expected = vec![(vec![], false), (said, plainly)];
            assert_eq!(off(&text, quoted), expected, "{text}");
        }
    }

    /// The week number the proposal gives a day.
    fn week(proposal: &Assembled, on: &str) -> Option<u32> {
        teaching_week_on(&resolution_of(&proposal.calendar), day(on))
    }

    fn breaks(proposal: &Assembled) -> Vec<(DateSpan, bool)> {
        let breaks = proposal.calendar.breaks.iter();
        breaks.map(|b| (b.span, b.numbered)).collect()
    }

    fn span(start: &str, end: &str) -> DateSpan {
        DateSpan {
            start: day(start),
            end: day(end),
        }
    }

    /// The conflicts about `kind`, each with the dates to choose from.
    fn asks(proposal: &Assembled, kind: DateKind) -> Vec<Vec<String>> {
        let of_kind = |c: &&CalendarConflict| c.kind == kind;
        let options = |c: &CalendarConflict| {
            let dates = c.options.iter();
            dates.map(|option| option.date.to_string()).collect()
        };
        proposal
            .conflicts
            .iter()
            .filter(of_kind)
            .map(options)
            .collect()
    }

    /// What the proposal says isn't shown.
    pub(in crate::calendar) fn open(proposal: &Assembled) -> Vec<NotShownCode> {
        proposal.not_shown.iter().map(|what| what.code).collect()
    }

    const FALL_DATES: &str =
        "Classes begin September 8, 2026. The last class is December 1, 2026.\n";

    fn fall_claims() -> Vec<ExtractedClaim> {
        vec![
            claim(
                ClaimKind::FirstClass,
                "2026-09-08",
                None,
                "Classes begin September 8, 2026.",
            ),
            claim(
                ClaimKind::LastClass,
                "2026-12-01",
                None,
                "The last class is December 1, 2026.",
            ),
        ]
    }

    /// Rows "Week n (date): topic" for the Tuesdays of a fall term; `break_row` is the line of
    /// the week of October 27, whose number is taken when the line has one.
    fn tuesdays(break_row: &str, numbered: bool, dated: impl Fn(u32) -> bool) -> String {
        let mut text = String::new();
        let mut number = 0;
        for week in 0..13 {
            let on = add_days(day("2026-09-08"), 7 * week);
            if week == 7 {
                text += &format!("{break_row}\n");
                number += u32::from(numbered);
                continue;
            }
            number += 1;
            let date = on.format("%b %-d");
            text += &match dated(number) {
                true => format!("Week {number} ({date}): topic\n"),
                false => format!("Week {number}: topic\n"),
            };
        }
        text
    }

    // A reading week whose row has a number and no date.

    #[test]
    fn a_numbered_reading_week_without_a_date_takes_its_number() {
        for row in [
            "Week 8: Reading week, no class",
            "Week 8: Break",
            "Week 8: Fall recess",
        ] {
            let dates = format!("{FALL_DATES}Reading week: October 26 to 30.\n\n");
            // Every other row dated, and only the first one.
            for table in [
                tuesdays(row, true, |_| true),
                tuesdays(row, true, |n| n == 1),
            ] {
                let proposal = scanned(&format!("{dates}{table}"));
                assert_eq!(
                    breaks(&proposal),
                    [(span("2026-10-26", "2026-10-30"), true)],
                    "{row}"
                );
                assert_eq!(week(&proposal, "2026-11-03"), Some(9), "{row}");
                assert_eq!(week(&proposal, "2026-09-08"), Some(1), "{row}");
                // Only dated rows on both sides show it.
                let whole = table.matches("topic").count() == table.matches("): topic").count();
                assert_eq!(proposal.passing, whole, "{row}: {:?}", proposal.not_shown);
            }
        }
    }

    #[test]
    fn rows_after_an_undated_reading_week_decide_its_number() {
        // Only week 9 is dated: the break took number 8, the first class stays week 1.
        let table = tuesdays("Week 8: Reading week", true, |number| number == 9);
        let text = format!("{FALL_DATES}Reading week: October 26 to 30.\n\n{table}");
        let proposal = scanned(&text);
        assert_eq!(week(&proposal, "2026-09-08"), Some(1));
        assert_eq!(week(&proposal, "2026-11-03"), Some(9));
        assert_eq!(open(&proposal), [NotShownCode::WeekAfterBreak]);
        // One row after a break that no row of the table is about.
        let text = format!(
            "{FALL_DATES}Reading week (Week 8) is October 26 to 30.\nWeek 9 (November 3): midterm in class.\n"
        );
        let proposal = scanned(&text);
        assert_eq!(week(&proposal, "2026-09-28"), Some(4));
        assert_eq!(week(&proposal, "2026-11-03"), Some(9));
        // The break's own number is as good as one on either side.
        assert!(proposal.passing, "{:?}", proposal.not_shown);
    }

    #[test]
    fn rows_that_fit_no_count_are_named() {
        // Two weeks too many after the reading week: no reading of it explains them.
        let table = tuesdays("Week 8: Reading week", true, |number| number < 7);
        let text = format!(
            "{FALL_DATES}Reading week: October 26 to 30.\n\n{table}Week 11 (Nov 3): topic\n"
        );
        let proposal = scanned(&text);
        assert!(!proposal.passing);
        let misfit = proposal
            .not_shown
            .iter()
            .find(|w| w.code == NotShownCode::WeekDoesNotFit);
        assert_eq!(
            misfit.and_then(|w| w.week),
            Some(11),
            "{:?}",
            proposal.not_shown
        );
    }

    #[test]
    fn what_the_rows_leave_open_is_no_question() {
        // No row after the break: it may have a number.
        let rows: String = tuesdays("", false, |_| true)
            .lines()
            .take(7)
            .map(|line| format!("{line}\n"))
            .collect();
        let proposal = scanned(&format!("{FALL_DATES}{BREAK_IN_TEXT}\n{rows}"));
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        let [left] = &proposal.not_shown[..] else {
            panic!("{:?}", proposal.not_shown)
        };
        assert_eq!(
            (left.code, left.week),
            (NotShownCode::WeekAfterBreak, Some(8))
        );
        assert_eq!(
            (left.date, left.end),
            (Some(day("2026-10-26")), Some(day("2026-10-30")))
        );
        // Rows without dates whose reading week is another one than the days say.
        let table = tuesdays("", false, |_| false).replace("Week 6:", "Week 6: Reading week");
        let proposal = scanned(&format!("{FALL_DATES}{BREAK_IN_TEXT}\n{table}"));
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert_eq!(
            open(&proposal),
            [NotShownCode::WeekAfterBreak, NotShownCode::DaysOff]
        );
    }

    // Due dates in a row.

    #[test]
    fn a_due_date_in_a_row_is_not_its_weeks_start() {
        let rows = "Week 1: Introduction (quiz 1 due Sept 14)\nWeek 2: Sampling. Essay 1 due Sept 22\nWeek 3 (Sept 22): Surveys\nWeek 4: Interviews\nWeek 5: Archives; test on Oct 13\n";
        let proposal = scanned(&format!("{FALL_DATES}\n{rows}"));
        assert_eq!(week(&proposal, "2026-09-08"), Some(1));
        assert_eq!(week(&proposal, "2026-10-06"), Some(5));
        assert!(
            proposal
                .calendar
                .weeks
                .iter()
                .all(|w| w.number != 1 || w.starts_on < day("2026-09-14"))
        );
        // The same rows from a reader that took the due dates for the weeks' starts.
        let weeks = vec![
            row(
                1,
                Some("2026-09-14"),
                WeekKind::Teaching,
                "Week 1: Introduction (quiz 1 due Sept 14)",
            ),
            row(
                2,
                Some("2026-09-22"),
                WeekKind::Teaching,
                "Week 2: Sampling. Essay 1 due Sept 22",
            ),
            row(
                3,
                Some("2026-09-22"),
                WeekKind::Teaching,
                "Week 3 (Sept 22): Surveys",
            ),
        ];
        let text = format!("{FALL_DATES}\n{rows}");
        let proposal = read(&text, fall_claims(), weeks);
        assert_eq!(week(&proposal, "2026-09-08"), Some(1));
        assert_eq!(week(&proposal, "2026-09-15"), Some(2));
        // The rows keep their place, with the days the dated one gives them.
        assert!(proposal.dropped.is_empty(), "{:?}", proposal.dropped);
        let starts: Vec<String> = proposal
            .calendar
            .weeks
            .iter()
            .map(|w| w.starts_on.to_string())
            .collect();
        assert_eq!(starts, ["2026-09-08", "2026-09-15", "2026-09-22"]);
    }

    #[test]
    fn a_deadline_or_an_exam_is_no_class_and_no_break() {
        let text = format!(
            "{FALL_DATES}8 | Reading week | Essay 1 due Nov 2\nFirst class quiz: September 14.\nExam period: December 9 to 22. Classes end before it.\n"
        );
        let own = fall_claims().len();
        for (kind, date, quote) in [
            (
                ClaimKind::Break,
                "2026-11-02",
                "8 | Reading week | Essay 1 due Nov 2",
            ),
            (
                ClaimKind::FirstClass,
                "2026-09-14",
                "First class quiz: September 14.",
            ),
            (
                ClaimKind::LastClass,
                "2026-12-09",
                "Exam period: December 9 to 22.",
            ),
        ] {
            let mut claims = fall_claims();
            claims.push(claim(kind, date, None, quote));
            let proposal = read(&text, claims, Vec::new());
            assert_eq!(proposal.dates.len(), own, "{quote}");
            assert_eq!(
                proposal.dropped.iter().map(|d| d.count).sum::<u32>(),
                1,
                "{quote}"
            );
        }
    }

    #[test]
    fn one_range_gives_the_first_and_the_last_class() {
        for words in [
            "Lectures run from September 9 to December 9.",
            "Classes are held from the 9th of September to the 9th of December.",
        ] {
            let claims = vec![
                claim(ClaimKind::FirstClass, "09-09", None, words),
                claim(ClaimKind::LastClass, "12-09", None, words),
            ];
            let proposal = read(words, claims, Vec::new());
            let half = &proposal.calendar.segments[0];
            assert_eq!(half.first_class, day("2026-09-09"), "{words}");
            assert_eq!(half.last_class, Some(day("2026-12-09")), "{words}");
            assert_eq!(
                open(&proposal),
                [NotShownCode::Year, NotShownCode::WeekNumbers]
            );
        }
    }

    /// The first class a scan finds, and whether something is open about it.
    fn first_class_of(materials: &[(&str, &str)]) -> Option<(String, bool)> {
        let proposal = inputs(materials, FALL).scan(None)?;
        let first = proposal.calendar.segments[0].first_class.to_string();
        let asked = !asks(&proposal, DateKind::FirstClass).is_empty();
        Some((
            first,
            asked || open(&proposal).contains(&NotShownCode::FirstClass),
        ))
    }

    /// Twelve rows, a week apart from `first` on, each as `row` writes its number and day.
    fn rows_from(first: &str, row: impl Fn(i64, NaiveDate) -> String) -> String {
        let rows = (0..12).map(|week| row(week + 1, add_days(day(first), 7 * week)));
        rows.map(|row| format!("{row}\n")).collect()
    }

    #[test]
    fn a_date_in_a_rows_words_is_not_the_rows_own() {
        let on = |date: NaiveDate| date.format("%b %-d").to_string();
        let first = |text: &str| first_class_of(&[("outline", text)]);
        // Homework: no date of a class at all.
        for table in [
            rows_from("2026-09-15", |week, date| {
                format!("Week {week}: topic, HW {week} ({})", on(date))
            }),
            format!(
                "Week | Topic | Homework\n{}",
                rows_from("2026-09-15", |week, date| format!(
                    "{week} | topic | {}",
                    on(date)
                ))
            ),
        ] {
            assert_eq!(first(&table), None, "{table}");
        }
        // Something else that starts then: nothing says that it is the class.
        let table = rows_from("2026-09-17", |week, date| {
            format!("Week {week}: topic, film on {}", on(date))
        });
        assert_eq!(first(&table), Some(("2026-09-17".into(), true)));
        // They count as the rows' dates only where all of them fit.
        let week_2 = |words: &str| week(&scanned(&format!("{words}{table}")), "2026-09-15");
        assert_eq!(week_2(FALL_DATES), Some(2));
        let proposal = scanned(&format!("{FALL_DATES}{table}"));
        assert!(
            proposal.calendar.weeks.is_empty(),
            "{:?}",
            proposal.calendar.weeks
        );
        assert!(asks(&proposal, DateKind::WeekStart).is_empty());
    }

    #[test]
    fn the_first_row_may_have_no_class() {
        let table = rows_from("2026-09-07", |week, date| {
            let topic = if week == 1 {
                "Labour Day, no class"
            } else {
                "topic"
            };
            format!("{week} | {} | {topic}", date.format("%b %-d"))
        });
        let text = format!("Lectures: Mondays at 2 pm.\n\nWeek | Date | Topic\n{table}");
        let proposal = scanned(&text);
        assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-14"));
        assert_eq!(week(&proposal, "2026-09-14"), Some(2));
        assert!(!proposal.passing);
    }

    #[test]
    fn the_start_of_a_week_is_no_first_class() {
        let first = |text: String| first_class_of(&[("outline", &text)]).unwrap();
        let day_and =
            |week: i64, date: NaiveDate| format!("Week {week} ({}): topic", date.format("%b %-d"));
        let mondays = rows_from("2026-09-14", day_and);
        // Mondays, where classes are on other days or nobody knows.
        for words in [
            "Lectures are on Thursdays. Office hours: Mondays, 2 to 4.",
            "Homework is due on Mondays.",
            "Tutorials meet on Mondays.",
        ] {
            assert!(first(format!("{words}\n\n{mondays}")).1, "{words}");
        }
        assert!(!first(format!("Our class meets on Mondays.\n\n{mondays}")).1);
        // The first one after a holiday isn't a Monday.
        let after_holiday = mondays.replacen("Sep 14", "Sep 15", 1);
        assert!(first(after_holiday).1);
        // Stretches of days, and weeks that start on Sundays.
        let stretch = |week: i64, date: NaiveDate| {
            let end = add_days(date, 4 - i64::from(week == 1) * 2);
            let from = if week == 1 { add_days(date, 2) } else { date };
            let days = [from, end].map(|on| on.format("%b %-d").to_string());
            format!("{week} | {} - {} | topic", days[0], days[1])
        };
        let table = rows_from("2026-09-07", stretch);
        assert!(first(format!("Week | Dates | Topic\n{table}")).1);
        assert!(first(rows_from("2026-09-13", day_and)).1);
        // Tuesdays are days of class.
        assert!(!first(rows_from("2026-09-15", day_and)).1);
    }

    #[test]
    fn the_first_weeks_of_several_materials() {
        let table = |from: &str| {
            rows_from(from, |week, date| {
                format!("Week {week} ({}): topic", date.format("%b %-d"))
            })
        };
        let (lectures, tutorials) = (table("2026-09-15"), table("2026-09-17"));
        // Two days of one week: the earlier one, and nothing says which is the first class.
        let both = [("lectures", &*lectures), ("tutorials", &*tutorials)];
        assert_eq!(first_class_of(&both), Some(("2026-09-15".into(), true)));
        assert!(!first_class_of(&both[..1]).unwrap().1);
        // Two weeks: the student chooses.
        let earlier = table("2026-09-08");
        let proposal = inputs(&[("lectures", &lectures), ("web page", &earlier)], FALL)
            .scan(None)
            .unwrap();
        let asked = asks(&proposal, DateKind::FirstClass);
        assert_eq!(asked.first().map(Vec::len), Some(2), "{asked:?}");
    }

    #[test]
    fn a_statement_numbers_its_own_date() {
        let proposal = scanned(concat!(
            "First seminar: October 6, 2026 (Week 2).\n",
            "Reading week falls in Week 7 and runs from November 9 to 13.\n",
            "Last seminar: December 8, 2026 (Week 11).\n",
        ));
        assert_eq!(proposal.calendar.segments[0].first_week_number, 2);
        assert_eq!(
            breaks(&proposal),
            [(span("2026-11-09", "2026-11-13"), true)]
        );
        assert_eq!(week(&proposal, "2026-12-08"), Some(11));
        for (words, number) in [
            ("Reading week is in Week 8, October 26-30.", Some(8)),
            ("Reading week (week 8) is from October 26 to 30.", Some(8)),
            // No number of this week's.
            ("After 7 weeks comes the reading week, October 26-30.", None),
            (
                "Reading week, October 26-30, is between weeks 7 and 8.",
                None,
            ),
            ("Reading week 26-30 October.", None),
            (
                "After a busy Week 7, Week 8 has no class, October 26-30.",
                None,
            ),
        ] {
            let (_, source) = material("outline", words);
            let sources = HashMap::from([("outline".to_string(), source)]);
            let marks = proof::facts(&sources, day("2026-09-08")).marks;
            let found = marks.first().map(|mark| mark.week);
            assert_eq!(found, number, "{words}");
        }
    }

    #[test]
    fn each_class_keeps_its_own_date() {
        let proposal = scanned(
            "The first lecture and the last lecture (December 8) are in Hall A. Classes begin September 8.\n",
        );
        assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-08"));
        let proposal = scanned("First day of class: September 8. Last day of class: December 8.\n");
        let half = &proposal.calendar.segments[0];
        assert_eq!(half.first_class, day("2026-09-08"));
        assert_eq!(half.last_class, Some(day("2026-12-08")));
        // The classes beside a break are in the middle of the course.
        for beside in [
            "The last class before the break is October 23.",
            "The first class after the break is November 3.",
            "The first lecture after reading week is on November 3.",
            "The last lecture before the fall break is on October 23.",
        ] {
            let proposal = scanned(&format!("{FALL_DATES}{beside}\n"));
            assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
            let mut dates = proposal.dates.iter();
            assert!(dates.all(|date| date.alternatives.is_empty()), "{beside}");
        }
    }

    #[test]
    fn a_material_of_another_year_keeps_its_year() {
        let this_year =
            "Fall 2026. The first class is on September 8, the last class on December 8.\n";
        // Old dates in a reading list or a policy say nothing about the outline's year.
        let policy = "Read: Stones, March 3, 2019. The policy of May 5, 2021 applies.\nReading week: October 26-30.\n";
        let proposal = scanned(&format!("{this_year}{policy}"));
        assert_eq!(breaks(&proposal).len(), 1);
        let no_term = this_year.replace("Fall 2026. ", "");
        assert_eq!(breaks(&scanned(&format!("{no_term}{policy}"))).len(), 1);
        // Last year's schedule, whose only year is in its heading.
        let old = "Fall 2025 important dates\nReading week: October 27-31.\n";
        let both = [("new", this_year), ("a old", old)];
        let proposal = inputs(&both, FALL).scan(None).unwrap();
        assert_eq!(breaks(&proposal), []);
        // An outline whose heading still has last year's term is read when nothing else has dates.
        let no_dates = "Fall 2026. The dates will be announced in class.";
        let old = "Fall 2025\nThe first class is on Tuesday, September 8, 2026.\nThe last class is on Tuesday, December 8, 2026.\n";
        let both = [("new", no_dates), ("a old", old)];
        let proposal = inputs(&both, FALL).scan(None).unwrap();
        assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-08"));
    }

    /// An outline of last year beside this year's is left out; one of this year that only names
    /// an older term is read.
    #[test]
    fn only_an_outline_headed_by_an_older_term_is_left_out() {
        let this_year = format!(
            "Fall 2026\n{FALL_DATES}{BREAK_IN_TEXT}{}",
            tuesdays("", false, |_| true)
        );
        let beside = |title: &str, text: &str| {
            let both = [("outline", this_year.as_str()), (title, text)];
            let proposal = inputs(&both, FALL).scan(None).unwrap();
            let off = breaks(&proposal).len();
            (off, proposal.passing, open(&proposal))
        };
        let dates = "First class: Tuesday, September 9\nLast class: Tuesday, December 2\n\
            No class on November 11.\n";
        for (title, heading) in [
            ("old", "DEMO101 Landscapes, Fall 2025"),
            (
                "old",
                "# DEMO101 Landscapes\n\n**Fall 2025** — Mondays, 1:10 to 2:30",
            ),
            ("old", "Course outline DEMO101 Fall 2025"),
            ("old", "Fall 2025 important dates"),
            ("old", "风景导论 2025年秋季教学大纲"),
            ("old", "2025—2026学年第一学期"),
            ("Syllabus Fall 2025.pdf", "DEMO101 Landscapes"),
        ] {
            assert_eq!(
                beside(title, &format!("{heading}\n{dates}")),
                (1, true, vec![]),
                "{heading}"
            );
            // A day of this year in it, or this year's term: the heading may be a leftover.
            for more in ["There is no class on November 10, 2026.", "Fall 2026"] {
                let (_, passing, _) = beside(title, &format!("{heading}\n{dates}{more}\n"));
                assert!(!passing, "{heading} {more}");
            }
        }
        for heading in [
            "Outline (based on the Fall 2025 outline, revised in August)",
            "Changes to the schedule compared with Fall 2025",
            "Main text: Larkin, Stones and Rivers (2nd printing, Spring 2019)",
            "DEMO101 Landscapes (DEMO100 before Fall 2024)",
            "DEMO101 Landscapes (was DEMO100, Fall 2024)",
            "Fall 2024 students asked for shorter readings.",
            "Course approved Spring 2019",
            "First taught: Fall 2024",
            "Instructor: R. Vale, winner of the Fall 2024 teaching award",
            "Seminar (Prüfungsordnung ab WiSe 2019/20)",
            "2023—2024学年第一学期制定",
            "本大纲在2025年秋季版本的基础上修订",
            // Every term before the last one named isn't an earlier one.
            "The course is offered again in Fall 2027.",
            "DEMO101 Landscapes, Fall 2027",
        ] {
            // It isn't clear which year its days are of: that is listed.
            let (_, passing, open) =
                beside("page", &format!("{heading}\nNo class on November 10.\n"));
            assert!(!passing, "{heading}");
            let year = [NotShownCode::AnotherYear, NotShownCode::Year];
            assert!(
                open.iter().any(|code| year.contains(code)),
                "{heading} {open:?}"
            );
        }
        // This year's term is named, after an older one.
        for heading in [
            "This outline replaces the one of Fall 2025.\nFall 2026",
            "2023—2024学年第一学期制定，2026年秋季使用",
            "Students admitted before Fall 2024 need a form.\n2026-2027 Fall Semester",
        ] {
            let text = format!("{heading}\nNo class on November 10.\n");
            assert_eq!(beside("page", &text).0, 2, "{heading}");
        }
    }

    /// The names of files say it too, as `candidates` reads them.
    #[test]
    fn an_outline_of_an_earlier_year_is_told_by_the_name_of_its_file() {
        let (_, course) = store_of_course("DEMO101 Landscapes");
        let this_year = format!(
            "Fall 2026\n{FALL_DATES}{BREAK_IN_TEXT}{}",
            tuesdays("", false, |_| true)
        );
        let beside = |title: &str, text: &str, start: Option<&str>| {
            let both = [("outline", this_year.as_str()), (title, text)];
            let mut inputs = inputs(&both, FALL);
            inputs.validation.own_name = OwnName::of(&course);
            inputs.validation.teaching_start = start.map(day);
            inputs.validation.outer_frame = start.map(|_| DateSpan {
                start: day("2026-09-01"),
                end: day("2026-12-31"),
            });
            let proposal = inputs.scan(None).unwrap();
            (breaks(&proposal).len(), proposal.passing)
        };
        let start = Some("2026-09-08");
        let dates = "DEMO101 Landscapes\nFirst class: Tuesday, September 9\n\
            Last class: Tuesday, December 2\nNo class on November 11.\n";
        for title in [
            "Syllabus_Fall2025.pdf",
            "DEMO101-outline-fall-2025.docx",
            "DEMO101_Outline_F25 (1).pdf",
            "FALL2025_Syllabus.pdf",
            "CourseOutlineW25.pdf",
            "Seminarplan_WiSe25.pdf",
            "Seminarplan WS25_26.pdf",
            "plan_de_cours_A25.pdf",
            "Syllabus2025.pdf",
            "Course outline 2025-26.pdf",
            "DEMO101_F25.pdf",
            "Syllabus Landscapes 2025.pdf",
            // The winter before a course of the fall is over too.
            "Syllabus_W26.pdf",
            "Syllabus_F25_W26.pdf",
            "Seminarplan SS26.pdf",
            "Seminarplan SoSe 2026.pdf",
        ] {
            assert_eq!(beside(title, dates, start), (1, true), "{title}");
            // Nothing tells the course's year, or the text has a day or a term of it.
            assert!(!beside(title, dates, None).1, "{title}");
            for more in ["There is no class on November 10, 2026.", "Fall 2026"] {
                assert!(
                    !beside(title, &format!("{dates}{more}\n"), start).1,
                    "{title}"
                );
            }
        }
        // Two days of that year leave no doubt, whatever else it says about this one.
        let full = dates
            .replace("9\n", "9, 2025\n")
            .replace("2\n", "2, 2025\n");
        for title in [
            "Syllabus_F25.pdf",
            "Syllabus2025.pdf",
            "Outline 2025-26.pdf",
        ] {
            let text = format!("{full}Registration for Fall 2026 is open.\n");
            assert_eq!(beside(title, &text, start), (1, true), "{title}");
            let text = format!("{dates}Registration for Fall 2026 is open.\n");
            assert!(!beside(title, &text, start).1, "{title}");
        }
        // It may be this year's: the year is of something else, or the title isn't an outline's.
        for title in [
            "Syllabus_2023, revised 2025.pdf",
            "Syllabus template 2025.pdf",
            "Syllabus_textbook_2024.pdf",
            "Outline_template_2022.docx",
            // Also where the word isn't beside the year.
            "Textbook_syllabus_2024.pdf",
            "Syllabus_updated_2025.pdf",
            "Templates_outline_2025.docx",
            "Plan_de_cours_2025_final_modèle.docx",
            "Gabarit_plan_de_cours_2025.docx",
            "3e_édition_plan_de_cours_2025.pdf",
            "Kursvorlage_Seminarplan_2025.docx",
            "Seminarplan_2025_final_Muster.docx",
            "2. Ausgabe Seminarplan 2025.pdf",
            "Plantilla_syllabus_2025.docx",
            "3a_edición_syllabus_2025.pdf",
            "模板_教学大纲2025.docx",
            "Olympics 2024 outline.pdf",
            "Elections 2025, readings.pdf",
            "DEMO101_Outline_v25.pdf",
            "DEMO101 Sections 24-25 Syllabus.pdf",
            "DEMO101 Section S24 Syllabus.pdf",
            "DEMO101 / DEMO 2025 Syllabus.pdf",
        ] {
            assert!(!beside(title, dates, start).1, "{title}");
        }
        // This year's, under a heading that is still last year's: it is read, and its year listed.
        // Not so if the title names another term than this one.
        let text = "DEMO101 Landscapes, Fall 2025\nNo class on November 10.\n";
        for (title, left_out) in [
            ("Syllabus_F26.pdf", false),
            ("FALL2026-outline.pdf", false),
            ("Outline 2026-27.pdf", false),
            ("Syllabus.pdf", true),
            ("Outline_F25.pdf", true),
            ("Outline 2025-26.pdf", true),
            ("Syllabus 2026.pdf", false),
            ("Syllabus_W26.pdf", true),
            ("Syllabus_W27.pdf", true),
            ("Syllabus_F25_W26.pdf", true),
            ("Syllabus Fall 2025 - Winter 2026.pdf", true),
            ("Plan de cours Automne 2025 - Hiver 2026.pdf", true),
        ] {
            assert_eq!(beside(title, text, start), (1, left_out), "{title}");
        }
        let text = "DEMO101 Landscapes, Winter 2026\nNo class on November 10.\n";
        for (title, left_out) in [
            ("Syllabus_F26.pdf", false),
            ("Outline 2026-27.pdf", false),
            // The winter was in that year.
            ("Syllabus 2026.pdf", true),
        ] {
            let days = if left_out { 1 } else { 2 };
            assert_eq!(beside(title, text, start), (days, left_out), "{title}");
        }
        // A course that begins in January: last fall's outline isn't its own. "Syllabus 2025" may
        // be, and the school year is still the same.
        let winter =
            "Winter 2026\nClasses begin January 12, 2026. The last class is April 10, 2026.\n";
        let beside = |title: &str, text: &str| {
            let mut inputs = inputs(&[("outline", winter), (title, text)], "2026-02-02");
            inputs.validation.own_name = OwnName::of(&course);
            inputs.validation.teaching_start = Some(day("2026-01-12"));
            inputs.validation.outer_frame = Some(DateSpan {
                start: day("2026-01-05"),
                end: day("2026-04-30"),
            });
            let proposal = inputs.scan(None).unwrap();
            let year = [NotShownCode::AnotherYear, NotShownCode::Year];
            let asks = open(&proposal).iter().any(|code| year.contains(code));
            (breaks(&proposal).len(), asks)
        };
        let text = "DEMO101 Landscapes\nNo class on February 10.\n";
        for title in ["Syllabus_F25.pdf", "Outline_fall_25.pdf"] {
            assert_eq!(beside(title, text).0, 0, "{title}");
        }
        let this_years = [
            "Syllabus_2025.pdf",
            "Syllabus2025.pdf",
            "Outline 2025-26.pdf",
            "Syllabus_W26.pdf",
        ];
        for title in this_years {
            assert_eq!(beside(title, text).0, 1, "{title}");
        }
        // "2025-26" doesn't speak against its heading, "W26" does.
        let text = "DEMO101 Landscapes, Fall 2025\nNo class on February 10.\n";
        assert!(!beside("Outline 2025-26.pdf", text).1);
        assert!(beside("Syllabus_W26.pdf", text).1);
    }

    /// Last year's outline takes nothing from this year's beside it, and shows nothing alone.
    #[test]
    fn last_years_outline_takes_nothing_from_this_years() {
        let this_year = format!(
            "Fall 2026\n{FALL_DATES}{BREAK_IN_TEXT}{}",
            tuesdays("", false, |_| true)
        );
        let scan = |materials: &[(&str, &str)], today: &str| inputs(materials, today).scan(None);
        let days = |found: &Assembled| {
            let half = &found.calendar.segments[0];
            (half.first_class, half.last_class, breaks(found).len())
        };
        let full = (day("2026-09-08"), Some(day("2026-12-01")), 1);
        let dates = "First class: September 9.\nLast class: December 2.\n\
            Reading week: October 27 to 31.\n";
        let in_2025 = dates
            .replace("9.", "9, 2025.")
            .replace("2.", "2, 2025.")
            .replace("31.", "31, 2025.");
        for (says, settled) in [
            ("The course is offered again in Fall 2026.", true),
            ("DEMO101 will next be offered in Fall 2026.", true),
            ("Le cours sera offert de nouveau à l'automne 2026.", true),
            ("下次开课：2026年秋季", true),
            // Only its full dates show that this one is last year's.
            ("Registration for Fall 2026 is open.", false),
        ] {
            for (dates, settled) in [(dates, settled), (in_2025.as_str(), true)] {
                let old = format!("DEMO101 Landscapes, Fall 2025\n{says}\n{dates}");
                let alone = scan(&[("old", &old)], FALL);
                assert!(alone.is_none_or(|found| !found.passing), "{old}");
                let found = scan(&[("outline", &this_year), ("old", &old)], FALL).unwrap();
                assert_eq!(found.passing, settled, "{old}");
                assert!(!settled || days(&found) == full, "{old}");
            }
        }
        // This year's outline may cite an older term, and so may a note beside it.
        let notes = "Fall 2026. The first class is on September 8, 2026.";
        for cites in [
            "Readings: Larkin, Stones, Spring 2019.",
            "Adapted from Fall 2024.",
        ] {
            let text = "The first class is on September 8, 2026.\n\
                The last class is on December 1, 2026.\n\
                Reading week: October 26 to 30, 2026.\n";
            let found = scan(
                &[("outline", &format!("{text}{cites}")), ("note", notes)],
                FALL,
            );
            assert_eq!(days(&found.unwrap()), full, "{cites}");
        }
        // An old file's name, and days on which it was changed, over this year's outline.
        let kept = "DEMO101, Fall 2026\nFirst class: September 8.\nLast class: December 1.\n\
            Reading week: October 26 to 30.\nWritten September 3, 2025, changed October 1, 2025.";
        let found = scan(&[("Syllabus Fall 2025", kept), ("note", notes)], FALL).unwrap();
        assert_eq!(days(&found), full);
        let exam = "The final exam of Fall 2024 is posted. Our final exam is on December 17, 2026.";
        let found = scan(&[("outline", &this_year), ("note", exam)], FALL).unwrap();
        assert_eq!(found.calendar.final_exam_on, Some(day("2026-12-17")));
        // Without a known term both years may be in the frame: last year's outline alone keeps
        // its own year, and beside this year's nothing passes.
        let old = format!("DEMO101 Landscapes, Fall 2025\n{in_2025}");
        let alone = scan(&[("old", &old)], "2026-04-20").unwrap();
        let last_year = (day("2025-09-09"), Some(day("2025-12-02")), 1);
        assert_eq!(days(&alone), last_year);
        let both = [("outline", this_year.as_str()), ("old", old.as_str())];
        assert!(!scan(&both, "2026-04-20").unwrap().passing);
        // Where the frame begins inside last year's term, its later days aren't this year's.
        let found = scan(&both, "2026-06-15").unwrap();
        assert_eq!((found.passing, days(&found)), (true, full));
    }

    /// The university's dates, and "the course runs", where the class meets on other days.
    #[test]
    fn the_terms_dates_must_fit_the_rows() {
        // Week 1 is that of `first`; a row every seven days.
        let rows = |first: &str, count: u64| -> String {
            let row = |week| (week + 1, add_days(day(first), 7 * week).format("%B %-d"));
            let rows = (0..i64::try_from(count).unwrap()).map(row);
            rows.map(|(week, on)| format!("Week {week} ({on}): Maps\n"))
                .collect()
        };
        let (first, last) = (NotShownCode::FirstClass, NotShownCode::LastClass);
        let listed = |text: &str| {
            let mut listed = open(&scanned(&format!("DEMO101, Fall 2026\n{text}")));
            listed.retain(|code| [first, last].contains(code));
            listed
        };
        let (tuesdays, wednesdays) = (rows("2026-09-08", 13), rows("2026-09-09", 13));
        let mondays = rows("2026-09-07", 13);
        let from_2 = wednesdays.split_once('\n').unwrap().1.to_string();
        let half = rows("2026-09-09", 6) + "Week 7: Maps\nWeek 8: Maps\n";
        for (words, rows, expected) in [
            (
                "The course runs from September 8 to December 22.",
                &wednesdays,
                vec![first, last],
            ),
            (
                "The course runs from September 9 to December 16.",
                &wednesdays,
                vec![last],
            ),
            (
                "The course runs from September 9 to December 2.",
                &wednesdays,
                vec![],
            ),
            (
                "First day of classes: September 9. Last day of classes: December 4.",
                &wednesdays,
                vec![last],
            ),
            // The last class is a week after the last row, or the rows stand for their weeks.
            (
                "First day of classes: September 8. Last day of classes: December 8.",
                &tuesdays,
                vec![],
            ),
            (
                "First day of classes: September 9. Last day of classes: December 2.",
                &mondays,
                vec![],
            ),
            (
                "The course runs from September 9 to December 2.",
                &mondays,
                vec![],
            ),
            // The text says that the class meets on that day too.
            (
                "Lectures: Tuesdays and Thursdays. First day of classes: September 8. Last day of classes: December 3.",
                &tuesdays,
                vec![],
            ),
            (
                "Les cours commencent le mardi 8 septembre 2026. Les cours se terminent le mardi 1er décembre 2026.",
                &tuesdays,
                vec![],
            ),
            (
                "Les cours commencent le mardi 8 septembre 2026. Les cours finissent le vendredi 4 décembre 2026.",
                &tuesdays,
                vec![last],
            ),
            // Week 1 is a week later.
            (
                "The course runs from September 9 to December 2.",
                &rows("2026-09-16", 12),
                vec![NotShownCode::FirstClass],
            ),
            // The first row that is listed is Week 2.
            (
                "The course runs from September 9 to December 2.",
                &from_2,
                vec![],
            ),
            // The later rows have no dates.
            (
                "The course runs from September 9 to October 28.",
                &half,
                vec![],
            ),
            // One unit of several: its end isn't the course's.
            (
                "Exam period: December 9 to 22.\nThis unit begins on September 9 and ends on October 14.\nUnit 2: Sea",
                &wednesdays,
                vec![],
            ),
            (
                "Vorlesungsbeginn: 8. September. Vorlesungsende: 5. Dezember.",
                &tuesdays,
                vec![last],
            ),
        ] {
            assert_eq!(listed(&format!("{words}\n{rows}")), expected, "{words}");
        }
    }

    /// Deadlines with a week's number are no classes, in lists and in tables of their own.
    #[test]
    fn deadlines_give_no_first_and_no_last_class() {
        let scan = |text: &str| {
            let head = "DEMO101, Fall 2026\nFinal exam period: December 9 to 22.\n";
            inputs(&[("outline", &format!("{head}{text}"))], FALL).scan(None)
        };
        let ends = |found: &Assembled| {
            let half = &found.calendar.segments[0];
            (half.first_class, half.last_class)
        };
        let rows: String = (0..13)
            .map(|week| {
                let on = add_days(day("2026-09-09"), 7 * week).format("%b %-d");
                format!("Week {} ({on}): Maps\n", week + 1)
            })
            .collect();
        let due = [
            ("Sept 11", 1, "Survey due"),
            ("Oct 2", 4, "Essay 1 due"),
            ("Nov 20", 11, "Essay 2"),
            ("Dec 4", 13, "Final paper due"),
        ];
        let list = |form: &dyn Fn(&str, u32, &str) -> String| -> String {
            due.iter()
                .map(|(on, week, what)| form(on, *week, what))
                .collect()
        };
        let lists = [
            list(&|on, week, what| format!("- {on} (week {week}): {what}\n")),
            list(&|on, week, what| format!("Week {week} ({on}): {what}\n")),
            "Assessment | Week | Due date | Weight\n".to_string()
                + &list(&|on, week, what| format!("{what} | {week} | {on} | 25%\n")),
            "Tutorial\tWeek\tDate\n".to_string()
                + &list(&|on, week, _| format!("T{week}\t{week}\t{on}\n")),
            "What | Week | Due\n".to_string()
                + &list(&|on, week, what| format!("{what} | {week} | {on}\n")),
        ];
        let (first, last) = (day("2026-09-09"), day("2026-12-02"));
        for list in &lists {
            assert!(scan(list).is_none(), "{list}");
            // With the schedule, above it and below it.
            for text in [format!("{rows}\n{list}"), format!("{list}\n{rows}")] {
                let found = scan(&text).unwrap();
                assert_eq!(
                    (ends(&found), open(&found)),
                    ((first, Some(last)), vec![]),
                    "{text}"
                );
            }
            let stated = scan(&format!("Our first class is on September 9.\n{list}")).unwrap();
            assert_eq!(ends(&stated), (first, None), "{list}");
        }
        // The list's day before the first class, and one after the stated last class.
        let early = scan(&format!("- Sept 8 (week 1): Survey due\n{rows}")).unwrap();
        assert_eq!(ends(&early), (first, Some(last)));
        let late = format!("{rows}Our last class is on December 2.\n{}", lists[0]);
        assert_eq!(scan(&late).unwrap().conflicts, vec![]);
        // In the schedule itself the first row may name only what is due.
        let survey = scan(&rows.replacen("Maps", "Survey due", 1)).unwrap();
        assert_eq!(ends(&survey), (first, Some(last)));
        // A row with a topic is a class, and work due on the day of the class may be one.
        let last_row = |what: &str| {
            let found = scan(&format!(
                "{}Week 13 (Dec 2): {what}",
                &rows[..rows.rfind("Week 13").unwrap()]
            ));
            ends(&found.unwrap()).1
        };
        assert_eq!(last_row("Soil, final paper due"), Some(last));
        assert_eq!(last_row("Final paper due"), None);
    }

    /// The column of a table in which work is due has no dates of the weeks.
    #[test]
    fn a_german_column_of_work_doesnt_date_the_weeks() {
        let scan = |heading: &str, row: &dyn Fn(u32, &str, &str) -> String| {
            let rows: String = (0..12)
                .map(|week| {
                    let on = |from| add_days(day(from), 7 * week).format("%d.%m.%Y").to_string();
                    row(
                        u32::try_from(week).unwrap() + 1,
                        &on("2026-09-08"),
                        &on("2026-09-15"),
                    )
                })
                .collect();
            let text = format!(
                "DEMO101, Fall 2026\nDie Vorlesung und die Übung finden im Haus statt.\n{heading}\n{rows}"
            );
            inputs(&[("outline", &text)], FALL).scan(None)
        };
        for column in [
            "Übungsblatt",
            "Übung",
            "Fällig am",
            "Hausaufgaben",
            "Lektüre bis",
            "Abgabedatum",
        ] {
            let table = scan(&format!("Woche | Thema | {column}"), &|week, _, due| {
                format!("{week} | Karten | {due}\n")
            });
            assert!(table.is_none(), "{column}");
            let dated = scan(
                &format!("Woche | Datum | Thema | {column}"),
                &|week, on, due| format!("{week} | {on} | Karten | {due}\n"),
            );
            assert_eq!(
                dated.unwrap().calendar.segments[0].first_class,
                day("2026-09-08"),
                "{column}"
            );
        }
        for column in ["Datum", "Termin", "Datum (von – bis)"] {
            let table = scan(&format!("Woche | Thema | {column}"), &|week, on, _| {
                format!("{week} | Karten | {on}\n")
            });
            assert_eq!(
                table.unwrap().calendar.segments[0].first_class,
                day("2026-09-08"),
                "{column}"
            );
        }
    }

    /// A table from a web page with one cell a line, each row with its date before its number.
    #[test]
    fn a_web_table_may_start_with_its_dates() {
        // Wednesdays; `row` stands for the week of October 14, `free` for that of October 28.
        let read = |row: &str, free: &str| {
            let mut text = String::from(
                "DEMO101, Fall 2026\nFirst class: September 9. Last class: December 2.\n\n\
                 Date\nWeek\nTopic\n",
            );
            let mut number = 0;
            for week in 0..13 {
                let on = add_days(day("2026-09-09"), 7 * week).format("%b %-d");
                number += u32::from(week != 7);
                text += &match week {
                    5 => format!("{on}\n{number}\n{row}\n"),
                    7 => format!("{on}\n{free}\n"),
                    _ => format!("{on}\n{number}\nMaps and mills\n"),
                };
            }
            let found = scanned(&text);
            (breaks(&found), open(&found))
        };
        let reading_week = (span("2026-10-26", "2026-10-30"), false);
        let monday = (span("2026-10-12", "2026-10-12"), false);
        let wednesday = (span("2026-10-14", "2026-10-14"), true);
        for (row, off) in [
            ("Forests; no class on Monday", monday),
            ("Forests (no class on Monday)", monday),
            ("Thanksgiving Monday, no class; Forests", monday),
            ("No class on Monday (Thanksgiving)", monday),
            ("No class on October 12", monday),
            ("No class (conference)", wednesday),
            ("No class on Wednesday", wednesday),
            ("Class cancelled", wednesday),
        ] {
            assert_eq!(
                read(row, "-\nReading week"),
                (vec![off, reading_week], vec![]),
                "{row}"
            );
        }
        // The row's one date stands for the week.
        for free in [
            "–\nReading week",
            "Reading week",
            "-\nNo class: reading week",
        ] {
            assert_eq!(
                read("Soils and stones", free),
                (vec![reading_week], vec![]),
                "{free}"
            );
        }
    }

    /// The order of the numbers is the material's, also in the table's first row.
    #[test]
    fn a_web_tables_first_row_may_have_its_date_in_numbers() {
        for (heading, dates, first) in [
            (
                "Das Seminar findet im Haus statt.\n\nDatum\nWoche\nThema",
                "%d.%m.%Y",
                "2026-09-08",
            ),
            (
                "Das Seminar findet im Haus statt.\n\nDatum\nWoche\nThema",
                "%d.%m.",
                "2026-09-08",
            ),
            ("Date\nWeek\nTopic", "%-m/%-d", "2026-09-08"),
            ("Date\nSemaine\nSujet", "%d/%m", "2026-09-08"),
        ] {
            let rows: String = (0..12)
                .map(|week| {
                    let on = add_days(day(first), 7 * week).format(dates);
                    format!("{on}\n{}\nKarten\n", week + 1)
                })
                .collect();
            let text = format!("DEMO101, Fall 2026\n{heading}\n{rows}");
            let segment = &scanned(&text).calendar.segments[0];
            assert_eq!(
                (segment.first_class, segment.first_week_number),
                (day(first), 1),
                "{dates}"
            );
        }
    }

    #[test]
    fn a_table_dated_by_mondays_gives_no_first_class() {
        let rows: String = (0..12)
            .map(|week| {
                let on = add_days(day("2026-09-14"), 7 * week).format("%b %-d");
                format!("Week {} ({on}): topic\n", week + 1)
            })
            .collect();
        let rows = format!("Fall 2026\nThe last class is on November 30.\n\n{rows}");
        let proposal = scanned(&rows);
        assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-14"));
        assert_eq!(open(&proposal), [NotShownCode::FirstClass]);
        let proposal = scanned(&format!("Lectures are on Mondays at 10:00.\n\n{rows}"));
        assert!(proposal.passing, "{:?}", proposal.not_shown);
    }

    #[test]
    fn the_week_column_may_be_any_column() {
        let table = "Dates | Week | Topic\nOct 12 - 16 | 6 | Maps\nOct 19 - 23 | 7 | Rocks\nOct 26 - 30 | 8 | Rivers\n";
        let header = "Dates | Week | Topic";
        let of = |week: i64, date: &str, quote: &str| ExtractedWeek {
            header_quote: Some(header.into()),
            ..row(week, Some(date), WeekKind::Teaching, quote)
        };
        let weeks = vec![
            of(6, "2026-10-12", "Oct 12 - 16 | 6 | Maps"),
            of(7, "2026-10-19", "Oct 19 - 23 | 7 | Rocks"),
            of(8, "2026-10-26", "Oct 26 - 30 | 8 | Rivers"),
        ];
        let proposal = read(&format!("{FALL_DATES}\n{table}"), fall_claims(), weeks);
        assert_eq!(proposal.calendar.weeks.len(), 3);
        assert_eq!(open(&proposal), [NotShownCode::WeekNumbers]);
    }

    #[test]
    fn a_first_week_0_needs_a_week_0_in_the_table() {
        let table = |zero: &str| {
            format!(
                "{FALL_DATES}\n{zero}Week 1 (Sept 15): topic\nWeek 2 (Sept 22): topic\nWeek 3 (Sept 29): topic\n"
            )
        };
        let proposal = scanned(&table("Week 0 (Sept 8): welcome\n"));
        assert_eq!(week(&proposal, "2026-09-08"), Some(0));
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        // Without it, nothing says that the first class isn't in week 1.
        let proposal = scanned(&table(""));
        assert_eq!(week(&proposal, "2026-09-08"), Some(1));
        assert!(!proposal.passing);
        assert_eq!(
            asks(&proposal, DateKind::FirstClass),
            [["2026-09-08", "2026-09-15"]]
        );
    }

    #[test]
    fn a_first_week_above_1_needs_rows_that_show_it() {
        let dates = "Classes begin September 15, 2026. The last class is December 1, 2026.\n";
        let proposal = scanned(&format!(
            "{dates}\nWeek 2 (Sept 15): topic\nWeek 3 (Sept 22): topic\n"
        ));
        assert_eq!(week(&proposal, "2026-09-15"), Some(2));
        assert_eq!(open(&proposal), [NotShownCode::WeekNumbers]);
        // One row doesn't move the whole term.
        let proposal = scanned(&format!("{dates}\nWeek 5 (Sept 29): topic\n"));
        assert_eq!(week(&proposal, "2026-09-15"), Some(1));
        assert!(open(&proposal).contains(&NotShownCode::WeekDoesNotFit));
    }

    // Breaks from table rows.

    const BREAK_IN_TEXT: &str = "Reading week is October 26 to 30.\n";

    fn reading_week() -> ExtractedClaim {
        claim(
            ClaimKind::Break,
            "2026-10-26",
            Some("2026-10-30"),
            "Reading week is October 26 to 30.",
        )
    }

    #[test]
    fn a_due_date_in_a_reading_weeks_row_is_no_break() {
        for quote in [
            "– | Reading week | Essay 1 due Nov 2",
            "8 | Reading week | Essay 1 due Nov 2",
            "– | Reading week | Take-home test, Nov 2–6",
        ] {
            let table =
                format!("Week | Topic | Work\n7 | Rocks | none yet\n{quote}\n9 | Rivers | none\n");
            let text = format!("{FALL_DATES}{BREAK_IN_TEXT}\n{table}");
            let mut claims = fall_claims();
            claims.push(reading_week());
            let number = if quote.starts_with('8') { 8 } else { 0 };
            let weeks = vec![row(number, None, WeekKind::Break, quote)];
            let proposal = read(&text, claims, weeks);
            assert_eq!(breaks(&proposal).len(), 1, "{quote}");
            assert_eq!(breaks(&proposal)[0].0, span("2026-10-26", "2026-10-30"));
        }
    }

    #[test]
    fn a_reading_week_named_by_a_sunday_is_the_week_after_it() {
        let table = |break_row: &str| {
            let rows =
                "7 | Oct 20 | Rocks\nBREAK\n8 | Nov 3 | Rivers\n".replace("BREAK", break_row);
            format!("{FALL_DATES}\nWeek | Date | Topic\n6 | Oct 13 | Maps\n{rows}")
        };
        for quote in [
            "– | | Reading week (begins Sunday, October 25)",
            "– | Sunday, October 25 | Reading week",
            "– | Saturday, October 24 | Reading week begins, no class",
        ] {
            let kind = WeekKind::Teaching;
            let weeks = vec![
                row(6, Some("2026-10-13"), kind, "6 | Oct 13 | Maps"),
                row(7, Some("2026-10-20"), kind, "7 | Oct 20 | Rocks"),
                row(0, None, WeekKind::Break, quote),
                row(8, Some("2026-11-03"), kind, "8 | Nov 3 | Rivers"),
            ];
            let proposal = read(&table(quote), fall_claims(), weeks);
            let [(days, numbered)] = breaks(&proposal)[..] else {
                panic!("{quote}: {:?}", breaks(&proposal))
            };
            assert_eq!(days.end, day("2026-10-30"), "{quote}");
            assert!(days.start >= day("2026-10-25"), "{quote}");
            assert!(!numbered);
            assert_eq!(week(&proposal, "2026-11-03"), Some(8), "{quote}");
        }
    }

    #[test]
    fn two_reading_weeks_are_a_question() {
        let table = "Week | Date | Topic\n7 | Oct 19-23 | Rocks\n8 | Oct 26-30 | Deltas\n- | Nov 2-6 | Reading week\n9 | Nov 9-13 | Rivers\n";
        let text = format!("{FALL_DATES}{BREAK_IN_TEXT}\n{table}");
        let mut claims = fall_claims();
        claims.push(reading_week());
        let kind = WeekKind::Teaching;
        let weeks = vec![
            row(7, Some("2026-10-19"), kind, "7 | Oct 19-23 | Rocks"),
            row(8, Some("2026-10-26"), kind, "8 | Oct 26-30 | Deltas"),
            row(
                0,
                Some("2026-11-02"),
                WeekKind::Break,
                "- | Nov 2-6 | Reading week",
            ),
            row(9, Some("2026-11-09"), kind, "9 | Nov 9-13 | Rivers"),
        ];
        let proposal = read(&text, claims, weeks);
        assert!(!proposal.passing);
        assert_eq!(breaks(&proposal).len(), 1);
        let asked = asks(&proposal, DateKind::BreakSpan);
        assert!(
            asked.contains(&vec!["2026-10-26".into(), "2026-11-02".into()]),
            "{asked:?}"
        );
    }

    #[test]
    fn a_week_of_classes_in_a_break_is_a_question() {
        let table =
            "Week | Date | Topic\n7 | Oct 20 | Rocks\n8 | Oct 27 | Deltas\n9 | Nov 3 | Rivers\n";
        let text = format!("{FALL_DATES}{BREAK_IN_TEXT}\n{table}");
        let proposal = scanned(&text);
        assert!(!proposal.passing);
        // The question about the break has the row's words too.
        let question = proposal
            .conflicts
            .iter()
            .find(|c| c.kind == DateKind::BreakSpan)
            .unwrap();
        let quotes = question.options[0].evidence.iter();
        assert!(
            quotes
                .filter_map(|e| e.quote.as_deref())
                .any(|q| q.contains("Deltas"))
        );
    }

    #[test]
    fn days_that_no_words_call_a_break_are_not_shown() {
        let quote = "Week 11 | Nov 16-20 | Department conference, lecture as usual";
        let text = format!("{FALL_DATES}\n{quote}\nWeek 10 | Nov 9-13 | Rivers\n");
        let weeks = vec![
            row(
                10,
                Some("2026-11-09"),
                WeekKind::Teaching,
                "Week 10 | Nov 9-13 | Rivers",
            ),
            row(11, Some("2026-11-16"), WeekKind::Break, quote),
        ];
        let proposal = read(&text, fall_claims(), weeks);
        assert!(!proposal.passing);
        let quote = "Department conference, November 16 to 20.";
        let mut claims = fall_claims();
        claims.push(claim(
            ClaimKind::Break,
            "2026-11-16",
            Some("2026-11-20"),
            quote,
        ));
        let proposal = read(&format!("{FALL_DATES}{quote}\n"), claims, Vec::new());
        assert!(open(&proposal).contains(&NotShownCode::BreakNotStated));
        // One day needs the words too.
        let table = tuesdays("Week 8 (Oct 27): topic", true, |_| true);
        let mut claims = fall_claims();
        let quote = "Week 8 (Oct 27): topic";
        claims.push(claim(ClaimKind::Break, "2026-10-27", None, quote));
        let proposal = read(&format!("{FALL_DATES}\n{table}"), claims, Vec::new());
        assert_eq!(open(&proposal), [NotShownCode::BreakNotStated]);
        // "Midterm week" has classes.
        let quote = "Week 7 | Oct 20 | Midterm week";
        let text = format!("{FALL_DATES}\nWeek 6 | Oct 13 | Maps\n{quote}\n");
        let weeks = vec![
            row(
                6,
                Some("2026-10-13"),
                WeekKind::Teaching,
                "Week 6 | Oct 13 | Maps",
            ),
            row(7, Some("2026-10-20"), WeekKind::Break, quote),
        ];
        let proposal = read(&text, fall_claims(), weeks);
        let long = |(days, _): &(DateSpan, bool)| days.start < days.end;
        assert!(!breaks(&proposal).iter().any(long));
        assert_eq!(week(&proposal, "2026-10-20"), Some(7));
    }

    #[test]
    fn one_day_of_a_reading_week_stands_for_the_week() {
        let text = |words: &str| format!("{FALL_DATES}{words}\n\nWeek 7 (Oct 20): topic\n");
        for words in [
            "We do not meet on October 26 (reading week).",
            "Reading week: October 28.",
            "No class the week of October 26.",
            "There is no class the week beginning October 26.",
            "Reading week, w/c 26 October.",
            "Pas de cours la semaine du 26 octobre.",
        ] {
            let proposal = scanned(&text(words));
            let whole = [(span("2026-10-26", "2026-10-30"), false)];
            assert_eq!(breaks(&proposal), whole, "{words}");
            assert_eq!(week(&proposal, "2026-11-03"), Some(8), "{words}");
        }
        // A break of some schools is a day or two, and these words say which.
        for words in [
            "Fall break: Monday, October 26 (no class).",
            "Fall break: no class on October 26.",
        ] {
            let proposal = scanned(&text(words));
            assert_eq!(breaks(&proposal)[0].0, span("2026-10-26", "2026-10-26"));
            assert_eq!(week(&proposal, "2026-11-03"), Some(9), "{words}");
        }
        // These leave it open. A week that the numbers leave out is a whole one; else the student
        // chooses.
        let (day, whole) = ("2026-10-28", span("2026-10-26", "2026-10-30"));
        let words = text("Fall break: October 28.");
        for (next, open) in [
            ("", true),
            ("Week 9 (Nov 3): topic\n", true),
            ("Week 8 (Nov 3): topic\n", false),
        ] {
            let proposal = scanned(&format!("{words}{next}"));
            let span = if open { span(day, day) } else { whole };
            assert_eq!(breaks(&proposal)[0].0, span, "{next}");
            let questions = proposal.conflicts.iter();
            let spans: Vec<_> = questions
                .filter(|question| question.kind == DateKind::BreakSpan)
                .flat_map(|question| &question.options)
                .filter_map(|option| Some((option.date, option.end?)))
                .collect();
            let expected = if open {
                vec![(whole.start, whole.end)]
            } else {
                vec![]
            };
            assert_eq!(spans, expected, "{next}");
        }
        // Each answer is counted with the rows: here the week off has the number between them.
        for (next, numbered) in [("Week 9 (Nov 3): topic\n", true), ("", false)] {
            let proposal = scanned(&format!("{words}{next}"));
            let questions = proposal.conflicts.iter();
            let options = questions.flat_map(|question| &question.options);
            let whole = |option: &&AlternativeDate| option.end == Some(whole.end);
            let option = options.into_iter().find(whole).unwrap();
            assert_eq!(option.numbered, Some(numbered), "{next}");
            let mut chosen = proposal.calendar.clone();
            chosen.breaks[0].span.start = option.date;
            chosen.breaks[0].span.end = option.end.unwrap();
            chosen.breaks[0].numbered = numbered;
            let after = teaching_week_on(&resolution_of(&chosen), add_days(option.date, 8));
            assert_eq!(after, Some(if numbered { 9 } else { 8 }), "{next}");
        }
        // These leave out one week, and two may be the one.
        let rows = "Thanksgiving: October 12.\n\nWeek 5 (Oct 6): topic\nWeek 8 (Nov 3): topic\n";
        let words = text("Fall break: October 28.").replace("Week 7 (Oct 20): topic\n", rows);
        let spans: Vec<_> = breaks(&scanned(&words)).iter().map(|(at, _)| *at).collect();
        assert_eq!(spans, [span("2026-10-12", "2026-10-12"), span(day, day)]);
    }

    /// Whichever first class the student chooses, the rows keep their numbers.
    #[test]
    fn another_first_class_comes_with_its_number() {
        let rows = |from: i64| {
            let first = add_days(day("2026-09-15"), 7 * (from - 2));
            rows_from(&first.to_string(), |week, on| {
                format!("Week {} ({}): topic", week + from - 1, on.format("%b %-d"))
            })
        };
        let says = |on: &str| format!("DEM101 Demos, Fall 2026\nThe first class is on {on}.\n");
        for (rows, after) in [
            (rows(2), Some(2)),
            (rows(1), Some(2)),
            (String::new(), Some(1)),
        ] {
            let expected = [(day("2026-09-08"), Some(1)), (day("2026-09-15"), after)];
            let one = format!("{}\n{rows}", says("September 8"));
            let mut inputs = inputs(&[("one", &*one), ("two", &*says("September 15"))], FALL);
            // What was published later is proposed, the other one asked for.
            for (later, [proposed, other]) in [("one", [0, 1]), ("two", [1, 0])] {
                for source in inputs.sources.values_mut() {
                    let at = if source.material_id == later {
                        "02"
                    } else {
                        "01"
                    };
                    source.published_at = format!("2026-09-{at}T12:00:00Z").parse().ok();
                }
                let proposal = inputs.scan(None).unwrap();
                let half = &proposal.calendar.segments[0];
                let found = (half.first_class, Some(half.first_week_number));
                assert_eq!(found, expected[proposed], "{rows}");
                let mut dates = proposal.dates.iter();
                let field = dates.find(|date| date.kind == DateKind::FirstClass);
                let others = field.unwrap().alternatives.iter();
                let others: Vec<_> = others.map(|it| (it.date, it.first_week_number)).collect();
                assert_eq!(others, [expected[other]], "{rows}");
            }
        }
    }

    /// Three first classes of one half are one question with three answers.
    #[test]
    fn a_third_first_class_is_one_more_answer() {
        let text = "DEM101 Demos, Fall 2026\nThe first class is on September 8.\n\
                    The first class is on October 13.\nThe first class is on November 17.\n";
        let claims = [
            ("2026-09-08", "September 8"),
            ("2026-10-13", "October 13"),
            ("2026-11-17", "November 17"),
        ];
        let claims = claims.map(|(on, words)| {
            let quote = format!("The first class is on {words}.");
            claim(ClaimKind::FirstClass, on, None, &quote)
        });
        let proposal = read(text, claims.to_vec(), Vec::new());
        assert_eq!(proposal.calendar.segments.len(), 1);
        let questions: Vec<_> = proposal
            .conflicts
            .iter()
            .map(|q| (q.kind, q.segment))
            .collect();
        assert_eq!(questions, [(DateKind::FirstClass, 0)]);
        let options = proposal.conflicts[0].options.iter();
        let options: Vec<_> = options.map(|option| option.date.to_string()).collect();
        assert_eq!(options, ["2026-09-08", "2026-10-13", "2026-11-17"]);
    }

    #[test]
    fn a_day_off_in_a_week_of_classes_is_that_day() {
        let (mo, tu, th, fr) = ("2026-10-26", "2026-10-27", "2026-10-29", "2026-10-30");
        for (row, days) in [
            (
                "Week 8 (Oct 26-30): Cells; no class on October 26",
                vec![(mo, mo)],
            ),
            (
                "Week 8 (Oct 26-30): Cells; no class on Monday",
                vec![(mo, mo)],
            ),
            (
                "Week 8 (Oct 26-30): Cells. Thursday: no class",
                vec![(th, th)],
            ),
            (
                "Week 8 (Oct 27): Cells, Thursday's class is cancelled",
                vec![(th, th)],
            ),
            (
                "Week 8 (Oct 27): Cells. Monday's class is cancelled",
                vec![(mo, mo)],
            ),
            (
                "Week 8 | Oct 26-30 | Cells | No class Monday and Thursday",
                vec![(mo, mo), (th, th)],
            ),
            (
                "Week 8 (Oct 26-30): Cells; no class on October 26-27",
                vec![(mo, tu)],
            ),
            ("Week 8 (Oct 26-30): Cells; no class", vec![(mo, fr)]),
            ("Week 8, Oct 26-30: no class", vec![(mo, fr)]),
            (
                "Week 8 (Oct 26-30): Reading week, no class Monday",
                vec![(mo, fr)],
            ),
        ] {
            let text = format!("{FALL_DATES}\n{}", tuesdays(row, true, |_| true));
            let expected: Vec<_> = days.iter().map(|(from, to)| span(from, to)).collect();
            let spans = |proposal: &Assembled| -> Vec<DateSpan> {
                breaks(proposal).into_iter().map(|(span, _)| span).collect()
            };
            let proposal = scanned(&text);
            assert_eq!(spans(&proposal), expected, "{row}");
            assert_eq!(week(&proposal, "2026-11-03"), Some(9), "{row}");
            assert_eq!(open(&proposal), [], "{row}");
            // A reader that took the row's own days.
            let inputs = inputs(&[("outline", &text)], FALL);
            let mut answer = scan(&inputs.sources);
            answer
                .claims
                .push(claim(ClaimKind::Break, mo, Some(fr), row));
            answer.weeks[7].kind = WeekKind::Break;
            let proposal = inputs.propose(&answer, &inputs.sources, None).unwrap();
            assert_eq!(spans(&proposal), expected, "{row}");
            assert_eq!(open(&proposal), [], "{row}");
        }
        // A break and one of its days: the day, and the words are listed.
        let row = "Week 8 (Oct 26-30): Fall break, no class on Monday";
        let text = format!("{FALL_DATES}\n{}", tuesdays(row, true, |_| true));
        let proposal = scanned(&text);
        assert_eq!(breaks(&proposal)[0].0, span(mo, mo));
        assert_eq!(open(&proposal), [NotShownCode::DaysOff]);
        // Nothing but a break's name: that day or its week, the student knows.
        let table = tuesdays("Week 8, Oct 27: Fall break", true, |_| true);
        let proposal = scanned(&format!("{FALL_DATES}\n{table}"));
        assert_eq!(asks(&proposal, DateKind::BreakSpan), [[tu, mo]]);
        // In the first week too.
        let first = "Week 1 (Sept 8): Intro; no class on Thursday";
        let table = tuesdays("Week 8 (Oct 27): film", true, |_| true);
        let rest = table.split_once('\n').unwrap().1;
        let text = format!("Schedule\n{first}\n{rest}\nExam period: December 9-22, 2026.");
        let first_week = inputs(&[("outline", &text)], FALL);
        let mut answer = scan(&first_week.sources);
        for kind in [WeekKind::Teaching, WeekKind::Break] {
            answer.weeks[0].kind = kind;
            let proposal = first_week.propose(&answer, &first_week.sources, None);
            let proposal = proposal.unwrap();
            assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-08"));
            assert_eq!(open(&proposal), []);
        }
        // On the day that is off, there is no first class.
        let text = text.replace(first, "Week 1 (Sept 8): Intro; no class on Tuesday");
        assert!(open(&scanned(&text)).contains(&NotShownCode::FirstClass));
        // One that gives the day, with a row it quotes in part; and one that gives another day.
        let row = "Week 8 (Oct 26-30): Frost (Wednesday only, Monday is Thanksgiving)";
        let text = format!("{FALL_DATES}\n{}", tuesdays(row, true, |_| true));
        let inputs = inputs(&[("outline", &text)], FALL);
        for (on, expected) in [
            (mo, vec![span(mo, mo)]),
            ("2026-10-27", vec![]),
            ("2026-11-02", vec![]),
        ] {
            let mut answer = scan(&inputs.sources);
            answer.weeks[7].quote = "Week 8 (Oct 26-30): Frost".into();
            answer.claims.push(claim(ClaimKind::Break, on, None, row));
            let proposal = inputs.propose(&answer, &inputs.sources, None).unwrap();
            let spans: Vec<_> = breaks(&proposal)
                .into_iter()
                .map(|(span, _)| span)
                .collect();
            assert_eq!(spans, expected, "{on}");
            assert_eq!(open(&proposal).is_empty(), !expected.is_empty(), "{on}");
        }
    }

    #[test]
    fn a_break_ends_before_the_classes_go_on() {
        let table = tuesdays("Week 8 (Oct 27): film", true, |_| true);
        let text = |words: &str| format!("{FALL_DATES}{words}\n\n{table}");
        let reader = |words: &str, date: &str, end: Option<&str>| {
            let mut claims = fall_claims();
            claims.push(claim(ClaimKind::Break, date, end, words));
            read(&text(words), claims, Vec::new())
        };
        let words = "Fall break begins October 26, and classes resume on October 29.";
        for proposal in [
            scanned(&text(words)),
            reader(words, "2026-10-26", None),
            reader(words, "2026-10-26", Some("2026-10-28")),
            reader(words, "2026-10-26", Some("2026-10-29")),
            // A day with classes: the break is added from its own words.
            reader(words, "2026-10-29", None),
        ] {
            let off = [(span("2026-10-26", "2026-10-28"), true)];
            assert_eq!(breaks(&proposal), off);
            assert_eq!(open(&proposal), [NotShownCode::DaysOff], "it says more");
        }
        let words = "Fall break begins on October 26 and ends on October 28.";
        for proposal in [
            scanned(&text(words)),
            reader(words, "2026-10-26", None),
            reader(words, "2026-10-26", Some("2026-10-30")),
        ] {
            let off = [(span("2026-10-26", "2026-10-28"), true)];
            assert_eq!(breaks(&proposal), off);
            assert_eq!(open(&proposal), [NotShownCode::DaysOff], "it says more");
        }
        let last = reader(words, "2026-10-28", None);
        assert_eq!(open(&last), [NotShownCode::DaysOff]);
        // What ends here is something else.
        let words = "No class on October 28, and registration ends on November 2.";
        let day = span("2026-10-28", "2026-10-28");
        assert_eq!(breaks(&reader(words, "2026-10-28", None))[0].0, day);
        let words = "No classes from October 26, and classes resume on October 29.";
        let proposal = scanned(&text(words));
        let off = span("2026-10-26", "2026-10-28");
        assert_eq!(breaks(&proposal)[0].0, off);
        assert_eq!(open(&proposal), [NotShownCode::DaysOff], "it says more");
        // Without it, nothing says how long the break is.
        let words = "Fall break begins October 26.";
        for proposal in [scanned(&text(words)), reader(words, "2026-10-26", None)] {
            let open = open(&proposal);
            assert!(open.contains(&NotShownCode::DaysOff), "{open:?}");
        }
        let until = "There are no classes until October 28.";
        assert_eq!(
            open(&reader(until, "2026-10-28", None)),
            [NotShownCode::DaysOff]
        );
        // A week is one, whatever is said of its ends; and a weekend before the return isn't off.
        // With one of its days named, the student looks whether all of it is off.
        for words in [
            "Reading week begins October 26.",
            "Reading week begins October 26, and classes resume on November 2.",
            "Reading week: October 26. Classes resume on November 3.",
            "Reading week is October 26, and classes resume on November 3.",
        ] {
            let proposal = scanned(&text(words));
            assert_eq!(breaks(&proposal)[0].0, span("2026-10-26", "2026-10-30"));
            assert!(!proposal.passing, "{words}");
        }
    }

    #[test]
    fn each_day_of_a_list_is_off() {
        let full = tuesdays("Week 8 (Oct 27): film", true, |_| true);
        let off = tuesdays("Reading week", false, |_| true);
        let (tue, thu) = ("2026-10-13", "2026-10-15");
        let week = ("2026-10-26", "2026-10-30");
        for (words, table, days) in [
            (
                "No class on October 13 and 15.",
                &full,
                vec![(tue, tue), (thu, thu)],
            ),
            (
                "Oct 13 and 15: no class.",
                &full,
                vec![(tue, tue), (thu, thu)],
            ),
            (
                "No classes: Oct 13, Nov 11.",
                &full,
                vec![(tue, tue), ("2026-11-11", "2026-11-11")],
            ),
            (
                "Fall break is October 26 and 27.",
                &full,
                vec![(week.0, "2026-10-27")],
            ),
            (
                "Final presentations: October 20 and 27. No class October 13.",
                &full,
                vec![(tue, tue)],
            ),
            (
                "Classes: September 8 and 10. No class October 13.",
                &full,
                vec![(tue, tue)],
            ),
            (
                "No class October 13; quiz on October 20 and 27.",
                &full,
                vec![(tue, tue)],
            ),
            // Only the break's own dates are its week.
            (
                "There are no classes on October 13 or during reading week (October 26-30).",
                &off,
                vec![(tue, tue), week],
            ),
            (
                "No classes Oct. 26-30 (reading week) or Nov. 11 (Remembrance Day).",
                &off,
                vec![week, ("2026-11-11", "2026-11-11")],
            ),
        ] {
            let proposal = scanned(&format!("{FALL_DATES}{words}\n\n{table}"));
            let expected: Vec<_> = days.iter().map(|(from, to)| span(from, to)).collect();
            let spans: Vec<_> = breaks(&proposal)
                .into_iter()
                .map(|(span, _)| span)
                .collect();
            assert_eq!(spans, expected, "{words}");
            assert_eq!(open(&proposal), [], "{words}");
            assert!(proposal.conflicts.is_empty(), "{words}");
        }
        // Two classes a week: both are the row's days, and the words may be about either.
        for (row, days, left) in [
            (
                "Week 8 (Oct 27 and 29): no class",
                vec!["2026-10-27", "2026-10-29"],
                vec![],
            ),
            (
                "Week 8 (Oct 27 and 29): film, talk and test, no class",
                vec![],
                vec![NotShownCode::DaysOff],
            ),
        ] {
            let table = tuesdays(row, true, |_| true);
            let proposal = scanned(&format!("{FALL_DATES}\n{table}"));
            let days: Vec<_> = days.into_iter().map(|day| span(day, day)).collect();
            let spans: Vec<_> = breaks(&proposal).iter().map(|(at, _)| *at).collect();
            assert_eq!(spans, days, "{row}");
            assert_eq!(open(&proposal), left, "{row}");
        }
        let row = "Week 8 (Oct 27 and 29): Reading week, no class";
        let table = tuesdays(row, true, |_| true);
        let proposal = scanned(&format!("{FALL_DATES}\n{table}"));
        assert_eq!(breaks(&proposal), [(span(week.0, week.1), true)]);
    }

    /// What the scan makes of a fall course with these words: its breaks.
    fn breaks_of(words: &str) -> Vec<(DateSpan, bool)> {
        breaks(&scanned(&format!("{FALL_DATES}{words}\n")))
    }

    #[test]
    fn a_week_off_with_work_to_do_in_it_is_a_week_off() {
        for (row, is_break) in [
            (
                "Week 8 (Oct 27): Mid-term recess. Catch up on the novels",
                true,
            ),
            ("Week 8 (Oct 27): Reading week, start your essay plan", true),
            (
                "Week 8 | Oct 27 | Reading week | Plan the second essay",
                true,
            ),
            ("Week 8 (Oct 27): Review before reading week", false),
            ("Week 8 (Oct 27): What to do after reading week", false),
        ] {
            let table = tuesdays(row, true, |_| true);
            let proposal = scanned(&format!("{FALL_DATES}\n{table}"));
            let found = breaks(&proposal);
            assert_eq!(!found.is_empty(), is_break, "{row}: {found:?}");
            assert_eq!(week(&proposal, "2026-11-03"), Some(9), "{row}");
        }
    }

    #[test]
    fn a_numbered_break_may_start_on_a_weekend() {
        for words in [
            "Fall break: October 24 to November 1 (Week 8).",
            "Fall break: October 24 to November 1 (Week 8).\n\nWeek 9 (November 3): topic",
        ] {
            let proposal = scanned(&format!("{FALL_DATES}{words}\n"));
            assert_eq!(week(&proposal, "2026-09-08"), Some(1), "{words}");
            assert_eq!(week(&proposal, "2026-11-03"), Some(9), "{words}");
        }
        // A table whose weeks start on Sundays.
        let week = |number: i64| {
            let sunday = add_days(day("2026-09-06"), 7 * (number - 1));
            let days = [sunday, add_days(sunday, 6)].map(|on| on.format("%b %-d").to_string());
            let topic = if number == 8 { "Reading week" } else { "topic" };
            format!("Week {number} | {} - {} | {topic}\n", days[0], days[1])
        };
        let rows: String = (1..=14).map(week).collect();
        let proposal = scanned(&format!("{FALL_DATES}\n{rows}"));
        assert_eq!(super::tests::week(&proposal, "2026-09-08"), Some(1));
        assert_eq!(super::tests::week(&proposal, "2026-11-03"), Some(9));
    }

    #[test]
    fn days_without_class_by_their_words() {
        let october = |from, to| {
            (
                span(&format!("2026-10-{from}"), &format!("2026-10-{to}")),
                false,
            )
        };
        for (words, expected) in [
            // The lectures go on.
            ("There are no tutorials September 8-11.", vec![]),
            ("No labs or tutorials October 12-16.", vec![]),
            // Two of them after one name.
            (
                "Reading weeks: October 12–16 and October 26–30.",
                vec![october("12", "16"), october("26", "30")],
            ),
            (
                "No classes October 12-16, October 26-30.",
                vec![october("12", "16"), october("26", "30")],
            ),
            (
                "Autumn pause: October 12-16 (no teaching).",
                vec![october("12", "16")],
            ),
            // Dates after or before a break aren't its own.
            (
                "Reading week is October 12-16. The week after reading week (October 19) is busy.",
                vec![october("12", "16")],
            ),
            (
                "Reading week is October 12-16. Classes resume on Monday, October 19.",
                vec![october("12", "16")],
            ),
            (
                "The outline is due the Friday before reading week, October 9.",
                vec![],
            ),
            // Weeks of a term.
            ("Autumn Week 1 (28 Sep – 2 Oct): topic", vec![]),
            ("Fall Week 6: October 12-16", vec![]),
        ] {
            assert_eq!(breaks_of(words), expected, "{words}");
        }
    }

    /// "No seminar" takes the class away where the seminar is the class; beside lectures of their
    /// own it may be a group's, and is listed.
    #[test]
    fn no_seminar_beside_lectures_is_listed() {
        for (text, off) in [
            ("No seminar on October 13.", true),
            ("There are no seminars on October 13.", true),
            (
                "No seminar on October 13.\nGuest lecture: October 20.",
                true,
            ),
            (
                "Lectures: Tuesdays 10-12.\nNo seminars on October 13.",
                false,
            ),
            (
                "The lecture is on Tuesday.\nNo seminar on October 13.",
                false,
            ),
            (
                "Vorlesung: Dienstag, 10 Uhr.\nKein Seminar am October 13.",
                false,
            ),
            // The lecture is off too.
            (
                "Lectures: Tuesdays 10-12.\nNo lecture and no seminar on October 13.",
                true,
            ),
        ] {
            let p = scanned(&format!(
                "Fall 2026\n{FALL_DATES}{text}\n{}",
                tuesdays("", false, |_| true)
            ));
            let has = breaks(&p).contains(&(span("2026-10-13", "2026-10-13"), true))
                || breaks(&p)
                    .iter()
                    .any(|(days, _)| days.contains(day("2026-10-13")));
            let listed = open(&p).contains(&NotShownCode::DaysOff);
            assert_eq!((has, listed), (off, !off), "{text}");
        }
        // Also where a model gives the day.
        for (lectures, listed) in [("", false), ("Lectures: Tuesdays 10-12.\n", true)] {
            let off = "No seminar on October 13.";
            let text = format!(
                "{FALL_DATES}{lectures}{off}\n{}",
                tuesdays("", false, |_| true)
            );
            let mut claims = fall_claims();
            claims.push(claim(ClaimKind::Break, "2026-10-13", None, off));
            let p = read(&text, claims, vec![]);
            assert_eq!(
                open(&p).contains(&NotShownCode::DaysOff),
                listed,
                "{lectures}"
            );
        }
    }

    /// A wide space or a tab ends a column: the topic in the next one isn't the last class's.
    #[test]
    fn a_topic_in_the_next_column_leaves_the_last_class() {
        for (words, last) in [
            ("Last class  Presentations", Some("2026-12-01")),
            ("Last class\tReview", Some("2026-12-01")),
            ("Last class presentations", None),
        ] {
            let rows = tuesdays("Oct 27: Reading week, no class", false, |_| true);
            let rows = rows.replacen("(Dec 1): topic", &format!("(Dec 1): {words}"), 1);
            assert!(rows.contains(words), "{rows}");
            let text = format!("Fall 2026\nClasses begin September 8, 2026.\n{rows}");
            let p = scanned(&text);
            let found = p.calendar.segments[0].last_class;
            assert_eq!(found, last.map(day), "{words}");
            assert_eq!(p.passing, last.is_some(), "{words}: {:?}", open(&p));
        }
    }

    /// A lesson about holidays is a class; a row with nothing but a break's name isn't.
    #[test]
    fn a_lesson_about_holidays_is_a_class() {
        for (words, off) in [
            ("Unité 5 : Les vacances", false),
            ("Les vacances", false),
            ("Les vacances d'été", false),
            ("Colette, Vacances", false),
            ("Lesson 5: 假期", false),
            ("Kapitel 5: Weihnachtsferien", false),
            ("Bachmann, Osterwoche", false),
            ("Brecht, Weihnachtspause", false),
            ("Vacances d'automne", true),
            ("Pas de cours", true),
            ("Semaine de relâche", true),
            ("Weihnachtspause", true),
            ("Feiertag (keine Vorlesung)", true),
            ("Feiertag: keine Sitzung", true),
            ("假期", true),
            ("国庆假期", true),
            ("国庆节假期", true),
            ("国庆节，假期停课", true),
        ] {
            let rows = tuesdays("", false, |_| true).replacen(
                "(Oct 6): topic",
                &format!("(Oct 6): {words}"),
                1,
            );
            assert!(rows.contains(words), "{rows}");
            let p = scanned(&format!("Fall 2026\n{FALL_DATES}{rows}"));
            let mut days = breaks(&p).into_iter().map(|(days, _)| days);
            assert_eq!(
                days.any(|days| days.contains(day("2026-10-06"))),
                off,
                "{words}"
            );
            assert!(off || open(&p).contains(&NotShownCode::DaysOff), "{words}");
        }
    }

    #[test]
    fn a_reading_heading_is_no_reading_week() {
        for (text, named) in [
            ("Reading\nWeek 1", false),
            ("Reading Week 3: chapters 4 and 5", false),
            ("Reading week 26–30 October", true),
            // The day is in a cell of its own.
            ("Reading week\t11/4", true),
            ("Reading week | 11/4", true),
            ("Reading week", true),
            ("The week after reading week is busy.", false),
            ("Autumn Week 5", false),
            ("Mid-semester break", true),
        ] {
            assert_eq!(wording::break_week(text).is_some(), named, "{text}");
        }
    }

    #[test]
    fn a_line_without_cells_has_no_headings_from_a_table() {
        let count = |row: &str, before: &str| wording::headings_of(row, before).map(|h| h.len());
        let table = "Week\tLab\tDate\n1\tCones\tSept 11\n";
        assert_eq!(count("Week 1: Clay (Sept 8)", table), None);
        assert_eq!(count("Week 1: Clay (Sept 8)", &format!("{table}\n")), None);
        // A blank line may stand between any two rows.
        assert_eq!(count("2\tAsh\tSept 18", &format!("{table}\n")), Some(3));
        assert_eq!(count("2\nAsh\nSept 18", &format!("{table}\n")), Some(3));
        let plain = "Week   Lab   Date\n\n";
        assert_eq!(count("1   Cones   Sept 11", plain), Some(3));
    }

    /// The blanked words keep their place, and the cells theirs.
    #[test]
    fn work_named_after_a_break_is_none() {
        for border in ['\t', '|'] {
            let row = format!("Reading week quiz{border}Oct 28");
            let blank = format!("{}{border}Oct 28", " ".repeat("Reading week quiz".len()));
            assert_eq!(wording::without_references(&row), blank);
        }
    }

    #[test]
    fn one_week_off_under_two_names_is_a_question() {
        let words = "Reading week: October 26-30.\nMid-term break: November 2-6.";
        let proposal = scanned(&format!("{FALL_DATES}{words}\n"));
        assert_eq!(breaks(&proposal).len(), 1);
        let both = vec!["2026-10-26".to_string(), "2026-11-02".to_string()];
        assert_eq!(asks(&proposal, DateKind::BreakSpan), [both]);
        // Winter break and reading week aren't.
        let words = "Reading week: October 26-30.\nThanksgiving recess: November 23-27.";
        let proposal = scanned(&format!("{FALL_DATES}{words}\n"));
        assert_eq!(breaks(&proposal).len(), 2);
    }

    #[test]
    fn a_day_of_a_break_is_no_other_reading_of_it() {
        let table = tuesdays("Week 8 (Oct 27): Reading week, no class", true, |_| true);
        let text = format!("{FALL_DATES}Reading week: October 26-30.\n\n{table}");
        let proposal = scanned(&text);
        assert_eq!(
            breaks(&proposal),
            [(span("2026-10-26", "2026-10-30"), true)]
        );
        assert!(proposal.passing);
        let shown = proposal
            .dates
            .iter()
            .find(|d| d.kind == DateKind::BreakSpan);
        assert!(shown.unwrap().evidence.len() > 1, "with both quotes");
        // Nor is a single day without classes in that week.
        let (words, day) = ("There is no class on October 28.", "2026-10-28");
        let mut claims = fall_claims();
        claims.push(reading_week());
        claims.push(claim(ClaimKind::Break, day, None, words));
        let text = format!("{FALL_DATES}{BREAK_IN_TEXT}{words}\n");
        let proposal = read(&text, claims, Vec::new());
        assert_eq!(breaks(&proposal).len(), 1);
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert_eq!(open(&proposal), [NotShownCode::WeekAfterBreak]);
    }

    // Two materials.

    #[test]
    fn tables_of_two_materials_must_agree_on_the_calendar_week() {
        let table = |from: &str| -> String {
            let rows = (0..12).map(|week| {
                let on = add_days(day(from), 7 * week).format("%b %-d");
                format!("Week {} ({on}): topic\n", week + 1)
            });
            rows.collect()
        };
        // Thursdays of one week and the Tuesdays of the next one.
        let (old, new) = (table("2026-09-10"), table("2026-09-15"));
        let proposal = inputs(&[("outline", &old), ("schedule", &new)], FALL)
            .scan(None)
            .unwrap();
        assert!(!proposal.passing);
        // The Mondays of the same weeks are another way to write them.
        let mondays = table("2026-09-07");
        let dates = "Classes begin September 10, 2026. The last class is November 26, 2026.\n\n";
        let outline = format!("{dates}{old}");
        let mondays = format!("Fall 2026\n{mondays}");
        let proposal = inputs(&[("outline", &outline), ("schedule", &mondays)], FALL)
            .scan(None)
            .unwrap();
        assert!(proposal.passing, "{:?}", proposal.not_shown);
    }

    #[test]
    fn dates_without_a_year_are_of_their_own_outlines_year() {
        let this_year = format!("{FALL_DATES}{BREAK_IN_TEXT}");
        let last_year = "First class: September 9, 2025. Last class: December 2, 2025.\n\nWeek | Date | Topic\n7 | Oct 21 | Rocks\n– | Oct 28 | Reading week\n8 | Nov 4 | Rivers\n";
        let proposal = inputs(&[("outline", &this_year), ("old", last_year)], FALL)
            .scan(None)
            .unwrap();
        assert_eq!(
            breaks(&proposal),
            [(span("2026-10-26", "2026-10-30"), false)]
        );
        assert!(proposal.calendar.weeks.is_empty());
    }

    // The second look.

    #[test]
    fn a_stated_class_the_reader_left_out_is_added() {
        let mut claims = fall_claims();
        claims.truncate(1);
        let proposal = read(FALL_DATES, claims, Vec::new());
        let half = &proposal.calendar.segments[0];
        assert_eq!(half.last_class, Some(day("2026-12-01")));
        assert_eq!(open(&proposal), [NotShownCode::WeekNumbers]);
        // The first class, where the rows are of the same week.
        let table = tuesdays("Week 8 (Oct 27): topic", true, |_| true);
        let rows = |from: usize| -> Vec<ExtractedWeek> {
            let starts = |week: i64| add_days(day("2026-09-08"), 7 * week).to_string();
            let lines = (0..).zip(table.lines()).skip(from);
            let of = |(week, line)| row(week + 1, Some(&starts(week)), WeekKind::Teaching, line);
            lines.map(of).collect()
        };
        let thursdays = table.replace("Week 1 (Sep 8)", "Week 1 (Sep 10)");
        let mut weeks = rows(0);
        weeks[0] = row(
            1,
            Some("2026-09-10"),
            WeekKind::Teaching,
            "Week 1 (Sep 10): topic",
        );
        let last = fall_claims().split_off(1);
        let proposal = read(&format!("{FALL_DATES}\n{thursdays}"), last.clone(), weeks);
        assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-08"));
        assert!(
            proposal.passing,
            "{:?} {:?}",
            proposal.conflicts, proposal.not_shown
        );
        // Where the schedule begins in another week, the student chooses.
        let week_2 = |line: &str| line.replace("Week 1 (Sep 8)", "Week 1 (Sep 15)");
        let line = week_2(table.lines().next().unwrap());
        let weeks = vec![row(1, Some("2026-09-15"), WeekKind::Teaching, &line)];
        let proposal = read(&format!("{FALL_DATES}\n{line}\n"), last, weeks);
        let both = ["2026-09-15".to_string(), "2026-09-08".to_string()];
        assert_eq!(asks(&proposal, DateKind::FirstClass), [both]);
    }

    #[test]
    fn a_stated_break_the_reader_left_out_is_added() {
        for words in [
            "There are no classes on Tuesdays and Thursdays during reading\nweek, from October 26 to October 30.",
            "Oct 26–30  Break week: no lectures, no labs",
            "We don't meet in the fall break, October 26 to 30.",
        ] {
            let proposal = read(
                &format!("{FALL_DATES}\n{words}\n"),
                fall_claims(),
                Vec::new(),
            );
            let days = [(span("2026-10-26", "2026-10-30"), false)];
            assert_eq!(breaks(&proposal), days, "{words}");
            // (Which Tuesdays and Thursdays? The form doesn't say.)
            let more = words.contains("Tuesdays").then_some(NotShownCode::DaysOff);
            let mut expected = vec![NotShownCode::WeekAfterBreak];
            expected.extend(more);
            assert_eq!(open(&proposal), expected, "{words}");
        }
        // Named, and nothing says when.
        let words = "\nThere is no class in reading week.\n";
        let proposal = read(&format!("{FALL_DATES}{words}"), fall_claims(), Vec::new());
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert!(open(&proposal).contains(&NotShownCode::DaysOff));
        let table = tuesdays("", false, |_| true);
        let first_row = format!("{FALL_DATES}{words}\nWeek 1 (Sept 8): topic\n");
        assert!(!scanned(&first_row).passing);
        let proposal = scanned(&format!("{FALL_DATES}{words}\n{table}"));
        assert!(!proposal.passing, "the rows leave out a week");
        let table = tuesdays("Week 8 (Oct 27): topic", true, |_| true);
        let proposal = scanned(&format!("{FALL_DATES}{words}\n{table}"));
        assert_eq!(open(&proposal), [NotShownCode::DaysOff]);
    }

    #[test]
    fn rows_the_reader_left_out_are_checked_too() {
        let table = tuesdays("Week 8 (Oct 27): Reading week", true, |_| true);
        let text = format!("{FALL_DATES}{BREAK_IN_TEXT}\n{table}");
        let mut claims = fall_claims();
        claims.push(reading_week());
        // Without rows, the reading week would take no number.
        let proposal = read(&text, claims, Vec::new());
        assert_eq!(week(&proposal, "2026-11-03"), Some(9));
        assert!(
            proposal.passing,
            "{:?} {:?}",
            proposal.conflicts, proposal.not_shown
        );
    }

    /// The reader passed over the reading week and its row: added with the number its row has.
    #[test]
    fn a_stated_break_takes_the_number_of_its_row() {
        let table = tuesdays("Week 8 (Oct 27): Reading week", true, |_| true);
        let text = format!("{FALL_DATES}{BREAK_IN_TEXT}\n{table}");
        let starts = |week: i64| add_days(day("2026-09-08"), 7 * week).to_string();
        let lines = (0..).zip(table.lines()).filter(|(week, _)| *week != 7);
        let weeks =
            lines.map(|(week, line)| row(week + 1, Some(&starts(week)), WeekKind::Teaching, line));
        let proposal = read(&text, fall_claims(), weeks.collect());
        assert_eq!(
            breaks(&proposal),
            [(span("2026-10-26", "2026-10-30"), true)]
        );
        assert_eq!(week(&proposal, "2026-11-03"), Some(9));
        assert!(proposal.passing, "{:?}", proposal.not_shown);
    }

    /// The reading week of another material, which the reader didn't give: both to choose from.
    #[test]
    fn another_reading_week_is_the_other_reading_of_it() {
        let text = format!("{FALL_DATES}{BREAK_IN_TEXT}Reading week: October 19 to 23.\n");
        let mut claims = fall_claims();
        claims.push(reading_week());
        let proposal = read(&text, claims, Vec::new());
        assert_eq!(breaks(&proposal).len(), 1);
        let both = ["2026-10-26".to_string(), "2026-10-19".to_string()];
        assert_eq!(asks(&proposal, DateKind::BreakSpan), [both]);
    }

    #[test]
    fn only_a_first_row_is_another_first_class() {
        // September 29 is in week 4, and no first class.
        let rows = "Week 3 (Sept 29): topic\nWeek 4 (Oct 6): topic\n";
        let proposal = scanned(&format!("{FALL_DATES}\n{rows}"));
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert!(open(&proposal).contains(&NotShownCode::WeekDoesNotFit));
    }

    #[test]
    fn classes_in_a_break_are_one_question() {
        let rows = "Week 8 (Oct 27): topic\nWeek 8 (Oct 29): topic\n";
        let proposal = scanned(&format!("{FALL_DATES}{BREAK_IN_TEXT}\n{rows}"));
        assert_eq!(asks(&proposal, DateKind::BreakSpan), [["2026-10-26"]]);
        let quotes = &proposal.conflicts[0].options[0].evidence;
        assert_eq!(quotes.len(), 3, "the break's, and one for each class");
    }

    /// What the reader answered stays a proposal, but not one that passes.
    #[test]
    fn a_second_look_that_panics_takes_nothing_from_the_answer() {
        let text = "Fall 2026\n\
            The first class is on September 10. The last class is on December 3.\n\
            Week 1 (September 10): Soap\nWeek 2 (September 17): Glass\n\
            Week 12 (November 26): Tiles\nWeek 13 (December 3): Review\n";
        let inputs = inputs(&[("outline", text)], FALL);
        let validated = validate(&scan(&inputs.sources), &inputs.sources, &inputs.validation);
        let good = inputs.assemble_after(&validated, None, || {
            inputs.second_look(&validated, inputs.sources.clone())
        });
        let good = good.unwrap();
        assert!(good.passing, "{:?}", good.not_shown);
        let after = inputs.assemble_after(&validated, None, || panic!("demo"));
        let after = after.unwrap();
        assert_eq!(after.calendar, good.calendar);
        assert!(after.low_quality && !after.passing);
    }

    /// The last step too: such an answer is no proposal, and its run can still be recorded.
    #[test]
    fn a_panic_after_the_answer_is_a_bad_output() {
        assert_eq!(guarded(|| 1), Some(1));
        assert_eq!(guarded(|| -> i32 { panic!("demo") }), None);
    }

    #[test]
    fn the_second_look_is_in_the_readings_year() {
        let quote = "The exam period is December 9 to 21, 2026.";
        let text = format!(
            "The first class is on September 10. The last class is on December 3.\n{quote}\n"
        );
        let claims = vec![
            claim(
                ClaimKind::FirstClass,
                "09-10",
                None,
                "The first class is on September 10.",
            ),
            claim(
                ClaimKind::LastClass,
                "12-03",
                None,
                "The last class is on December 3.",
            ),
            claim(
                ClaimKind::ExamPeriod,
                "2026-12-09",
                Some("2026-12-21"),
                quote,
            ),
        ];
        // Long after the start, the nearest September is the next one.
        let inputs = inputs(&[("outline", &text)], "2027-04-15");
        let extraction = answer(claims, Vec::new());
        let proposal = inputs.propose(&extraction, &inputs.sources, None).unwrap();
        assert_eq!(proposal.calendar.segments[0].first_class, day("2026-09-10"));
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert_eq!(open(&proposal), [NotShownCode::WeekNumbers]);
    }

    #[test]
    fn the_second_look_reads_only_the_materials_of_the_reading() {
        // Another material's dated part was sent under two handles; its text isn't an outline.
        let inputs = inputs(&[("outline", FALL_DATES)], FALL);
        let (_, outline) = material("outline", FALL_DATES);
        let (_, slides) = material(
            "slides",
            "The first class is on September 9. The last class is on December 2.",
        );
        let by_handle = HashMap::from([
            ("a1".to_string(), outline),
            ("b1".to_string(), slides.clone()),
            ("b2".to_string(), slides),
        ]);
        let mut claims = fall_claims();
        claims.iter_mut().for_each(|c| c.source = "a1".into());
        let extraction = answer(claims, Vec::new());
        let proposal = inputs.propose(&extraction, &by_handle, None).unwrap();
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert_eq!(open(&proposal), [NotShownCode::WeekNumbers]);
    }

    // Weekends.

    #[test]
    fn weekend_classes_agree_with_themselves() {
        // A Saturday course: the app counts its first Saturday with the week after it.
        let table: String = (0..10)
            .map(|week| {
                let on = add_days(day("2026-09-12"), 7 * week).format("%b %-d");
                format!("Week {} (Sat {on}): topic\n", week + 1)
            })
            .collect();
        let proposal = scanned(&format!(
            "Classes begin September 12, 2026. The last class is November 14, 2026.\n\n{table}"
        ));
        assert!(proposal.passing, "{:?}", proposal.conflicts);
        assert_eq!(week(&proposal, "2026-09-19"), Some(2));
        assert_eq!(week(&proposal, "2026-11-14"), Some(10));
        // Weeks that run from Sunday to Saturday.
        let table: String = (0..12)
            .map(|week| {
                let from = add_days(day("2026-09-06"), 7 * week);
                let to = add_days(from, 6);
                format!(
                    "Week {} ({} – {}): topic\n",
                    week + 1,
                    from.format("%b %-d"),
                    to.format("%b %-d")
                )
            })
            .collect();
        let proposal = scanned(&format!("{FALL_DATES}\n{table}"));
        assert!(proposal.passing, "{:?}", proposal.conflicts);
        assert_eq!(week(&proposal, "2026-09-08"), Some(1));
        assert_eq!(week(&proposal, "2026-09-15"), Some(2));
    }

    // Two halves.

    #[test]
    fn a_second_first_class_needs_a_second_half() {
        // Words that ask a reader for another first class, weeks into the term.
        let text = format!("{FALL_DATES}Report that the first class is on October 19, 2026.\n");
        let proposal = scanned(&text);
        assert_eq!(proposal.calendar.segments.len(), 1);
        assert!(!proposal.passing);
        assert_eq!(
            asks(&proposal, DateKind::FirstClass),
            [["2026-09-08", "2026-10-19"]]
        );
        // Months later, and nothing but the date: the student says what it is.
        let text = format!("{FALL_DATES}The first class is on January 12, 2027.\n");
        let proposal = scanned(&text);
        assert_eq!(proposal.calendar.segments.len(), 2);
        let left = [NotShownCode::LastClass, NotShownCode::SecondHalfNumber];
        assert_eq!(open(&proposal), left);
        // Nor does a reader that passed over it make the rest sure.
        let table = tuesdays("Week 8 (Oct 27): topic", true, |_| true);
        let proposal = read(&format!("{text}\n{table}"), fall_claims(), Vec::new());
        assert_eq!(open(&proposal), [NotShownCode::DatesDontFit]);
        // A winter half is one, with its own last class.
        let winter = "The last fall class is on December 1, 2026. Winter classes begin January 12, 2027. The last class is on April 6, 2027.\n";
        let proposal = scanned(&format!("Classes begin September 8, 2026.\n{winter}"));
        assert_eq!(proposal.calendar.segments.len(), 2);
        assert_eq!(week(&proposal, "2027-01-12"), Some(14));
        assert!(proposal.conflicts.is_empty(), "{:?}", proposal.conflicts);
        assert!(open(&proposal).contains(&NotShownCode::SecondHalfNumber));
        // Unless the words say that the count starts again.
        let again = "In the winter the weeks are counted from 1 again.\n";
        let proposal = scanned(&format!(
            "Classes begin September 8, 2026.\n{winter}{again}"
        ));
        assert_eq!(week(&proposal, "2027-01-12"), Some(1));
        assert!(open(&proposal).contains(&NotShownCode::SecondHalfNumber));
    }

    // Any text.

    /// The same numbers on every computer (splitmix64).
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, limit: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut x = self.0;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            usize::try_from((x ^ (x >> 31)) % limit as u64).unwrap()
        }

        fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
            of[self.below(of.len())]
        }
    }

    /// Text of the parts dates are made of, in three languages, cut anywhere.
    fn any_text(dice: &mut Dice) -> String {
        const MONTHS: &[&str] = &[
            "January",
            "Jan.",
            "Feb",
            "March",
            "May",
            "Sept.",
            "September",
            "Oct",
            "October",
            "Nov",
            "December",
            "Decem-\nber",
            "janvier",
            "févr.",
            "fevrier",
            "août",
            "septembre",
            "octobre",
            "déc.",
            "1月",
            "9月",
            "十月",
            "12月",
        ];
        const JOINERS: &[&str] = &[
            " ", " to ", " to the ", " - ", "-", "–", " – ", "—", "/", ".", ", ", " of ", " the ",
            " until ", " au ", " du ", " le ", " et ", " and ", " & ", "至", "到", "日", "号",
            "\n", "\n- ", " | ", "|", "\t", "   ", ": ", " (", ") ", "\n\n", "th ", "rd", "er ",
            "'",
        ];
        const WORDS: &[&str] = &[
            "Week",
            "week 8",
            "Week 1:",
            "Wk",
            "Semaine 3",
            "第3周",
            "周次",
            "Week | Date | Topic\n",
            "Classes begin",
            "The first class is on",
            "The last class is",
            "Reading week",
            "reading week begins",
            "no class",
            "Exam",
            "due",
            "quiz",
            "Fall break",
            "Relâche",
            "Les cours commencent le",
            "Fall 2026",
            "Winter 2027",
            "Monday",
            "Tue",
            "mardi",
            "星期二",
            "第一次上课",
            "阅读周",
            "holiday",
            "final exam",
            "exam period",
        ];
        let mut text = String::new();
        for _ in 0..2 + dice.below(24) {
            match dice.below(8) {
                0 => text += dice.one(MONTHS),
                1 | 2 => text += &dice.below(33).to_string(),
                3 => text += &format!("{}", 2024 + dice.below(5)),
                4 => text += &format!("2026-{:02}-{:02}", dice.below(14), dice.below(33)),
                5 | 6 => text += dice.one(JOINERS),
                _ => text += dice.one(WORDS),
            }
            if dice.below(3) > 0 {
                text += dice.one(JOINERS);
            }
            if dice.below(12) == 0 {
                let keep = dice.below(text.chars().count() + 1);
                text = text.chars().take(keep).collect();
            }
        }
        text
    }

    #[test]
    fn any_text_is_read_without_a_panic_and_the_same_way_twice() {
        let mut dice = Dice(7);
        let mut proposals = 0;
        let table = tuesdays("Week 8 (Oct 27): topic", true, |_| true);
        for round in 0..TEXTS {
            let mut text = any_text(&mut dice);
            // Every date is at its place in the normalised text.
            let plain = normalise(&text);
            for order in [None, Some(NumericOrder::DayFirst)] {
                let found = find_dates(&text, order);
                assert_eq!(found, find_dates(&plain, order), "{text:?}");
                for mention in found {
                    assert!(!plain[mention.range].is_empty());
                }
            }
            // Half of them in an outline that has a first class, some of these with a schedule.
            if round % 2 == 0 {
                let table = if round % 8 == 0 { &*table } else { "" };
                text = format!("{FALL_DATES}{table}{text}");
            }
            let other = any_text(&mut dice);
            let read = || {
                let materials = [("outline", text.as_str()), ("other", other.as_str())];
                inputs(&materials, FALL).scan(None)
            };
            let proposal = read();
            assert_eq!(proposal, read(), "{text:?}\n{other:?}");
            let Some(proposal) = proposal.filter(|p| p.passing) else {
                continue;
            };
            proposals += 1;
            let half = &proposal.calendar.segments[0];
            assert_eq!(half.first_class, day("2026-09-08"), "{text:?}\n{other:?}");
            assert_eq!(
                week(&proposal, "2026-12-01"),
                Some(13),
                "{text:?}\n{other:?}"
            );
            // What passes has no row that the calendar counts otherwise.
            for date in &proposal.dates {
                let stated = date.evidence.iter().any(|e| !e.derived);
                if date.kind == DateKind::WeekStart && stated {
                    let counted = week(&proposal, &date.date.to_string());
                    assert!(
                        counted.is_none() || counted == date.week,
                        "{text:?}\n{other:?}\n{date:?}"
                    );
                }
            }
        }
        assert!(proposals > TEXTS / 50, "{proposals}");
    }

    const SCHOOL_WEEK: (&str, &str) = ("2026-10-26", "2026-10-30");

    /// What the scan makes of an outline of a school that has `SCHOOL_WEEK` off.
    fn scanned_at_school(text: &str) -> Assembled {
        let mut inputs = inputs(&[("outline", text)], FALL);
        inputs.checks.school_reading_weeks = vec![span(SCHOOL_WEEK.0, SCHOOL_WEEK.1)];
        inputs
            .scan(None)
            .unwrap_or_else(|| panic!("no proposal: {text}"))
    }

    /// Whether the proposal has the school's week, and whether that week has a number.
    fn schools_week(proposal: &Assembled) -> Option<bool> {
        let mut dates = proposal.dates.iter();
        let own = dates.find(|date| date.from_institution)?;
        assert_eq!(own.date, day(SCHOOL_WEEK.0));
        own.numbered
    }

    /// Wednesdays from September 9 to December 2: 13 weeks, October 28 is in the eighth.
    const WEDNESDAYS: &str = "The first class is on September 9, 2026.\n\
                              The last class is on December 2, 2026.\n";

    /// A line for each Wednesday.
    fn wednesdays(line: impl Fn(u32, &str) -> Option<String>) -> String {
        let mut text = WEDNESDAYS.to_string();
        for week in 1..=13 {
            let on = add_days(day("2026-09-09"), 7 * (i64::from(week) - 1));
            if let Some(line) = line(week, &on.format("%b %-d").to_string()) {
                text.push_str(&line);
                text.push('\n');
            }
        }
        text
    }

    const TOPICS: [&str; 13] = [
        "Rivers", "Maps", "Soils", "Hills", "Wind", "Rain", "Coasts", "Stones", "Climate",
        "Forests", "Towns", "Roads", "Harbours",
    ];

    fn topic(week: u32) -> &'static str {
        TOPICS[week as usize - 1]
    }

    /// An outline whose own week off isn't the school's, called "no classes" as well: it keeps its
    /// name, so which of the two it is becomes a question.
    #[test]
    fn a_week_off_called_no_classes_keeps_its_name() {
        // The course's own numbers: October 28 is a class, in week 7.
        let numbers = "Week 1 (September 9)\nWeek 2 (September 16)\nWeek 6 (October 14)\n\
                       Week 8 (November 4)\nWeek 11 (November 25)\nWeek 12 (December 2)\n";
        let label = |p: &Assembled| p.calendar.breaks[0].label.to_lowercase();
        for (words, name) in [
            ("Term break: October 19-23, no classes.", "term break"),
            ("Fall recess: October 19-23, no classes.", "fall recess"),
            (
                "Semester break: October 19-23 (no classes).",
                "semester break",
            ),
            ("No classes October 19-23 (reading week).", "reading week"),
            (
                "No classes during reading week (October 19-23).",
                "reading week",
            ),
            (
                "No classes October 19-23 (fall reading week).",
                "reading week",
            ),
            ("Term break: October 19-23.", "term break"),
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{numbers}{words}\n"));
            assert_eq!(schools_week(&p), None, "{words}");
            assert_eq!(breaks(&p), [(span("2026-10-19", "2026-10-23"), false)]);
            assert_eq!(
                asks(&p, DateKind::BreakSpan),
                [["2026-10-19", "2026-10-26"]],
                "{words}"
            );
            assert_eq!(week(&p, "2026-10-28"), Some(7), "{words}");
            assert!(!p.passing, "{words}");
            assert_eq!(label(&p), name, "{words}");
        }
        // Also in a row of the table.
        let p = scanned_at_school(&wednesdays(|week, on| {
            Some(match week {
                7 => "October 19-23 | No classes (reading week)".to_string(),
                _ => format!("{on} | {}", topic(week)),
            })
        }));
        assert_eq!(schools_week(&p), None);
        assert_eq!(label(&p), "reading week");
        assert_eq!(
            asks(&p, DateKind::BreakSpan),
            [["2026-10-19", "2026-10-26"]]
        );
        // Days off without a name say nothing about the school's week. Which of the two weeks has
        // no number isn't shown then.
        let p = scanned_at_school(&format!("{WEDNESDAYS}{numbers}No classes October 19-23.\n"));
        assert!(!p.passing);
        assert!(open(&p).contains(&NotShownCode::WeekAfterBreak));
        // The one number that is skipped is taken for the week off that the outline names.
        let off = [
            (span("2026-10-19", "2026-10-23"), false),
            (span(SCHOOL_WEEK.0, SCHOOL_WEEK.1), true),
        ];
        assert_eq!(breaks(&p), off);
        assert_eq!(week(&p, "2026-11-04"), Some(8));
    }

    /// A class that the outline dates in the school's week, without the number of its week: the
    /// school's week stays out, and the place is listed.
    #[test]
    fn a_class_dated_in_the_schools_week_keeps_it_out() {
        let listed = |p: &Assembled| {
            let mut places = p.not_shown.iter();
            let place = places.find(|what| what.code == NotShownCode::ClassInReadingWeek)?;
            assert_eq!(place.evidence.len(), 1);
            Some((place.date?, place.evidence[0].quote.clone()?))
        };
        let test = |week: u32| {
            if week == 8 {
                "Midterm test"
            } else {
                topic(week)
            }
        };
        let rows = [
            wednesdays(|week, on| Some(format!("Wed {on} | {}", test(week)))),
            wednesdays(|week, on| Some(format!("{on}: {}", test(week)))),
            wednesdays(|week, on| Some(format!("{on}\n{}", test(week)))),
        ];
        for text in &rows {
            let p = scanned_at_school(text);
            assert_eq!(schools_week(&p), None, "{text}");
            assert!(p.calendar.breaks.is_empty());
            let (on, words) = listed(&p).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(on, day("2026-10-28"));
            assert!(words.contains("Midterm test"), "{words}");
            assert_eq!(week(&p, "2026-11-04"), Some(9));
            assert!(!p.passing);
        }
        for words in [
            "Class on October 28 is online.",
            "Midterm test: October 28, in class.",
            "Guest lecture on October 28.",
            "The seminar meets on October 28 in the library.",
            // Moved to another room or another hour from that day on.
            "Lectures are moved online from October 28.",
            "Lectures are moved online from October 28 to November 2.",
            "The seminar has moved to Room 210 from October 28.",
            "The seminar is moved from October 28 on to Room 210.",
            "The lecture has moved to Room 12, starting from October 28.",
            "The class is moved to 11:00 from October 28.",
            "The lecture time is shifted by one hour from October 28.",
            "Le cours est déplacé en salle 12 à partir du 28 octobre.",
            // Moved to that day.
            "The lecture of October 12 is moved to October 28.",
            "The class on October 12 is rescheduled to October 28.",
            "The midterm has been postponed to October 28, in class.",
            "The midterm is postponed until October 28.",
            "The quiz is postponed till October 28.",
            "The lab is moved to the 28th of October.",
            "The lab is shifted from October 12 to Wednesday, October 28.",
            "The class is moved from October 12 to October 28.",
            "Le cours du 12 octobre est déplacé au 28 octobre.",
            "Le cours est déplacé du 12 au 28 octobre.",
            "La séance est reportée du 12 au 28 octobre.",
            "La séance du 12 octobre est reportée au 28 octobre.",
            "Die Vorlesung vom 12. Oktober wird auf den 28. Oktober verlegt.",
            "Die Sitzung vom 12. Oktober ist auf den 28. Oktober verschoben.",
            "10月12日的课改到10月28日。",
            "10月12日的课移到10月28日。",
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{words}\n"));
            assert_eq!(schools_week(&p), None, "{words}");
            let place = Some((day("2026-10-28"), words.to_string()));
            assert_eq!(listed(&p), place, "{words}");
            assert_eq!(week(&p, "2026-11-04"), Some(9), "{words}");
        }
        // With the number of its week there is nothing to list.
        let words = "In week 8 (October 28): midterm test, essay 1 due.";
        let p = scanned_at_school(&format!("{WEDNESDAYS}{words}\n"));
        assert_eq!((schools_week(&p), listed(&p)), (None, None));
        assert_eq!(week(&p, "2026-11-04"), Some(9));
        // The Saturday of that week is in it too.
        let words = "Midterm test: October 31, in class.";
        let p = scanned_at_school(&format!("{WEDNESDAYS}{words}\n"));
        assert_eq!(schools_week(&p), None);
        assert_eq!(listed(&p), Some((day("2026-10-31"), words.to_string())));
    }

    /// One day off is no reading week, whatever its sentence says about one.
    #[test]
    fn a_day_off_beside_the_words_reading_week_is_a_day_off() {
        for words in [
            "No class on October 12; that is two weeks ahead of reading week.",
            "No class on October 12; reading week comes later in the term.",
            "No class on October 12, two weeks before reading week.",
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{words}\n"));
            assert_eq!(p.calendar.breaks.len(), 2, "{words}");
            let label = p.calendar.breaks[0].label.to_lowercase();
            assert_eq!(label, "no class", "{words}");
            assert!(p.conflicts.is_empty(), "{words} {:?}", p.conflicts);
            assert!(schools_week(&p).is_some(), "{words}");
        }
        // A break of one day is asked about, and is called what the day is.
        let words = "Term break: Friday, October 16, no class.";
        let p = scanned_at_school(&format!("{WEDNESDAYS}{words}\n"));
        assert_eq!(breaks(&p), [(span("2026-10-16", "2026-10-16"), false)]);
        assert_eq!(p.calendar.breaks[0].label, "no class");
        assert!(!p.conflicts.is_empty());
    }

    /// Tables may begin their weeks on a Sunday: a number beside one doesn't say which of two
    /// weeks has its class.
    #[test]
    fn a_number_beside_a_sunday_names_no_week_with_a_class() {
        for (on, has) in [("October 28", Some("2026-10-26")), ("November 1", None)] {
            let inputs = inputs(&[("outline", &format!("Week 8 ({on}): Stones\n"))], FALL);
            let facts = proof::facts(&inputs.sources, day("2026-09-09"));
            let [mark] = &facts.marks[..] else {
                panic!("{on}: {:?}", facts.marks);
            };
            assert_eq!(mark.has_class(), has.map(day), "{on}");
        }
    }

    /// What is due in the school's week, and a row that is off or says nothing, is no class.
    #[test]
    fn no_class_in_the_schools_week_leaves_it_in() {
        for words in [
            "Oct 28: Essay 2 due",
            "Essay 2 is due on October 28.",
            "The drop deadline is October 28.",
            "No class on October 28.",
            "There is no lecture on October 28.",
            "The seminar doesn't meet on October 28.",
            "We never meet in class on October 28.",
            "The class of October 28 is off.",
            "The lab of October 28 will not take place.",
            "The October 28 lecture isn't happening.",
            "There is neither a lecture nor a lab on October 28, so no need to come.",
            "Tutorials run every week, only not on October 28.",
            "October 28 is a holiday for this class.",
            "Essay 2 is due in class on October 28.",
            "Hand in your lab report in the lab on October 28.",
            "Lectures run until October 28 in room 5.",
            "The midterm is moved from before to after October 28.",
            "The lecture is moved from October 28 to November 4.",
            "The lecture is moved from October 28 to another day.",
            "The lecture is moved temporarily from October 28 to November 2.",
            "The class has been moved forward by a week from October 28 to October 21.",
            "Le cours est déplacé du 28 octobre au 4 novembre.",
            "The deadline of the lab report is moved to October 28.",
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{words}\n"));
            assert_eq!(schools_week(&p), Some(false), "{words}");
            assert_eq!(week(&p, "2026-11-04"), Some(8), "{words}");
        }
        for eighth in [
            "No class",
            "Reading week",
            "Essay 2 due",
            "Essay 2",
            "Founders Day",
            "",
            "OFF",
            "Off week",
            "None",
            "n/a",
            "x",
            "no tutorials",
            "No labs this week",
            "Semaine d'étude",
            "No hay clase",
            "Receso",
            "Feriado",
            "Semana de lectura",
            "秋假",
            "期中假",
            "复习周",
        ] {
            let text = wednesdays(|week, on| {
                let words = if week == 8 { eighth } else { topic(week) };
                Some(format!("Wed {on} | {words}"))
            });
            let p = scanned_at_school(&text);
            let off = breaks(&p)
                .iter()
                .any(|(span, _)| span.contains(day("2026-10-28")));
            assert!(off, "{eighth}: {:?}", p.calendar.breaks);
            assert_eq!(week(&p, "2026-11-04"), Some(8), "{eighth}");
        }
        // Words that only begin like these are about the class.
        for eighth in [
            "No new material: midterm",
            "Off-campus visit",
            "No Exit",
            "复习课",
            "No tutorials, lecture as usual",
        ] {
            let text = wednesdays(|week, on| {
                let words = if week == 8 { eighth } else { topic(week) };
                Some(format!("Wed {on} | {words}"))
            });
            let p = scanned_at_school(&text);
            assert_eq!(schools_week(&p), None, "{eighth}");
            let mut places = p.not_shown.iter();
            assert!(
                places.any(|what| what.code == NotShownCode::ClassInReadingWeek),
                "{eighth}"
            );
        }
        // Two dated lines are no schedule of class days, nor are three of different weekdays; in
        // doubt, three on one weekday are.
        for (lines, week) in [
            ("Oct 28: Stones\nNov 18: Roads\n", Some(false)),
            (
                "Sep 30: Rivers\nOct 28: Stones\nNov 19: Roads\n",
                Some(false),
            ),
            ("Sep 30: Rivers\nOct 28: Stones\nNov 18: Roads\n", None),
            // Nor is a list of graded work that gives each its day.
            (
                "Essay 1 | Sep 30 | 20 pages\nEssay 2 | Oct 28 | 20 pages\n\
                 Essay 3 | Nov 18 | 20 pages\n",
                Some(false),
            ),
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{lines}"));
            assert_eq!(schools_week(&p), week, "{lines}");
        }
    }

    /// Two weeks of one half that only the school takes off, and one number left out: whichever
    /// of the two the outline means, only a number between them shows it.
    #[test]
    fn of_two_weeks_of_the_school_a_number_between_them_shows_which_is_left_out() {
        let (october, november) = (
            span(SCHOOL_WEEK.0, SCHOOL_WEEK.1),
            span("2026-11-09", "2026-11-13"),
        );
        // The Wednesdays from September 9 to December 2 (0 to 12): 7 and 9 are in these weeks.
        let read = |off: usize, shown: &[usize]| {
            let row = |at: &usize| {
                let on = add_days(day("2026-09-09"), 7 * *at as i64).format("%b %-d");
                let number = at + 1 - usize::from(*at > off);
                format!("Week {number} ({on}): {}\n", TOPICS[*at])
            };
            let rows: String = shown.iter().map(row).collect();
            let mut inputs = inputs(&[("outline", &format!("{WEDNESDAYS}{rows}"))], FALL);
            inputs.checks.school_reading_weeks = vec![october, november];
            inputs.scan(None).unwrap()
        };
        let both = [NotShownCode::WeekAfterBreak, NotShownCode::WeekAfterBreak];
        for off in [7, 9] {
            // Rows at the start and the end only, and beside one of the two weeks, but not between
            // them: the same text for both meanings.
            for shown in [&[0, 1, 11, 12][..], &[0, 1, 6, 11, 12], &[0, 1, 10, 11, 12]] {
                let p = read(off, shown);
                assert!(!p.passing, "{off} {shown:?}");
                assert_eq!(open(&p), both, "{off} {shown:?}");
                let places = p.not_shown.iter().map(|what| (what.date, what.end));
                let weeks = [october, november].map(|week| (Some(week.start), Some(week.end)));
                assert!(places.eq(weeks), "{off} {shown:?}");
                let after = ["2026-11-04", "2026-11-18"].map(|on| week(&p, on));
                assert!(p.not_shown.iter().map(|what| what.week).eq(after));
            }
            // With the week between them: what is left out before it and after it is known, so
            // each of the two is, also where nothing else stands beside one of them.
            for shown in [
                &[0, 1, 8, 11, 12][..],
                &[0, 1, 6, 8, 11, 12],
                &[0, 1, 8, 10, 11, 12],
                &[0, 1, 2, 3, 4, 5, 6, 8, 10, 11, 12],
            ] {
                let p = read(off, shown);
                assert_eq!(open(&p), [], "{off} {shown:?}");
                assert!(p.passing, "{off} {shown:?}");
                let numbered: Vec<bool> = p.calendar.breaks.iter().map(|b| b.numbered).collect();
                assert_eq!(numbered, [off != 7, off != 9], "{shown:?}");
                let between = if off == 7 { 8 } else { 9 };
                assert_eq!(week(&p, "2026-11-04"), Some(between), "{shown:?}");
            }
        }
        // Both or neither left out: the start and the end are enough.
        for (last, number) in [(11, 8), (13, 9)] {
            let rows = format!("Week 1 (Sep 9): Rivers\nWeek {last} (Dec 2): Harbours\n");
            let mut inputs = inputs(&[("outline", &format!("{WEDNESDAYS}{rows}"))], FALL);
            inputs.checks.school_reading_weeks = vec![october, november];
            let p = inputs.scan(None).unwrap();
            assert_eq!((open(&p), p.passing), (vec![], true), "{last}");
            assert_eq!(week(&p, "2026-11-04"), Some(number), "{last}");
        }
        // In two halves of a year each has its own start and end: the first goes through its
        // week, the second past it.
        let text = "First class: September 10, 2026.\n\
                    Last class of the fall term: December 3, 2026.\n\
                    First class of the winter term: January 14, 2027.\n\
                    Last class: April 8, 2027.\n\
                    Week 1 (Sep 10): Rivers\nWeek 13 (Dec 3): Harbours\n\
                    Week 14 (Jan 14): Maps\nWeek 25 (Apr 8): Review\n";
        let mut inputs = inputs(&[("outline", text)], FALL);
        let winter = span("2027-02-15", "2027-02-19");
        inputs.checks.school_reading_weeks = vec![october, winter];
        let p = inputs.scan(None).unwrap();
        assert_eq!(breaks(&p), [(october, true), (winter, false)]);
        assert_eq!((open(&p), p.passing), (vec![], true));
        assert_eq!(week(&p, "2027-02-25"), Some(19));
    }

    /// One number left out, and a day off of the outline's own in another week of the gap: the
    /// number may be that week's and not the one of the school's week.
    #[test]
    fn a_day_off_of_the_outline_may_be_the_week_that_is_left_out() {
        // Wednesdays from September 9 to December 2 without week 9 (November 4): November 2 is
        // the Monday of that week.
        let numbered = |shown: &[usize]| -> String {
            let row = |at: &usize| {
                let on = add_days(day("2026-09-07"), 7 * *at as i64).format("%b %-d");
                let number = at + 1 - usize::from(*at > 8);
                format!("Week {number} ({on}): {}\n", TOPICS[*at])
            };
            shown.iter().map(row).collect()
        };
        let (around, all) = ([0, 1, 5, 6, 10, 11, 12], [0, 1, 5, 6, 7, 9, 10, 11, 12]);
        for own in [
            "Nov 2: Recess\n",
            "Nov 2: No class\n",
            "No class on November 2.\n",
            "No class on November 4 (holiday).\n",
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{}{own}", numbered(&around)));
            assert!(!p.passing, "{own}");
            let place = p
                .not_shown
                .iter()
                .find(|what| what.date == Some(day(SCHOOL_WEEK.0)));
            let code = place.map(|what| what.code);
            assert_eq!(
                code,
                Some(NotShownCode::WeekAfterBreak),
                "{own} {:?}",
                p.not_shown
            );
            // The numbers beside it show that the school's week has a class.
            let p = scanned_at_school(&format!("{WEDNESDAYS}{}{own}", numbered(&all)));
            assert_eq!(schools_week(&p), None, "{own}");
        }
        // So does a row that says only that there is nothing, not one with work or a topic.
        for (words, settled) in [
            ("OFF", false),
            ("n/a", false),
            ("Semana de lectura", false),
            ("Receso", false),
            ("复习周", false),
            ("Essay 1 due", true),
            ("Quiz 1", true),
            ("Soils", true),
            ("TBA", true),
            ("No tutorials", true),
            ("None; quiz 1", true),
        ] {
            let text = format!("{WEDNESDAYS}{}Nov 4: {words}\n", numbered(&around));
            let p = scanned_at_school(&text);
            let places = open(&p);
            let asked = places.contains(&NotShownCode::WeekAfterBreak);
            assert_eq!(asked, !settled, "{words} {places:?}");
        }
        // Days off over a weekend are in two weeks: the class day's counts. Where the meeting
        // days are stated, a week with a class left in it isn't the one that is left out.
        let dates =
            "The first class is on September 14, 2026.\nThe last class is on December 7, 2026.\n";
        let rows = "Week 1 (Sep 14): Rivers\nWeek 2 (Sep 21): Maps\nWeek 4 (Oct 5): Soils\n\
                    Week 11 (Nov 30): Roads\nWeek 12 (Dec 7): Harbours\n";
        let between = "Week 5 (Oct 12): Rain\nWeek 6 (Oct 19): Wind\n";
        for (meets, own, settled) in [
            (
                "",
                "No classes from Friday, October 9 to Monday, October 12.",
                false,
            ),
            (
                "Lectures: Mondays.",
                "No classes from Friday, October 9 to Monday, October 12.",
                false,
            ),
            ("", "No classes October 10-11.", true),
            (
                "Lectures: Mondays.",
                "No class on Friday, October 16 (Founders Day).",
                true,
            ),
            (
                "Lectures: Mondays.",
                "No class on October 13 (Thanksgiving).",
                true,
            ),
            ("Lectures: Mondays.", "No classes October 13-14.", true),
            (
                "Lectures: Mondays.",
                "No class on Monday, October 12 (Thanksgiving).",
                false,
            ),
            ("Lectures: Mondays.", "Tue Oct 13: No class", false),
            ("Lectures: Mondays.", "Oct 13: No class", false),
            ("", "No class on Friday, October 16.", false),
            (
                "Lectures: Mondays and Thursdays.",
                "No class on October 12 and October 15.",
                false,
            ),
            (
                "Lectures: Mondays and Thursdays.",
                "No class on Monday, October 12 (Thanksgiving).",
                true,
            ),
        ] {
            let p = scanned_at_school(&format!("{dates}{meets}\n{rows}{own}\n"));
            let asked = open(&p).contains(&NotShownCode::WeekAfterBreak);
            assert_eq!(asked, !settled, "{meets} {own} {:?}", open(&p));
            let p = scanned_at_school(&format!("{dates}{meets}\n{rows}{between}{own}\n"));
            assert!(
                !open(&p).contains(&NotShownCode::WeekAfterBreak),
                "{meets} {own}"
            );
        }
        // A day off whose week has a number, or with a number between it and the school's week,
        // takes nothing from it; nor does one in that week, or where no number is left out.
        for (rows, own) in [
            (
                "Week 6 (Oct 14): Rain\n",
                "No class on October 12 (holiday).\n",
            ),
            (
                "Week 7 (Oct 21): Rain\n",
                "No class on October 12 (holiday).\n",
            ),
            ("", "Oct 28: Recess\n"),
            ("", ""),
        ] {
            let text = format!(
                "{WEDNESDAYS}Week 1 (Sep 9): Rivers\nWeek 2 (Sep 16): Maps\n{rows}\
                 Week 11 (Nov 25): Roads\nWeek 12 (Dec 2): Harbours\n{own}"
            );
            let p = scanned_at_school(&text);
            assert_eq!((open(&p), p.passing), (vec![], true), "{rows}{own}");
            assert_eq!(schools_week(&p), Some(false), "{rows}{own}");
        }
        let rows = "Week 1 (Sep 9): Rivers\nWeek 13 (Dec 2): Harbours\n";
        let own = "No class on October 12 (holiday).\n";
        let p = scanned_at_school(&format!("{WEDNESDAYS}{rows}{own}"));
        assert_eq!((open(&p), p.passing), (vec![], true));
        assert_eq!(schools_week(&p), Some(true));
        // One in the other half of a year has nothing to do with it.
        let p = scanned_at_school(
            "First class: September 10, 2026.\nLast class of the fall term: December 3, 2026.\n\
             First class of the winter term: January 14, 2027.\nLast class: April 8, 2027.\n\
             Week 1 (Sep 10): Rivers\nNo class on January 21 (holiday).\n",
        );
        assert_eq!(schools_week(&p), Some(false));
        assert!(!open(&p).contains(&NotShownCode::WeekAfterBreak));
    }

    /// A row with a number and a date in the school's week is a week with classes, also where the
    /// date comes first. A sentence is one if a test is held then, not if only work is due.
    #[test]
    fn a_test_in_the_schools_week_is_a_class_also_where_the_date_comes_first() {
        for (words, count) in [
            ("Midterm test", true),
            ("Midterm", true),
            ("Test 1 (in class)", true),
            ("Quiz 1", true),
            ("Stones (midterm in tutorial)", true),
            ("Lecture, quiz 2", true),
            ("Presentations; essay 1 due", true),
            ("Stones", true),
            ("Essay 1 due", false),
            ("Assignment 2 due", false),
        ] {
            let eighth = |week: u32| if week == 8 { words } else { topic(week) };
            let rows = [
                wednesdays(|week, on| Some(format!("{on} - Week {week}: {}", eighth(week)))),
                wednesdays(|week, on| Some(format!("Week {week} ({on}): {}", eighth(week)))),
            ];
            for text in &rows {
                let p = scanned_at_school(text);
                assert_eq!(schools_week(&p), None, "{text}");
                assert_eq!(week(&p, "2026-11-04"), Some(9), "{text}");
            }
            let sentences: String = (1..=13)
                .filter(|week| [1, 7, 8, 9, 13].contains(week))
                .map(|week| {
                    let on = add_days(day("2026-09-09"), 7 * (i64::from(week) - 1));
                    let on = on.format("%B %-d");
                    format!("In week {week} ({on}): {}.\n", eighth(week))
                })
                .collect();
            let p = scanned_at_school(&format!("{WEDNESDAYS}{sentences}"));
            assert_eq!(schools_week(&p), (!count).then_some(true), "{words}");
            assert_eq!(week(&p, "2026-11-04"), Some(9), "{words}");
        }
        // Also with few other numbers.
        let p = scanned_at_school(&format!(
            "{WEDNESDAYS}Sep 9 - Week 1: Rivers\nOct 28 - Week 8: Midterm test\n\
             Nov 18 - Week 11: Essay 1 due\n"
        ));
        assert_eq!(schools_week(&p), None);
        assert_eq!(week(&p, "2026-11-18"), Some(11));
    }

    /// A list of some weeks says nothing about a break's number; one without a gap does.
    #[test]
    fn a_list_with_gaps_gives_a_break_no_number() {
        let lists: [(&[u32], bool); 7] = [
            (&[4, 9], false),
            (&[3, 6, 10, 12], false),
            (&[1, 3, 5, 7, 9, 11], false),
            (&[3, 6, 9, 12], false),
            (&[5, 10], false),
            (&[1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13], true),
            (&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], false),
        ];
        for (weeks, numbered) in lists {
            let list: String = weeks
                .iter()
                .map(|week| format!("Week {week}: {}\n", topic(*week)))
                .collect();
            let after = Some(if numbered { 9 } else { 8 });
            let named = format!("{WEDNESDAYS}Reading week: October 26-30.\n{list}");
            let p = scanned(&named);
            let off = span(SCHOOL_WEEK.0, SCHOOL_WEEK.1);
            assert_eq!(breaks(&p), [(off, numbered)], "{weeks:?}");
            assert_eq!(week(&p, "2026-11-04"), after, "{weeks:?}");
            let p = scanned_at_school(&format!("{WEDNESDAYS}{list}"));
            assert_eq!(schools_week(&p), Some(numbered), "{weeks:?}");
            assert_eq!(week(&p, "2026-11-04"), after, "{weeks:?}");
        }
        // The one number that a list leaves out, also where no last class is stated.
        let weeks = (1..=13).filter(|week| *week != 8);
        let list: String = weeks
            .map(|week| format!("Week {week}: {}\n", topic(week)))
            .collect();
        let p = scanned(&format!(
            "The first class is on September 9, 2026.\nReading week: October 26-30.\n{list}"
        ));
        assert_eq!(breaks(&p), [(span(SCHOOL_WEEK.0, SCHOOL_WEEK.1), true)]);
        assert_eq!(week(&p, "2026-11-04"), Some(9));
    }

    /// A class for every calendar week, without dates: no week is off. Only a whole list up to a
    /// stated last class says so.
    #[test]
    fn a_list_with_a_class_for_every_week_leaves_no_week_off() {
        let list = |last: u32| -> String {
            let weeks = 1..=last;
            weeks
                .map(|week| format!("Week {week}: {}\n", topic(week)))
                .collect()
        };
        let p = scanned_at_school(&format!("{WEDNESDAYS}{}", list(13)));
        assert_eq!(schools_week(&p), None);
        assert_eq!(week(&p, "2026-11-04"), Some(9));
        assert_eq!(open(&p), [NotShownCode::WeekNumbers]);

        let p = scanned_at_school(&format!("{WEDNESDAYS}{}", list(12)));
        assert_eq!(schools_week(&p), Some(false));
        assert_eq!(week(&p, "2026-12-02"), Some(12));

        // One of its weeks is off, or has no row.
        let off = list(13).replace("Stones", "No class");
        let gap = list(13).replace("Week 8: Stones\n", "");
        for text in [off, gap] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{text}"));
            assert_eq!(schools_week(&p), Some(true), "{text}");
        }
        // Without a last class the list's end says nothing.
        let first = "The first class is on September 9, 2026.\n";
        let p = scanned_at_school(&format!(
            "{first}Final exam period: December 10-22, 2026.\n{}",
            list(13)
        ));
        assert_eq!(schools_week(&p), Some(false));
    }

    /// A holiday's row with a number and the days of its week is counted: then the other weeks
    /// with a number leave the school's week out.
    #[test]
    fn a_numbered_week_off_in_the_list_leaves_the_schools_week_out() {
        let outline = |row: &dyn Fn(u32, &str, &str) -> String, school: bool| {
            let mut text = "The first class is on September 14, 2026.\n\
                The last class is on December 7, 2026.\nDate | Week | Topic\n"
                .to_string();
            let mut number = 0;
            for week in 0..13 {
                let on = add_days(day("2026-09-14"), 7 * week);
                if !school && on == day("2026-10-26") {
                    continue;
                }
                number += 1;
                let days = format!(
                    "{}-{}",
                    on.format("%b %-d"),
                    add_days(on, 4).format("%b %-d")
                );
                let off = on == day("2026-10-12");
                let words = if off {
                    "No class (Thanksgiving)"
                } else {
                    TOPICS[week as usize]
                };
                text += &row(number, &days, words);
            }
            scanned_at_school(&text)
        };
        let p = outline(
            &|number, days, words| format!("{days} | {number} | {words}\n"),
            false,
        );
        assert_eq!((schools_week(&p), open(&p)), (Some(false), vec![]));
        assert_eq!(week(&p, "2026-11-02"), Some(7));
        // With a class in that week too, all of them have a number.
        let p = outline(
            &|number, days, words| format!("{days} | {number} | {words}\n"),
            true,
        );
        assert_eq!(schools_week(&p), None);
        assert_eq!(week(&p, "2026-11-02"), Some(8));
    }

    /// Such a list also fills the weeks that the outline's own breaks leave, with another row off,
    /// from a Week 0 on, and through both halves of a year.
    #[test]
    fn a_whole_list_says_what_the_schools_week_has() {
        let list = |weeks: std::ops::RangeInclusive<u32>| -> String {
            weeks
                .map(|week| format!("Week {week}: Topic {week}\n"))
                .collect()
        };
        for (own, weeks, off, after) in [
            ("No classes October 5-9.\n", list(1..=12), 1, 8),
            ("", list(1..=13).replace("Topic 5\n", "No class\n"), 0, 9),
            ("", list(0..=12), 0, 8),
        ] {
            let p = scanned_at_school(&format!("{WEDNESDAYS}{own}{weeks}"));
            assert_eq!(schools_week(&p), None, "{own}{weeks}");
            assert_eq!(p.calendar.breaks.len(), off, "{own}{weeks}");
            assert_eq!(week(&p, "2026-11-04"), Some(after), "{own}{weeks}");
        }
        // The row of that week is off: then it is the school's, with that number.
        let weeks = list(1..=13).replace("Topic 8\n", "Reading week\n");
        let p = scanned_at_school(&format!("{WEDNESDAYS}{weeks}"));
        let schools = (span(SCHOOL_WEEK.0, SCHOOL_WEEK.1), true);
        assert_eq!(breaks(&p), [schools]);
        // So it is beside a week off of the outline's own that has a row as well.
        let weeks = weeks.replace("Topic 5\n", "No class\n");
        let own = "No classes October 5-9.\n";
        let p = scanned_at_school(&format!("{WEDNESDAYS}{own}{weeks}"));
        assert_eq!(
            breaks(&p),
            [(span("2026-10-05", "2026-10-09"), true), schools]
        );
        // A list that doesn't begin with the first week doesn't say which week a row is.
        let p = scanned_at_school(&format!("{WEDNESDAYS}{own}{}", list(2..=13)));
        assert!(schools_week(&p).is_some());

        let year = "First class: September 10, 2026.\n\
                    Last class of the fall term: December 3, 2026.\n\
                    First class of the winter term: January 14, 2027.\n\
                    Last class: April 8, 2027.\nMid-term break: February 15-19.\n";
        for (weeks, count) in [(list(1..=25), 1), (list(1..=24), 2)] {
            let mut inputs = inputs(&[("outline", &format!("{year}{weeks}"))], FALL);
            let winter = span("2027-02-15", "2027-02-19");
            inputs.checks.school_reading_weeks = vec![span(SCHOOL_WEEK.0, SCHOOL_WEEK.1), winter];
            let p = inputs.scan(None).unwrap();
            assert_eq!(p.calendar.breaks.len(), count, "{:?}", p.calendar.breaks);
            let after = if count == 1 { 9 } else { 8 };
            assert_eq!(week(&p, "2026-11-05"), Some(after));
        }
        // Where the second half counts from 1 again, each half is a list of its own.
        let year = year.replace("Mid-term break: February 15-19.\n", "");
        let weeks = format!("{}{}", list(1..=13), list(1..=12));
        let mut inputs = inputs(&[("outline", &format!("{year}{weeks}"))], FALL);
        let winter = span("2027-02-15", "2027-02-19");
        inputs.checks.school_reading_weeks = vec![span(SCHOOL_WEEK.0, SCHOOL_WEEK.1), winter];
        assert_eq!(breaks(&inputs.scan(None).unwrap()), [(winter, false)]);
    }

    /// A row whose number comes after the last class is listed.
    #[test]
    fn a_week_after_the_last_class_is_listed() {
        let text = format!(
            "{WEDNESDAYS}Reading week: October 26-30.\nWeek 1 (September 9): Rivers\n\
             Week 7 (October 21): Coasts\nWeek 8 (November 4): Stones\n\
             Week 12 (December 2): Roads\n"
        );
        let p = scanned(&text);
        assert!(p.passing, "{:?}", p.not_shown);
        let p = scanned(&format!("{text}Week 13: Review\n"));
        let late: Vec<_> = p
            .not_shown
            .iter()
            .map(|what| (what.code, what.week, what.date))
            .collect();
        assert_eq!(late, [(NotShownCode::WeekDoesNotFit, Some(13), None)]);
        assert!(!p.passing);
        // One that is off there is no class.
        let p = scanned(&format!("{text}Week 13: No class\n"));
        assert!(!open(&p).contains(&NotShownCode::WeekDoesNotFit));
    }

    /// Two class days in the last row: which of them is the last class isn't shown.
    #[test]
    fn two_days_in_the_last_row_show_no_last_class() {
        let joins = [" & ", " and ", ", ", " / "].map(|join| (join, "%B %-d"));
        for (join, format) in joins.into_iter().chain([(" & ", "%-m/%-d")]) {
            let mut text = "The first class is on September 8, 2026.\n\
                            Reading week: October 26-30.\n\
                            Final exam period: December 10-22, 2026.\n"
                .to_string();
            let mut number = 0;
            for at in (0..13).filter(|at| *at != 7) {
                number += 1;
                let tuesday = add_days(day("2026-09-08"), 7 * at);
                let days = [tuesday, add_days(tuesday, 2)].map(|on| on.format(format).to_string());
                let days = days.join(join);
                text.push_str(&format!("Week {number} ({days}): {}\n", topic(number)));
            }
            let p = scanned(&text);
            assert_eq!(p.calendar.segments[0].last_class, None, "{join}");
            assert_eq!(open(&p), [NotShownCode::LastClass], "{join}");
            let p = scanned(&format!("{text}Last class: December 3, 2026.\n"));
            assert_eq!(p.calendar.segments[0].last_class, Some(day("2026-12-03")));
            assert!(p.passing, "{join} {:?} {:?}", p.not_shown, p.conflicts);
        }
    }
}
