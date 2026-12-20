//! Whether the student has already decided about what a scan finds (docs/design/
//! v0.3-course-calendar.md §7.10).
//!
//! A reading has at most four announcements (§7.1), and which ones changes with every new one and
//! with the first class in force. So a proposal and a later scan are
//! seldom made from the same materials, and what they tell the student is compared instead
//! (`Told`): the days, the other days to choose from, and the numbers of the weeks.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::iter;

use chrono::{Datelike, NaiveDate, Weekday};

use super::CourseCalendar;
use super::assemble::{
    AlternativeDate, Assembled, CalendarConflict, DateKind, KeptDate, ProposedDate,
};
use super::extraction::ClaimKind;
use super::proof::{NotShown, NotShownCode};
use super::reading::ReadingInputs;
use super::scan::all_text;
use super::text::{calendar_parts, find_quote};
use super::validate::ValidDate;
use super::validate::{DateEvidence, SourceMaterial};
use super::{exam_days, forms};
use crate::Result;
use crate::ai_gate::ManifestEntry;
use crate::dates::parse::normalise;
use crate::model::{CalendarOrigin, Material, Timestamp};
use crate::store::{CalendarRow, CalendarState, Store};
use crate::term::DateSpan;
use crate::term::phase::makes_some_break_week;

/// What a date is, and its days. (Not its half: the last class of a year is in the first one while
/// no start of a second is found.)
type Day = (DateKind, NaiveDate, Option<NaiveDate>);
/// How a first class or a break counts the weeks: the number of the first class's week, and
/// whether a break's weeks have one.
type Counts = BTreeMap<Day, (Option<u32>, Option<bool>)>;

/// What a scan finds now, next to what a row told the student.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Since {
    /// An outline that gave one of the row's dates isn't the course's any more, or has another
    /// text: the student is asked again, also about the same dates.
    pub outline: bool,
    /// Another day, another day to choose from, or other week numbers.
    pub news: bool,
    /// The day of a final exam where there was none. It moves no week.
    pub exam: bool,
    /// Something the row told isn't found, as its words are gone or the student took their
    /// material out of the readings.
    pub less: bool,
    /// Something the row told isn't found, and its material still says it: that isn't read any
    /// more, or an AI read more in it than the scan does (and no day in another way).
    pub unread: bool,
}

impl Since {
    /// Whether the row has answered what is found now, a first final exam (`exam`) aside. After a
    /// sync, less than the row told isn't asked about; a scan the student `asked` for says it.
    pub fn is_answered(self, asked: bool) -> bool {
        !self.outline && !self.news && !(asked && self.less)
    }

    /// Whether what is found gives no other day, and the materials still say what is missing.
    pub fn is_only_unread(self) -> bool {
        self.unread && !self.news && !self.less
    }
}

/// What a reading tells the student. Nothing, if it found no dates.
#[derive(Clone, Copy, Debug, Default)]
struct Told<'a> {
    dates: &'a [ProposedDate],
    conflicts: &'a [CalendarConflict],
}

impl<'a> Told<'a> {
    fn by_scan(found: Option<&'a Assembled>) -> Told<'a> {
        found.map_or_else(Told::default, |found| Told {
            dates: &found.dates,
            conflicts: &found.conflicts,
        })
    }

    /// (Its dates stay what the materials said when the student corrects the calendar.)
    fn by_row(row: &'a CalendarRow) -> Told<'a> {
        Told {
            dates: &row.dates,
            conflicts: &row.checks.conflicts,
        }
    }

    /// Every day of it, also the ones to choose from, with its half and what gives it. A
    /// schedule's weeks make no other dates.
    fn each(&self) -> impl Iterator<Item = (Day, u32, &'a [DateEvidence])> + use<'a> {
        self.each_with(|_| true)
    }

    fn each_with(
        &self,
        counts: fn(&CalendarConflict) -> bool,
    ) -> impl Iterator<Item = (Day, u32, &'a [DateEvidence])> + use<'a> {
        let dates = self.dates.iter().filter(|d| d.kind != DateKind::WeekStart);
        let dates = dates.flat_map(|d| {
            let others = d.alternatives.iter();
            let others = others.map(|o| ((d.kind, o.date, o.end), d.segment, &o.evidence[..]));
            iter::once(((d.kind, d.date, d.end), d.segment, &d.evidence[..])).chain(others)
        });
        let conflicts = self.conflicts.iter().filter(move |c| counts(c));
        let options = conflicts.flat_map(|c| {
            let options = c.options.iter();
            options.map(|o| ((c.kind, o.date, o.end), c.segment, &o.evidence[..]))
        });
        dates.chain(options)
    }

    /// Its days with their labels, the ones to choose from too.
    fn with_labels(&self) -> impl Iterator<Item = (Day, &'a str, &'a [DateEvidence])> + use<'a> {
        let dates = self.dates.iter();
        let dates = dates.flat_map(|d| {
            let own = ((d.kind, d.date, d.end), &d.label[..], &d.evidence[..]);
            iter::once(own).chain(d.alternatives.iter().map(|o| of_option(d.kind, o)))
        });
        let conflicts = self.conflicts.iter().filter(|c| c.is_choice());
        dates.chain(conflicts.flat_map(|c| c.options.iter().map(|o| of_option(c.kind, o))))
    }

    /// Its days with the words that give them: none for PageLamp's other evidence.
    fn evidence(&self) -> BTreeMap<Day, Vec<&'a DateEvidence>> {
        by_day(self.each())
    }

    /// Its days with the words that say them.
    fn said(&self) -> BTreeMap<Day, Vec<&'a DateEvidence>> {
        by_day(self.each_with(CalendarConflict::is_choice))
    }

    fn days(&self) -> BTreeSet<Day> {
        self.evidence().into_keys().collect()
    }

    /// The reading weeks that the school's calendar gives it. No material says them, and a class in
    /// one takes it out.
    fn weeks_of_the_school(&self) -> BTreeSet<Day> {
        let dates = self.dates.iter().filter(|d| d.from_institution);
        dates.map(|d| (d.kind, d.date, d.end)).collect()
    }

    /// The days that stand next to another one for the same date: the other readings of it, and
    /// the options of a conflict.
    fn choices(&self) -> BTreeSet<Day> {
        let dates = self.dates.iter().map(|d| {
            let others = d.alternatives.iter().map(|o| (d.kind, o.date, o.end));
            let days = others.chain([(d.kind, d.date, d.end)]);
            days.collect::<BTreeSet<Day>>()
        });
        let conflicts = self.conflicts.iter().map(|c| {
            let options = c.options.iter();
            options.map(|o| (c.kind, o.date, o.end)).collect()
        });
        let groups = dates.chain(conflicts).filter(|days| days.len() > 1);
        groups.flatten().collect()
    }

    /// How it counts the weeks. (A day off takes no week, whether or not a schedule has a row for
    /// it.)
    fn counts(&self) -> Counts {
        let dates = self.dates.iter();
        dates
            .filter(|d| matches!(d.kind, DateKind::FirstClass | DateKind::BreakSpan))
            .map(|d| {
                let numbered = numbered(d.date, d.end, d.numbered);
                ((d.kind, d.date, d.end), (d.week, numbered))
            })
            .collect()
    }

    /// How it counted the weeks of the breaks that it gave to choose from: one of them can have been
    /// told as an option only.
    fn counts_of_options(&self) -> Counts {
        let breaks = |c: &&CalendarConflict| c.kind == DateKind::BreakSpan;
        let options = self
            .conflicts
            .iter()
            .filter(breaks)
            .flat_map(|c| &c.options);
        options
            .map(|o| {
                let numbered = numbered(o.date, o.end, o.numbered);
                ((DateKind::BreakSpan, o.date, o.end), (None, numbered))
            })
            .collect()
    }

    /// Whether it has a day that isn't `known`, nor in the calendar `in_force`: one that is news,
    /// and the day of a final exam where neither has one.
    fn adds_to(&self, known: &BTreeSet<Day>, in_force: Option<&CourseCalendar>) -> (bool, bool) {
        let is_exam = |day: &Day| day.0 == DateKind::FinalExam;
        let had_exam = known.iter().any(is_exam)
            || in_force.is_some_and(|calendar| calendar.final_exam_on.is_some());
        let days = self.days();
        let is_in_force = |day: &&Day| in_force.is_some_and(|calendar| has_day(calendar, day));
        let new: Vec<&Day> = days
            .difference(known)
            .filter(|day| !is_in_force(day))
            .collect();
        let is_first = |day: &&Day| is_exam(day) && !had_exam;
        (
            new.iter().any(|day| !is_first(day)),
            new.iter().any(is_first),
        )
    }
}

fn of_option(kind: DateKind, option: &AlternativeDate) -> (Day, &str, &[DateEvidence]) {
    let day = (kind, option.date, option.end);
    (day, &option.label, &option.evidence)
}

/// Whether the weeks of a break have a number, if it takes a week.
fn numbered(start: NaiveDate, end: Option<NaiveDate>, numbered: Option<bool>) -> Option<bool> {
    let end = end.unwrap_or(start);
    numbered.filter(|_| makes_some_break_week(&DateSpan { start, end }))
}

/// The materials whose words give one of these dates, or another reading of one.
pub fn quoted_materials<'a>(
    dates: &'a [ProposedDate],
    conflicts: &'a [CalendarConflict],
) -> BTreeSet<&'a str> {
    let evidence = Told { dates, conflicts }.evidence();
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    ids.extend(
        evidence
            .into_values()
            .flatten()
            .map(|e| e.material_id.as_str()),
    );
    // (A schedule's weeks are quoted too.)
    let weeks = dates.iter().filter(|d| d.kind == DateKind::WeekStart);
    let weeks = weeks
        .flat_map(|d| &d.evidence)
        .filter(|e| e.quote.is_some());
    ids.extend(weeks.map(|e| e.material_id.as_str()));
    ids
}

/// The materials whose words this card shows: for its dates, or for why it has no final exam.
fn materials_of(card: &Assembled) -> BTreeSet<&str> {
    let mut ids = quoted_materials(&card.dates, &card.conflicts);
    let none = card.no_final_exam.iter();
    ids.extend(none.map(|words| words.material_id.as_str()));
    ids
}

/// Whether the two are the same text: one material, or the same file uploaded again.
fn is_same_text(one: &ManifestEntry, other: &ManifestEntry) -> bool {
    one.content_hash == other.content_hash
        && (one.content_hash.is_some() || one.material_id == other.material_id)
}

impl ReadingInputs {
    /// What the scan finds now (`found`) next to what `row` told the student. Materials that are
    /// read now and weren't for the row count for what the scan finds with them and not without
    /// them. The calendar `in_force` has been decided about too: what it has, and the days that
    /// its row told, are no news, nor is what was `said_before`. Nor are the numbers of a schedule
    /// that fits the calendar `weeks`.
    pub fn since(
        &self,
        store: &Store,
        row: &CalendarRow,
        found: Option<&Assembled>,
        in_force: Option<&CalendarRow>,
        weeks: Option<&CourseCalendar>,
        said_before: &SaidBefore,
    ) -> Result<Since> {
        // (It is so at most syncs, and another scan would say the same.)
        if self.reads_the_same_as(row) && !row.manifest.is_empty() {
            return Ok(Since::default());
        }
        let mut sources = self.sources.clone();
        sources.retain(|id, _| {
            let mut entries = self.manifest.iter().filter(|e| e.material_id == *id);
            entries.any(|entry| row.read_for_it().any(|then| is_same_text(then, entry)))
        });
        let without = self.scan_of(&sources, None);
        let (without, now) = (Told::by_scan(without.as_ref()), Told::by_scan(found));
        let then = Told::by_row(row);

        let by_scan = row.origin == CalendarOrigin::Scan;

        let (schools, days) = (then.weeks_of_the_school(), now.days());
        let is_told = |day: &Day, words: &[&DateEvidence]| {
            !words.is_empty() || by_scan && schools.contains(day)
        };
        let missing = then.evidence().into_iter();
        let missing: Vec<_> = missing
            .filter(|(day, words)| !days.contains(day) && is_told(day, words))
            .collect();
        // A school's week that the row didn't tell is back: the class in it is gone, or only not
        // read now. (No material says that week, so it would be a new day next to other texts.)
        let mut not_read = now.weeks_of_the_school();
        not_read.retain(|day| !then.days().contains(day));
        let with_them = match missing.is_empty() && not_read.is_empty() {
            true => None,
            false => self.scan_with_unread(store, |text| is_made_from(row, text))?,
        };
        let is_read = with_them.is_none();
        let with_them = Told::by_scan(with_them.as_ref()).days();
        let is_gone = |day: &Day| is_read || with_them.contains(day);
        let is_back = by_scan && not_read.iter().any(is_gone);
        not_read.retain(|day| !is_gone(day));

        let decided = in_force.map(Told::by_row).unwrap_or_default();
        let calendar = in_force.map(|row| &row.calendar);
        let has_it = |calendar: Option<&CourseCalendar>, day: &Day| {
            calendar.is_some_and(|calendar| has_day(calendar, day) || has_week(calendar, day))
        };
        let mut known = then.days();
        known.extend(&not_read);
        // The school's week that the dates don't have, as a schedule had a class in it: without
        // that material it is back by itself, but a teacher who writes it now says something new.
        // (Not to whom the row told it, also with its weekends.)
        let (by_school, still_by_school) =
            (without.weeks_of_the_school(), now.weeks_of_the_school());
        let is_written = |day: &Day| {
            by_school.contains(day)
                && !still_by_school.contains(day)
                && !has_it(weeks, day)
                && !has_it(Some(&row.calendar), day)
        };
        // (Nor had the row told the day that "There is no final exam" took away.)
        let is_untold = self.lost_no_exam(store, row, true)?;
        let is_untold = |day: &Day| is_untold && day.0 == DateKind::FinalExam;
        let before = without.days().into_iter();
        known.extend(before.filter(|day| !is_written(day) && !is_untold(day)));
        known.extend(decided.days());
        let (mut news, exam) = now.adds_to(&known, calendar);
        if news {
            known.extend(&said_before.0);
            news = now.adds_to(&known, calendar).0;
        }
        let mut since = Since {
            outline: !self.has_the_outlines_of(row),
            news,
            exam,
            ..Since::default()
        };

        // Days whose week the student was told, or has in force, with another number, and now with
        // a new material or a changed outline: what they have.
        let mut new = Counts::new();
        // (A schedule without days can have given a number, and the row doesn't quote it for that.)
        let gives = found.map(|found| quoted_materials(&found.dates, &found.conflicts));
        let gives = gives.unwrap_or_default();
        let has_changed = |then: &ManifestEntry| {
            let id = &then.material_id;
            gives.contains(id.as_str()) && !self.is_announcement(id) && !self.is_there(then)
        };
        let has_changed = since.outline || row.manifest.iter().any(has_changed);
        let (told, options) = (then.counts(), then.counts_of_options());
        let days_without = without.days();
        let without = without.counts();
        let in_force = calendar.map(counts_of).unwrap_or_default();
        for (day, count) in now.counts() {
            let (in_force, told) = (in_force.get(&day), told.get(&day));
            // (The card doesn't say how an option counts its week: it answers nothing that the
            // dates in force count in another way.)
            let option = options.get(&day).filter(|_| in_force.is_none());
            let answers = [in_force, told.or(option)];
            let mut answers = answers.into_iter().flatten();
            let is_known = answers.clone().any(|known| *known == count);
            let Some(known) = answers.next().filter(|_| !is_known) else {
                continue;
            };
            if has_changed || without.get(&day) != Some(&count) {
                new.insert(day, *known);
            }
            if told.is_some() {
                // The row's own materials gave another one, or an AI read more than the scan does.
                let mut materials = row.manifest.iter();
                let says_it = !by_scan || materials.all(|entry| self.has_text(entry));
                since.news |= !says_it;
                since.unread |= says_it;
            }
        }
        // (The usual number, which no material says, is no news.)
        since.news |= speaks_against(found, &new, weeks);

        // A new material has a class in the school's reading week: the weeks after it have other
        // numbers then than in force. (The scan has told that week only as there was none in what
        // it read; an AI can have told it next to one. A material that names the week with its
        // weekends has no class in it.)
        let is_new = |day: &Day| by_scan || days_without.contains(day);
        let calendar_now = found.map(|found| &found.calendar);
        let mut taken_out = schools
            .difference(&days)
            .filter(|day| !has_it(calendar_now, day));
        since.news |= taken_out.any(|day| is_new(day) && has_it(calendar, day));

        since.less |= is_back;
        // (An AI can read the same words in another way than the scan does.)
        let mut told = then.days();
        told.extend(&not_read);
        let is_part = by_scan || !now.adds_to(&told, calendar).0;
        since.unread |= !not_read.is_empty() && is_part;
        for (day, words) in missing {
            let mut are_there = with_them.contains(&day);
            for evidence in words {
                are_there |= self.still_has(store, row, evidence)?;
            }
            since.less |= !are_there;
            since.unread |= are_there && is_part;
        }
        Ok(since)
    }

    /// Whether an outline or a schedule has another text since `row` was made, and now says a day
    /// that only announcements had said to the row: the teacher has taken over the date of a note.
    /// Not a day that the calendar `in_force` has, nor a final exam while none is in force, unless
    /// this reading `says_exams`. (An announcement or a file that is new only repeats it.)
    pub fn takes_over_a_day(
        &self,
        row: &CalendarRow,
        found: &Assembled,
        in_force: &CourseCalendar,
        says_exams: bool,
    ) -> bool {
        let told = Told::by_row(row);
        let (days, had_said) = (told.days(), told.said());
        let is_of_a_note = |day: &Day| {
            let mut words = had_said.get(day).into_iter().flatten();
            words.all(|words| self.is_announcement(&words.material_id))
        };
        let is_open = |day: &Day| {
            days.contains(day)
                && is_of_a_note(day)
                && !has_day(in_force, day)
                && !has_week(in_force, day)
                && (day.0 != DateKind::FinalExam || says_exams || in_force.final_exam_on.is_some())
        };
        let has_changed = |words: &DateEvidence| {
            let id = &words.material_id;
            let is_it = |entry: &&ManifestEntry| entry.material_id == *id;
            let (then, now) = (
                row.manifest.iter().find(is_it),
                self.manifest.iter().find(is_it),
            );
            let is_another = then
                .zip(now)
                .is_some_and(|(then, now)| !is_same_text(then, now));
            is_another && !self.is_announcement(id)
        };
        let said = Told::by_scan(Some(found)).said();
        let mut said = said.iter().filter(|(day, _)| is_open(day));
        said.any(|(_, words)| words.iter().any(|words| has_changed(words)))
    }

    /// Whether what is read now is what was read for `row`, and the course still has the texts of
    /// the dates that it only kept.
    pub fn reads_the_same_as(&self, row: &CalendarRow) -> bool {
        let was_read = |then: &ManifestEntry| row.read_for_it().any(|read| read == then);
        let is_read = |then| self.manifest.iter().any(|now| is_same_text(now, then));
        let mut now = self.manifest.iter();
        let mut then = row.manifest.iter();
        now.all(|now| row.read_for_it().any(|then| is_same_text(then, now)))
            && then.all(|then| match was_read(then) {
                true => is_read(then),
                false => self.has_text(then),
            })
    }

    /// Whether `row` was made from materials (the student's own dates and a copy weren't), and
    /// the outlines that gave its dates are still the course's, with the same text. One that isn't
    /// read now is: an announcement has its place, the student took it out, or its copy was
    /// deleted.
    fn has_the_outlines_of(&self, row: &CalendarRow) -> bool {
        // A page that is read and gives no date can change every week.
        let quoted = quoted_materials(&row.dates, &row.checks.conflicts);
        let gave_a_date = |id: &str| quoted.is_empty() || quoted.contains(id);
        // An AI also reads the dated parts of other materials.
        let is_outline = |entry: &&ManifestEntry| {
            let mut candidates = self.candidates.iter().map(|c| &c.candidate.material_id);
            !self.is_announcement(&entry.material_id)
                && gave_a_date(&entry.material_id)
                && (row.origin == CalendarOrigin::Scan
                    || candidates.any(|id| *id == entry.material_id))
        };
        let mut outlines = row.manifest.iter().filter(is_outline);
        !row.manifest.is_empty() && outlines.all(|entry| self.is_there(entry))
    }

    /// Whether no material says any more that there is no final exam, as `row` told. With
    /// `by_student`, also because the student took it out of the readings.
    pub fn lost_no_exam(&self, store: &Store, row: &CalendarRow, by_student: bool) -> Result<bool> {
        let none = &row.checks.no_final_exam;
        for words in none {
            if self.says_none(store, row, words, !by_student)?.is_some() {
                return Ok(false);
            }
        }
        Ok(!none.is_empty())
    }

    /// The material that still says that there is no final exam, as these `words` told by `row`:
    /// the same one, or another one with its text, as an announcement that was posted again. With
    /// `taken_out`, also one that the student has taken out of the readings.
    fn says_none(
        &self,
        store: &Store,
        row: &CalendarRow,
        words: &DateEvidence,
        taken_out: bool,
    ) -> Result<Option<Material>> {
        let is_its = |entry: &&ManifestEntry| entry.material_id == words.material_id;
        let then = row.manifest.iter().find(is_its);
        let there = self.texts.iter().filter(|(_, out)| taken_out || !out);
        let (own, others): (Vec<_>, Vec<_>) = there.map(|(text, _)| text).partition(is_its);
        for text in own.into_iter().chain(others) {
            let is_same = then.is_some_and(|then| is_same_text(text, then));
            // (Another text of its own can say it of one section only, or of another course, with
            // the same words.)
            let is_own = |code: &str| self.validation.own_name.has_code(code);
            let says = |text: &String| {
                let words = forms::no_final_exam(text);
                words.is_some_and(|words| exam_days::is_of_this_course(text, words, is_own))
            };
            let still_says = || -> Result<bool> {
                let parts = calendar_parts(&store.get_chunks(&text.material_id, 0, None)?);
                let mut parts = parts.iter().map(|part| normalise(&part.text));
                Ok(is_its(&text) && parts.any(|text| says(&text)))
            };
            if is_same || still_says()? {
                return store.get_material(&text.material_id);
            }
        }
        Ok(None)
    }

    /// Whether the material of these words says plainly that the final exam is on this day
    /// (`exam_days`).
    fn says_its_exams_day(&self, words: &DateEvidence, on: NaiveDate) -> bool {
        let is_own = |code: &str| self.validation.own_name.has_code(code);
        let source = self.sources.get(&words.material_id);
        // (The quote is of the first sentence with the day, which may say something else of it.)
        let text = source.map(|source| normalise(&all_text(source)));
        let text = text.unwrap_or_default();
        exam_days::says_day_in(&text, &words.words(), on, is_own)
    }

    /// A sync doesn't take the final exam in force away because of an announcement that the student
    /// has answered: they turned its card down, left an exam in it, or have put one in again since,
    /// which no newer announcement gives. (Their own scan goes by it.)
    pub fn leave_out_refused(&mut self, in_force: &CalendarRow, answered: &[CalendarRow]) {
        let Some(exam) = in_force.calendar.final_exam_on else {
            return;
        };
        let posted = |id: &String| Some(self.sources.get(id)?.published_at);
        // (Also the day that they chose of two.)
        let said = Told::by_row(in_force).said().into_iter();
        let gives = said.filter(|(day, _)| (day.0, day.1) == (DateKind::FinalExam, exam));
        let ids = gives.flat_map(|(_, words)| words.into_iter().map(|words| &words.material_id));
        let notes: Vec<&String> = ids.filter(|id| self.is_announcement(id)).collect();
        // (One that is gone may have been a newer one.)
        let is_kept = |none: &DateEvidence| {
            let none = posted(&none.material_id).flatten();
            let mut given = notes.iter().map(|id| posted(id));
            given.all(|given| given.is_some_and(|given| given <= none))
        };
        let refused = answered.iter().flat_map(|row| {
            let is_refused =
                row.state == CalendarState::Dismissed || row.calendar.final_exam_on.is_some();
            let told = row.checks.no_final_exam.iter();
            told.filter(move |none| is_refused || is_kept(none))
        });
        self.no_exam_refused = refused.map(|words| words.material_id.clone()).collect();
    }

    /// A sync goes by what an announcement says plainly of the final exam (`exam_days`): not by "The
    /// final exam for DEMO205 is on December 14". Unless the student was told that day by the same
    /// announcement, on one of these `rows`: their own scan reads more.
    pub fn leave_out_unclear_exams<'a>(&mut self, rows: impl Iterator<Item = &'a CalendarRow>) {
        let told = rows.flat_map(|row| Told::by_row(row).evidence());
        let told = told.filter(|(day, _)| day.0 == DateKind::FinalExam);
        let told = told.flat_map(|(day, words)| {
            let words = words.into_iter().filter(|words| self.is_there_now(words));
            let ids = words.map(|words| words.material_id.clone());
            ids.map(move |id| (day.1, id)).collect::<Vec<_>>()
        });
        self.exams_told = Some(told.collect());
    }

    /// Whether the material, as it is read now, has these words.
    fn is_there_now(&self, words: &DateEvidence) -> bool {
        let source = self.sources.get(&words.material_id);
        let quote = words.quote.as_deref();
        source
            .zip(quote)
            .is_some_and(|(source, quote)| find_quote(&source.parts, quote).is_some())
    }

    pub(super) fn is_plain_or_told(&self, date: &ValidDate) -> bool {
        let words = &date.evidence;
        match &self.exams_told {
            Some(told) if date.kind == ClaimKind::FinalExam => {
                !self.is_announcement(&words.material_id)
                    || told.contains(&(date.date, words.material_id.clone()))
                    || self.says_its_exams_day(words, date.date)
            }
            _ => true,
        }
    }

    /// Whether an announcement gives a day for the final exam since the one that said there is none,
    /// by which the calendar in force has none (`none`, `told_no_exam`): "The final exam is on
    /// December 14 after all". Also a day that the student was told before; once for each
    /// announcement.
    pub fn says_an_exam_again(
        &self,
        store: &Store,
        found: &Assembled,
        none: &CalendarRow,
        answered: &[CalendarRow],
    ) -> Result<bool> {
        let mut last = None;
        for words in &none.checks.no_final_exam {
            let note = self.says_none(store, none, words, true)?;
            last = last.max(note.and_then(|note| note.published_at));
        }
        let said = Told::by_scan(Some(found)).said();
        let mut exams = said.iter().filter(|(day, _)| day.0 == DateKind::FinalExam);
        let is_new = |day: &Day, words: &DateEvidence| {
            let id = &words.material_id;
            let posted = self.sources.get(id).and_then(|source| source.published_at);
            let now = self.manifest.iter().find(|entry| entry.material_id == *id);
            last.is_some() && posted > last && now.is_some_and(|now| !had_said(answered, day, now))
        };
        Ok(exams.any(|(day, words)| words.iter().any(|words| is_new(day, words))))
    }

    /// Whether what is `found` has a day for the final exam that the student hasn't been told on
    /// any proposal they have `answered`, and an announcement says it plainly. Not two such days of
    /// announcements, unless one gives both: one of them is wrong, and a sync doesn't ask which (one
    /// that an older "There is no final exam" took away is none of them). The day that only the
    /// outline or the school gives is no news, and the card asks about it next to an announced one.
    pub fn has_a_new_exam(
        &self,
        store: &Store,
        found: &Assembled,
        answered: &[CalendarRow],
    ) -> Result<bool> {
        let is_exam = |day: &Day| day.0 == DateKind::FinalExam;
        let of_rows = answered.iter().flat_map(|row| Told::by_row(row).days());
        let told: BTreeSet<Day> = of_rows.filter(is_exam).collect();
        let is_told = |day: &Day| {
            let mut had = answered.iter().map(|row| &row.calendar);
            told.contains(day) || had.any(|calendar| has_day(calendar, day))
        };
        // When it was said last that there is none. What the student has taken out of the readings
        // since still goes before the outline's day, which a sync doesn't say by itself.
        let last_said = |taken_out| -> Result<Option<Timestamp>> {
            let mut last = None;
            for row in answered {
                for words in &row.checks.no_final_exam {
                    let note = self.says_none(store, row, words, taken_out)?;
                    last = last.max(note.and_then(|note| note.published_at));
                }
            }
            Ok(last)
        };
        let (said_none, was_said) = (last_said(false)?, last_said(true)?);
        let is_older = |words: &&DateEvidence| {
            let none = match self.is_announcement(&words.material_id) {
                true => said_none,
                false => was_said,
            };
            let source = self.sources.get(&words.material_id);
            let posted = source.and_then(|source| source.published_at);
            none.is_some_and(|none| posted.is_none_or(|posted| posted < none))
        };
        let was_taken_away = |words: &[&DateEvidence]| words.iter().all(is_older);
        let is_announced = |words: &[&DateEvidence]| {
            let mut words = words.iter();
            words.any(|words| self.is_announcement(&words.material_id))
        };
        let is_new = |day: &Day, words: &[&DateEvidence]| {
            is_exam(day) && !is_told(day) && is_announced(words) && !was_taken_away(words)
        };
        let now = Told::by_scan(Some(found)).evidence().into_iter();
        let new: Vec<_> = now.filter(|(day, words)| is_new(day, words)).collect();
        let says = |id: &str, (_, words): &(Day, Vec<&DateEvidence>)| {
            words.iter().any(|words| words.material_id == id)
        };
        let mut sources = self.sources.keys().filter(|id| self.is_announcement(id));
        Ok(!new.is_empty() && sources.any(|id| new.iter().all(|new| says(id, new))))
    }

    /// Whether the course still has this text, also if the student has taken it out.
    fn is_there(&self, entry: &ManifestEntry) -> bool {
        let mut texts = self.texts.iter();
        texts.any(|(text, _)| is_same_text(text, entry))
    }

    fn is_announcement(&self, material_id: &str) -> bool {
        is_announcement(&self.course_id, material_id)
    }

    /// The announcements that have a text and no place (`CalendarChecks::passed_over`), and any
    /// other material that isn't read and gave a date that this `card` keeps. Not the ones that
    /// the student has taken out.
    pub fn passed_over(&self, card: &Assembled) -> Vec<ManifestEntry> {
        let quoted = materials_of(card);
        let texts = self.texts.iter().filter(|(text, taken_out)| {
            let id = &text.material_id;
            !taken_out
                && text.content_hash.is_some()
                && (self.is_announcement(id) || quoted.contains(&**id))
                && !self.manifest.iter().any(|entry| entry.material_id == *id)
        });
        texts.map(|(text, _)| text.clone()).collect()
    }

    /// Whether the course still has this text, and the student hasn't taken it out.
    fn has_text(&self, entry: &ManifestEntry) -> bool {
        let mut texts = self.texts.iter().filter(|(_, taken_out)| !taken_out);
        texts.any(|(text, _)| is_same_text(text, entry))
    }

    /// Whether an announcement that `row` was made from raises a doubt, and only isn't read now:
    /// the course still has it, so the doubt stays.
    pub fn leaves_out_a_doubt(&self, store: &Store, row: &CalendarRow) -> Result<bool> {
        let is_one = |text: &ManifestEntry| {
            self.is_announcement(&text.material_id) && is_made_from(row, text)
        };
        let with_them = self.scan_with_unread(store, is_one)?;
        Ok(with_them.is_some_and(|found| !found.passing))
    }

    /// What else the materials with the words of `kept` say of weeks and days off that the dates
    /// don't have, as if they were read. (The rest shows on the dates themselves, or in a question
    /// about them.)
    pub(super) fn doubts_of_kept(&self, store: &Store) -> Result<Vec<NotShown>> {
        let has_words = |words: &DateEvidence| {
            let mut own = self.kept.iter().flat_map(|kept| &kept.date.evidence);
            own.any(|own| own.material_id == words.material_id)
        };
        let is_one = |text: &ManifestEntry| {
            let mut own = self.kept.iter().flat_map(|kept| &kept.date.evidence);
            own.any(|own| own.material_id == text.material_id)
        };
        let Some(with_them) = self.scan_with_unread(store, is_one)? else {
            return Ok(Vec::new());
        };
        let asked = with_them.conflicts.iter().flat_map(|asked| &asked.options);
        let asked = asked.chain(with_them.dates.iter().flat_map(|date| &date.alternatives));
        let asked: Vec<&DateEvidence> = asked.flat_map(|option| &option.evidence).collect();
        let mut open = with_them.not_shown.clone();
        open.retain(|what| {
            use NotShownCode::{DaysOff, UnreadDate, WeekDoesNotFit};
            matches!(what.code, DaysOff | UnreadDate | WeekDoesNotFit)
                && what.evidence.iter().any(has_words)
                && !what.evidence.iter().all(|words| asked.contains(&words))
        });
        Ok(open)
    }

    /// What the scan finds in what it reads now and the materials that aren't read and that the
    /// course still has, if they `count`. Nothing, if there are none.
    fn scan_with_unread(
        &self,
        store: &Store,
        count: impl Fn(&ManifestEntry) -> bool,
    ) -> Result<Option<Assembled>> {
        let mut sources = self.sources.clone();
        for (text, _) in self.texts.iter().filter(|(_, taken_out)| !taken_out) {
            let id = &text.material_id;
            if sources.contains_key(id) || !count(text) {
                continue;
            }
            if let Some(material) = store.get_material(id)? {
                let source = SourceMaterial {
                    material_id: id.clone(),
                    title: material.title,
                    url: material.url,
                    published_at: material.published_at,
                    parts: calendar_parts(&store.get_chunks(id, 0, None)?),
                };
                sources.insert(id.clone(), source);
            }
        }
        let is_more = sources.len() > self.sources.len();
        Ok(is_more.then(|| self.scan_of(&sources, None)).flatten())
    }

    /// `kept` of the calendar in force. Its own row has the words of its days, or one that the
    /// student has `answered`: they can have made the dates their own since. (A day that they
    /// have changed or taken out is none of its days.)
    pub(super) fn not_read_of(
        &self,
        store: &Store,
        in_force: &CalendarRow,
        answered: &[CalendarRow],
    ) -> Result<Vec<KeptDate>> {
        let mut kept: Vec<(Day, KeptDate)> = Vec::new();
        // (The first day of the exams isn't the student's to choose: theirs can have another one
        // than the words that gave it. But a day that they were told beside their own isn't theirs.)
        let exams = in_force.calendar.exam_period;
        let is_theirs = |day: &Day| {
            let (kind, start, end) = *day;
            let end = end.unwrap_or(start);
            kind == DateKind::ExamPeriod && exams == Some(DateSpan { start, end })
        };
        let rows = || iter::once(in_force).chain(answered);
        let is_told = rows().any(|row| Told::by_row(row).days().iter().any(is_theirs));
        for row in rows() {
            for (day, label, evidence) in Told::by_row(row).with_labels() {
                let is_one = match day.0 {
                    DateKind::BreakSpan | DateKind::FinalExam => true,
                    DateKind::ExamPeriod => !is_told || is_theirs(&day),
                    _ => false,
                };
                let is_there = kept.iter().any(|(other, _)| *other == day);
                if !is_one || is_there || !has_day(&in_force.calendar, &day) {
                    continue;
                }
                let mut words = Vec::new();
                let mut posted = None;
                for own in evidence.iter().filter(|own| own.quote.is_some()) {
                    let is_read = self.sources.contains_key(&own.material_id);
                    if !is_read
                        && self.still_has(store, row, own)?
                        && let Some(material) = self.holder_of(store, row, own)?
                    {
                        posted = posted.max(material.published_at);
                        words.push(DateEvidence {
                            material_id: material.id,
                            title: material.title,
                            url: material.url,
                            ..own.clone()
                        });
                    }
                }
                if !words.is_empty() {
                    let newer = self.sources.values().filter(|source| {
                        posted.is_some()
                            && source.published_at > posted
                            && self.is_announcement(&source.material_id)
                    });
                    let date = KeptDate {
                        kind: day.0,
                        date: AlternativeDate {
                            date: day.1,
                            end: day.2,
                            label: label.into(),
                            evidence: words,
                            numbered: None,
                            first_week_number: None,
                        },
                        newer: newer.map(|source| source.material_id.clone()).collect(),
                    };
                    kept.push((day, date));
                }
            }
        }
        Ok(kept.into_iter().map(|(_, date)| date).collect())
    }

    /// `no_exam_kept` of the calendar in force: the words that a proposal which the student has
    /// `answered` was told by.
    pub(super) fn no_exam_not_read(
        &self,
        store: &Store,
        in_force: &CalendarRow,
        answered: &[CalendarRow],
    ) -> Result<Vec<(DateEvidence, Timestamp)>> {
        let mut kept: Vec<(DateEvidence, Timestamp)> = Vec::new();
        for row in answered {
            for words in &row.checks.no_final_exam {
                let mut there = kept.iter().map(|(words, _)| words);
                if in_force.calendar.final_exam_on.is_none()
                    && let Some(note) = self.says_none(store, row, words, false)?
                    && !self.sources.contains_key(&note.id)
                    && !there.any(|there| there.material_id == note.id)
                    && let Some(posted) = note.published_at
                {
                    let words = DateEvidence {
                        material_id: note.id,
                        title: note.title,
                        url: note.url,
                        ..words.clone()
                    };
                    kept.push((words, posted));
                }
            }
        }
        Ok(kept)
    }

    /// The material that has the words which gave `row` a date, or another one with the same text:
    /// an announcement that was posted again.
    fn holder_of(
        &self,
        store: &Store,
        row: &CalendarRow,
        words: &DateEvidence,
    ) -> Result<Option<Material>> {
        let there = || {
            let texts = self.texts.iter().filter(|(_, taken_out)| !taken_out);
            texts.map(|(text, _)| text)
        };
        let mut then = row.manifest.iter();
        let then = then.find(|entry| entry.material_id == words.material_id);
        let same = there().find(|text| text.material_id == words.material_id);
        let same =
            same.or_else(|| there().find(|text| then.is_some_and(|t| is_same_text(text, t))));
        same.map_or(Ok(None), |text| store.get_material(&text.material_id))
    }

    /// What a scan's proposal is made from: what is read, and the materials of the dates in force
    /// that this `card` keeps without them being read.
    pub fn made_from(&self, card: &Assembled) -> Vec<ManifestEntry> {
        let quoted = materials_of(card);
        let is_kept = |text: &&ManifestEntry| {
            let mut read = self.manifest.iter();
            quoted.contains(&*text.material_id)
                && !read.any(|entry| entry.material_id == text.material_id)
        };
        let kept = self.texts.iter().map(|(text, _)| text).filter(is_kept);
        self.manifest.iter().chain(kept).cloned().collect()
    }

    /// Whether the material still has the words that gave `row` a date, which isn't found now.
    /// (The scan doesn't find it in what it reads: then the words alone don't give it.)
    fn still_has(&self, store: &Store, row: &CalendarRow, words: &DateEvidence) -> Result<bool> {
        let id = &words.material_id;
        let then = row.manifest.iter().find(|entry| entry.material_id == *id);
        let is_then = |now| then.is_some_and(|then| is_same_text(now, then));
        let is_read = self.sources.contains_key(id) || self.manifest.iter().any(is_then);
        if row.origin == CalendarOrigin::Scan && is_read {
            return Ok(false);
        }
        self.has_words(store, row, words)
    }

    /// Whether the course still has the words of a material that gave `row` something, and the
    /// student hasn't taken that out.
    fn has_words(&self, store: &Store, row: &CalendarRow, words: &DateEvidence) -> Result<bool> {
        let id = &words.material_id;
        let then = row.manifest.iter().find(|entry| entry.material_id == *id);
        if then.is_some_and(|then| self.has_text(then)) {
            return Ok(true);
        }
        let mut texts = self.texts.iter();
        if !texts.any(|(text, taken_out)| text.material_id == *id && !taken_out) {
            return Ok(false);
        }
        // Another text, which can still have them.
        let parts = calendar_parts(&store.get_chunks(id, 0, None)?);
        Ok(find_quote(&parts, words.quote.as_deref().unwrap_or_default()).is_some())
    }
}

/// By which calendar the one `in_force` has no final exam, where a material said that there is none:
/// itself, or the last one before it that told so, with no day for the exam in force since. (The
/// student confirmed the dates, or accepted others.)
pub fn told_no_exam<'a>(
    in_force: &'a CalendarRow,
    answered: &'a [CalendarRow],
) -> Option<&'a CalendarRow> {
    let was_in_force = |row: &&CalendarRow| row.state == CalendarState::Superseded;
    let mut before: Vec<&CalendarRow> = answered.iter().filter(was_in_force).collect();
    before.sort_by_key(|row| Reverse((row.decided_at, row.id)));
    let mut without = iter::once(in_force)
        .chain(before)
        .take_while(|row| row.calendar.final_exam_on.is_none());
    without.find(|row| !row.checks.no_final_exam.is_empty())
}

/// Whether `found` gives only a part of what `row` told: one of its quoted days is missing, and
/// no day is another one (a first final exam aside). With `whatever_days`, also if a kind of its
/// dates is missing.
pub fn is_part_of(found: &Assembled, row: &CalendarRow, whatever_days: bool) -> bool {
    let (now, then) = (Told::by_scan(Some(found)), Told::by_row(row));
    let (days, kinds) = (now.days(), now.each().map(|(day, half, _)| (day.0, half)));
    let kinds: BTreeSet<(DateKind, u32)> = kinds.collect();
    let (news, _) = now.adds_to(&then.days(), None);
    let mut quoted = then
        .each()
        .filter(|(_, _, evidence)| evidence.iter().any(|e| e.quote.is_some()));
    quoted.any(|(day, half, _)| {
        !news && !days.contains(&day) || whatever_days && !kinds.contains(&(day.0, half))
    })
}

/// How the calendar counts the weeks at its first classes and its breaks.
fn counts_of(calendar: &CourseCalendar) -> Counts {
    let first = calendar.segments.iter().map(|half| {
        let count = (Some(half.first_week_number), None);
        ((DateKind::FirstClass, half.first_class, None), count)
    });
    let breaks = calendar.breaks.iter();
    let breaks = breaks.map(|b| {
        let day = (DateKind::BreakSpan, b.span.start, Some(b.span.end));
        (day, (None, Some(b.numbered)))
    });
    first.chain(breaks).collect()
}

/// Whether the numbered weeks that a scan read contradict `counts` of its days more than its own,
/// and more than its own the calendar `in_force` as it is: that can have another first class or
/// other breaks, with which they fit.
fn speaks_against(
    found: Option<&Assembled>,
    counts: &Counts,
    in_force: Option<&CourseCalendar>,
) -> bool {
    let Some(found) = found.filter(|_| !counts.is_empty()) else {
        return false;
    };
    let mut other = found.calendar.clone();
    for half in &mut other.segments {
        let day = (DateKind::FirstClass, half.first_class, None);
        if let Some((Some(number), _)) = counts.get(&day) {
            half.first_week_number = *number;
        }
    }
    for b in &mut other.breaks {
        let day = (DateKind::BreakSpan, b.span.start, Some(b.span.end));
        if let Some((_, Some(numbered))) = counts.get(&day) {
            b.numbered = *numbered;
        }
    }
    let in_force = in_force.filter(|calendar| !calendar.segments.is_empty());
    let mut others = iter::once(&other).chain(in_force);
    others.all(|other| found.said.prefers(&found.calendar, other))
}

/// Whether the calendar has this day.
fn has_day(calendar: &CourseCalendar, (kind, date, end): &Day) -> bool {
    let mut halves = calendar.segments.iter();
    let end = end.unwrap_or(*date);
    match kind {
        DateKind::FirstClass => halves.any(|half| half.first_class == *date),
        DateKind::LastClass => halves.any(|half| half.last_class == Some(*date)),
        DateKind::BreakSpan => {
            let mut breaks = calendar.breaks.iter();
            breaks.any(|b| b.span == DateSpan { start: *date, end })
        }
        // (The dates form doesn't know its first day.)
        DateKind::ExamPeriod => calendar.exam_period.is_some_and(|period| period.end == end),
        DateKind::FinalExam => calendar.final_exam_on == Some(*date),
        DateKind::WeekStart => false,
    }
}

/// Whether the calendar has a break with the same weekdays: "October 26-30" is the week from
/// October 24 to November 1.
fn has_week(calendar: &CourseCalendar, (kind, date, end): &Day) -> bool {
    let end = end.unwrap_or(*date);
    let week = DateSpan { start: *date, end };
    let mut breaks = calendar.breaks.iter();
    *kind == DateKind::BreakSpan && breaks.any(|b| has_the_same_weekdays(b.span, week))
}

fn has_the_same_weekdays(one: DateSpan, other: DateSpan) -> bool {
    let weekdays = |span: DateSpan| {
        let is_weekday = |day: &NaiveDate| !matches!(day.weekday(), Weekday::Sat | Weekday::Sun);
        let days = span
            .start
            .iter_days()
            .take_while(move |day| *day <= span.end);
        let mut days = days.filter(is_weekday);
        let first = days.next();
        first.map(|first| (first, days.last().unwrap_or(first)))
    };
    let week = weekdays(one);
    week.is_some() && week == weekdays(other)
}

/// The dates that the student `typed`, with a break as the materials (`found`) write it where the
/// weekdays are the same: the week from October 24 to November 1 is their October 26-30.
pub fn as_the_materials_write(typed: &CourseCalendar, found: &CourseCalendar) -> CourseCalendar {
    let mut typed = typed.clone();
    for own in &mut typed.breaks {
        let mut breaks = found.breaks.iter();
        if let Some(same) = breaks.find(|b| has_the_same_weekdays(b.span, own.span)) {
            own.span = same.span;
        }
    }
    typed
}

/// Whether the dates that the student `typed` have all that the materials give: the same classes
/// and breaks, and at most a last class or exams that `found` doesn't have. A class of the schedule
/// (`Assembled::class_days`) after the typed last one is something to tell.
pub fn has_all_of(
    typed: &CourseCalendar,
    found: &CourseCalendar,
    class_days: &[NaiveDate],
) -> bool {
    let goes_on = |day: &NaiveDate| {
        let mut halves = typed.segments.iter().rev();
        let half = halves.find(|half| half.first_class <= *day);
        half.and_then(|half| half.last_class)
            .is_some_and(|last| last < *day)
    };
    if class_days.iter().any(goes_on) {
        return false;
    }
    let mut typed = typed.clone();
    for (own, half) in typed.segments.iter_mut().zip(&found.segments) {
        own.last_class = own.last_class.filter(|_| half.last_class.is_some());
    }
    typed.exam_period = match (typed.exam_period, found.exam_period) {
        // (The dates form doesn't know their first day.)
        (Some(own), Some(exams)) if own.end == exams.end => Some(exams),
        (own, exams) => own.filter(|_| exams.is_some()),
    };
    found.same_dates(&typed)
}

/// The words that give each day.
fn by_day<'a>(
    days: impl Iterator<Item = (Day, u32, &'a [DateEvidence])>,
) -> BTreeMap<Day, Vec<&'a DateEvidence>> {
    let mut words: BTreeMap<Day, Vec<&DateEvidence>> = BTreeMap::new();
    for (day, _, evidence) in days {
        let quoted = evidence.iter().filter(|e| e.quote.is_some());
        words.entry(day).or_default().extend(quoted);
    }
    words
}

/// Whether a reading says a day again that the student was told next to another one for the same
/// date, and has decided about (`answered`): "December 8 after all", or the draft they turned down
/// is confirmed. It counts if a material says it that didn't when they decided (`had_said`): one
/// that none of these rows was made from, or that has another text since. The day in force is
/// none, nor is a final exam while none is in force (`says_an_exam_again`): it is so after two days
/// were told, and each reminder would ask. An announcement that only got its place after the answer
/// says nothing after it.
pub fn says_a_day_again(
    dates: &[ProposedDate],
    conflicts: &[CalendarConflict],
    manifest: &[ManifestEntry],
    in_force: Option<&CourseCalendar>,
    answered: &[CalendarRow],
) -> bool {
    let told = || answered.iter().map(Told::by_row);
    let mut between: BTreeSet<Day> = told().flat_map(|told| told.choices()).collect();
    // A half has one first class, one last one and one exam period: two proposals can each have
    // told another day for it.
    let mut only: BTreeMap<(DateKind, u32), BTreeSet<Day>> = BTreeMap::new();
    for (day, half, _) in told().flat_map(|told| told.each()) {
        if day.0 != DateKind::BreakSpan {
            only.entry((day.0, half)).or_default().insert(day);
        }
    }
    between.extend(only.into_values().filter(|days| days.len() > 1).flatten());
    let has_exam = in_force.is_some_and(|calendar| calendar.final_exam_on.is_some());
    let is_open = |day: &Day| {
        (day.0 != DateKind::FinalExam || has_exam)
            && between.contains(day)
            && !in_force.is_some_and(|calendar| has_day(calendar, day) || has_week(calendar, day))
    };
    let named = Told { dates, conflicts }.said();
    let mut named = named.into_iter().filter(|(day, _)| is_open(day));
    named.any(|(day, words)| {
        let is_new = |words: &&DateEvidence| {
            let id = &words.material_id;
            let now = manifest.iter().find(|entry| entry.material_id == *id);
            now.is_some_and(|now| !had_said(answered, &day, now))
        };
        words.iter().any(is_new)
    })
}
/// Days that the student has answered on another card than a row's, and that nothing says now but
/// announcements that had no place in that row.
#[derive(Clone, Debug, Default)]
pub struct SaidBefore(BTreeSet<Day>);

/// What of these dates was `SaidBefore` for `row`: the places of a reading go round, so an
/// announcement that was read for one of the `others` can be read again after this one.
pub fn said_before(
    dates: &[ProposedDate],
    conflicts: &[CalendarConflict],
    manifest: &[ManifestEntry],
    row: &CalendarRow,
    others: &[&CalendarRow],
) -> SaidBefore {
    let had_all = |then: &CalendarRow, day: &Day, words: &[&DateEvidence]| {
        Told::by_row(then).days().contains(day)
            && words.iter().all(|words| {
                let mut now = manifest.iter();
                let now = now.find(|entry| entry.material_id == words.material_id);
                now.is_some_and(|now| {
                    is_passed_over(row, now) && (has_read(then, now) || is_passed_over(then, now))
                })
            })
    };
    let said = Told { dates, conflicts }.said().into_iter();
    let said = said.filter(|(day, words)| {
        !words.is_empty() && others.iter().any(|then| had_all(then, day, words))
    });
    SaidBefore(said.map(|(day, _)| day).collect())
}

/// Whether the material had said this day when the student last decided with it in what was read
/// (`answered`, newest first): with the same text, or an earlier one that the row quotes for the
/// day. Or a row told the day, and passed the announcement over. One that was changed to another
/// day and back says it again, and so does a new announcement in the words of an older one. (A
/// file with the same text is the same file, uploaded again.)
fn had_said(answered: &[CalendarRow], day: &Day, now: &ManifestEntry) -> bool {
    // An AI's proposal can be newer than the scan's that waits beside it, and the scan's gets the
    // texts of each sync: what the AI read says nothing against it.
    let mut an_ai_read_another_day = false;
    for row in answered {
        let is_by_scan = row.origin == CalendarOrigin::Scan;
        match said_it(row, day, now) {
            Some(true) if is_by_scan || !an_ai_read_another_day => return true,
            Some(false) if is_by_scan => return false,
            Some(_) => an_ai_read_another_day = true,
            None => {}
        }
    }
    false
}

/// `had_said` for one row. Nothing, if the material wasn't read for it.
fn said_it(row: &CalendarRow, day: &Day, now: &ManifestEntry) -> Option<bool> {
    let days = Told::by_row(row).said();
    let mut words = days.get(day).into_iter().flatten();
    let is_note = is_announcement(&row.course_id, &now.material_id);
    let is_it = |then: &ManifestEntry| then.material_id == now.material_id;
    let mut read = row.read_for_it();
    if read.any(|then| is_same_text(then, now) && (is_it(then) || !is_note))
        || words.any(|words| words.material_id == now.material_id)
        || days.contains_key(day) && is_passed_over(row, now)
    {
        return Some(true);
    }
    row.read_for_it().any(is_it).then_some(false)
}

/// (By its id: it may be gone.)
pub(super) fn is_announcement(course_id: &str, material_id: &str) -> bool {
    let source = course_id.split_once("/course/").map(|(id, _)| id);
    let in_source = source.and_then(|source| material_id.strip_prefix(source));
    in_source.is_some_and(|rest| rest.starts_with("/announcement/"))
}

/// Whether `row` was made from this very material, with the text it has `now`. (Not from another
/// announcement in the same words: that says it again.)
fn has_read(row: &CalendarRow, now: &ManifestEntry) -> bool {
    has_entry(&row.manifest, now)
}

/// Whether `row` was made from this material, or from one with the same text.
fn is_made_from(row: &CalendarRow, text: &ManifestEntry) -> bool {
    let is_it =
        |then: &ManifestEntry| then.material_id == text.material_id || is_same_text(text, then);
    row.manifest.iter().any(is_it)
}

/// Whether the announcement was there with this text when `row` was made, and had no place.
fn is_passed_over(row: &CalendarRow, now: &ManifestEntry) -> bool {
    has_entry(&row.checks.passed_over, now)
}

fn has_entry(entries: &[ManifestEntry], now: &ManifestEntry) -> bool {
    let mut entries = entries.iter();
    entries.any(|then| then.material_id == now.material_id && is_same_text(then, now))
}

/// Whether a schedule counts a week in another way than the dates that were found, and no row
/// that the student has `answered` said so, nor was made from this text. (The dates can be the
/// ones in force.)
pub fn counts_other_weeks(
    not_shown: &[NotShown],
    manifest: &[ManifestEntry],
    answered: &[CalendarRow],
) -> bool {
    let is_new = |words: &DateEvidence| {
        let now = manifest.iter().find(|e| e.material_id == words.material_id);
        let mut read = answered.iter().flat_map(CalendarRow::read_for_it);
        now.is_some_and(|now| !read.any(|then| is_same_text(then, now)))
    };
    let said = |now: &NotShown| {
        let mut then = answered.iter().flat_map(|row| &row.checks.not_shown);
        then.any(|then| (then.code, then.date, then.week) == (now.code, now.date, now.week))
    };
    let mut misfits = not_shown
        .iter()
        .filter(|what| what.code == NotShownCode::WeekDoesNotFit);
    misfits.any(|what| what.evidence.iter().any(is_new) && !said(what))
}

/// Whether a reading of the dates `in_force` names another day to choose from, with words that
/// give it: one that this calendar doesn't have, and that no row of `told` told the student. For
/// a final exam, no row that they have `answered`.
pub fn names_another_day<'a>(
    dates: &[ProposedDate],
    conflicts: &[CalendarConflict],
    in_force: &CourseCalendar,
    told: impl IntoIterator<Item = &'a CalendarRow>,
    answered: &[CalendarRow],
) -> bool {
    let told = told.into_iter().flat_map(|row| Told::by_row(row).days());
    let mut told: BTreeSet<Day> = told.collect();
    let named = Told { dates, conflicts }.evidence();
    // (A first final exam is no news. One that moves is `CalendarRow::leaves_nothing_to_ask`'s,
    // but no calendar has the day while the materials give two.)
    let is_exam = |day: &Day| day.0 == DateKind::FinalExam;
    let exams = answered.iter().flat_map(|row| Told::by_row(row).days());
    told.extend(exams.filter(is_exam));
    let told_an_exam = told.iter().any(is_exam);
    let mut named = named
        .iter()
        .filter(|(day, words)| (told_an_exam || !is_exam(day)) && !words.is_empty());
    named.any(|(day, _)| !told.contains(day) && !has_day(in_force, day))
}

/// Whether an announcement says that there is no final exam (`none`) while the calendar `in_force`
/// has one, and hasn't said so on a proposal that the student has `answered`.
pub fn says_no_exam_first(
    none: &[DateEvidence],
    in_force: &CourseCalendar,
    answered: &[CalendarRow],
) -> bool {
    let is_told = |words: &DateEvidence| {
        let mut told = answered.iter().flat_map(|row| &row.checks.no_final_exam);
        told.any(|told| told.material_id == words.material_id)
    };
    in_force.final_exam_on.is_some() && none.iter().any(|words| !is_told(words))
}

/// Whether a scan that found `found` tells the same dates as the waiting `row`, from whatever
/// words: the calendar, and the other days of its dates to choose from. (What else is known
/// about them can change while the student looks at the card.)
pub fn is_the_same_proposal(row: &CalendarRow, found: &Assembled) -> bool {
    let of = |dates| Told {
        dates,
        conflicts: &[],
    };
    row.calendar == found.calendar && of(&row.dates).days() == of(&found.dates).days()
}

#[cfg(test)]
mod tests {
    use super::super::reading::tests::{inputs, scanned};
    use super::*;
    use crate::calendar::{CalendarBreak, legacy_calendar};
    use crate::model::Timestamp;
    use crate::store::CalendarState;
    use crate::term::BreakKind;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn span(start: &str, end: &str) -> DateSpan {
        DateSpan {
            start: day(start),
            end: day(end),
        }
    }

    fn with_break(week: DateSpan) -> CourseCalendar {
        let mut calendar = legacy_calendar(day("2026-09-08"), None);
        calendar.breaks.push(CalendarBreak {
            kind: BreakKind::ReadingWeek,
            span: week,
            numbered: false,
            label: String::new(),
        });
        calendar
    }

    #[test]
    fn two_weekends_are_not_the_same_week() {
        let weekend = span("2026-10-10", "2026-10-11");
        assert!(!has_the_same_weekdays(
            weekend,
            span("2026-10-17", "2026-10-18")
        ));
        let week = span("2026-10-10", "2026-10-18");
        assert!(has_the_same_weekdays(
            week,
            span("2026-10-12", "2026-10-16")
        ));
    }

    /// The same weekdays off are the same week; another one stays as it was typed.
    #[test]
    fn a_typed_week_is_written_as_the_materials_write_it() {
        let found = with_break(span("2026-10-26", "2026-10-30"));
        let written = |start: &str, end: &str| {
            let typed = with_break(span(start, end));
            as_the_materials_write(&typed, &found).breaks[0].span
        };
        let week = found.breaks[0].span;
        assert_eq!(written("2026-10-24", "2026-11-01"), week);
        assert_eq!(written("2026-10-26", "2026-11-01"), week);
        for (start, end) in [
            ("2026-10-26", "2026-10-29"),
            ("2026-10-24", "2026-11-02"),
            ("2026-11-02", "2026-11-06"),
            // A weekend has no weekday at all.
            ("2026-10-31", "2026-11-01"),
        ] {
            assert_eq!(written(start, end), span(start, end));
        }
    }

    /// Typed dates may have a last class and an end of the exams more than the materials, and
    /// nothing less.
    #[test]
    fn typed_dates_have_all_that_is_found() {
        let found = with_break(span("2026-10-26", "2026-10-30"));
        type Edit = fn(&mut CourseCalendar);
        let last: Edit = |c| c.segments[0].last_class = Some(day("2026-12-08"));
        let exams: Edit = |c| c.exam_period = Some(span("2026-12-10", "2026-12-22"));
        // As the dates form writes it: from the day after the last class on.
        let typed_exams: Edit = |c| c.exam_period = Some(span("2026-12-09", "2026-12-22"));
        let other_exams: Edit = |c| c.exam_period = Some(span("2026-12-10", "2026-12-21"));
        let other_last: Edit = |c| c.segments[0].last_class = Some(day("2026-12-03"));
        let first: Edit = |c| c.segments[0].first_class = day("2026-09-10");
        let number: Edit = |c| c.segments[0].first_week_number = 0;
        let no_break: Edit = |c| c.breaks.clear();
        let with = |edits: &[Edit]| {
            let mut calendar = found.clone();
            edits.iter().for_each(|edit| edit(&mut calendar));
            calendar
        };
        let cases: &[(&[Edit], &[Edit], bool)] = &[
            (&[], &[], true),
            (&[last], &[], true),
            (&[last, typed_exams], &[], true),
            (&[last, typed_exams], &[last], true),
            (&[last, typed_exams], &[exams], true),
            (&[last, typed_exams], &[last, exams], true),
            (&[last, other_exams], &[exams], false),
            (&[last], &[exams], false),
            (&[], &[last], false),
            (&[other_last], &[last], false),
            (&[first], &[], false),
            (&[number], &[], false),
            // Classes in the typed week, and a week off that wasn't typed.
            (&[], &[no_break], false),
            (&[no_break], &[], false),
        ];
        for (at, (typed, materials, expected)) in cases.iter().enumerate() {
            assert_eq!(
                has_all_of(&with(typed), &with(materials), &[]),
                *expected,
                "{at}"
            );
        }
        // A class after the typed last one is something new. (None in the second half's winter.)
        let has_all = |days: &[&str]| {
            let days: Vec<NaiveDate> = days.iter().map(|on| day(on)).collect();
            has_all_of(&with(&[last]), &with(&[]), &days)
        };
        assert!(has_all(&["2026-09-08", "2026-12-08"]));
        assert!(!has_all(&["2026-12-08", "2026-12-15"]));
        assert!(has_all_of(&with(&[]), &with(&[]), &[day("2026-12-15")]));
    }

    /// The last day of classes on the `d`th of December, as these materials say it.
    fn last_class(d: u32, said_by: &[&str]) -> ProposedDate {
        let words = |id: &&str| DateEvidence {
            material_id: id.to_string(),
            title: "News".into(),
            locator: None,
            quote: Some("The last day of classes".into()),
            url: None,
            derived: false,
        };
        ProposedDate {
            kind: DateKind::LastClass,
            segment: 0,
            date: NaiveDate::from_ymd_opt(2026, 12, d).unwrap(),
            end: None,
            label: "Last class".into(),
            evidence: said_by.iter().map(words).collect(),
            alternatives: Vec::new(),
            week: None,
            break_kind: None,
            numbered: None,
            from_institution: false,
        }
    }

    /// The materials that were read, each with a text of its own.
    fn read(ids: &[&str]) -> Vec<ManifestEntry> {
        let entry = |id: &&str| ManifestEntry {
            material_id: id.to_string(),
            content_hash: Some(format!("text of {id}")),
            chunk_ords: vec![0],
        };
        ids.iter().map(entry).collect()
    }

    /// A card the student has dismissed.
    fn answered(told: ProposedDate, ids: &[&str]) -> CalendarRow {
        CalendarRow {
            id: 1,
            course_id: "c1".into(),
            origin: CalendarOrigin::Scan,
            state: CalendarState::Dismissed,
            calendar: CourseCalendar {
                segments: Vec::new(),
                breaks: Vec::new(),
                exam_period: None,
                final_exam_on: None,
                weeks: Vec::new(),
            },
            dates: vec![told],
            checks: Default::default(),
            manifest: read(ids),
            fingerprint: String::new(),
            provenance: None,
            created_at: Timestamp::UNIX_EPOCH,
            decided_at: Some(Timestamp::UNIX_EPOCH),
        }
    }

    /// A card keeps the announcements that had a text and no place. Not a document, nor one that
    /// the student has taken out: what that one says is news once they put it back.
    #[test]
    fn a_card_keeps_the_announcements_without_a_place() {
        let note = |n: &str| format!("canvas:demo.edu/announcement/{n}");
        let ids = ["read", "waits", "empty", "taken_out"].map(note);
        let of = |id: &str, text: Option<&str>| ManifestEntry {
            material_id: id.to_string(),
            content_hash: text.map(Into::into),
            chunk_ords: Vec::new(),
        };
        let mut inputs = inputs(&[], "2026-10-01");
        inputs.course_id = "canvas:demo.edu/course/101".into();
        inputs.manifest = vec![of(&ids[0], Some("a"))];
        inputs.texts = vec![
            (of(&ids[0], Some("a")), false),
            (of(&ids[1], Some("b")), false),
            (of(&ids[2], None), false),
            (of(&ids[3], Some("c")), true),
            (of("canvas:demo.edu/file/1", Some("d")), false),
        ];
        let mut card = scanned("Classes begin Tuesday, September 8, 2026.");
        card.dates = vec![last_class(8, &[&ids[0]])];
        assert_eq!(inputs.passed_over(&card), [of(&ids[1], Some("b"))]);
        assert_eq!(inputs.made_from(&card), inputs.manifest);
        // One that gives a date of the card and isn't read is one of those it is made from, but
        // it wasn't read for it.
        let file = of("canvas:demo.edu/file/1", Some("d"));
        card.dates[0].evidence = last_class(8, &[&ids[1], &file.material_id]).evidence;
        let (note, read) = (of(&ids[1], Some("b")), inputs.manifest[0].clone());
        assert_eq!(inputs.passed_over(&card), [note.clone(), file.clone()]);
        assert_eq!(inputs.made_from(&card), [read.clone(), note, file]);
        let mut row = answered(card.dates[0].clone(), &[]);
        row.manifest = inputs.made_from(&card);
        row.checks.passed_over = inputs.passed_over(&card);
        assert_eq!(row.read_for_it().collect::<Vec<_>>(), [&read]);
        assert!(inputs.reads_the_same_as(&row));
    }

    /// What an answered card knew of each announcement: read, or there without a place.
    fn card(id: i64, told: u32, read_for_it: &[&str], passed_over: &[&str]) -> CalendarRow {
        let mut row = answered(last_class(told, &read_for_it[1..]), read_for_it);
        row.id = id;
        row.checks.passed_over = read(passed_over);
        row
    }

    /// A day was said before if an earlier answer was about it, and nothing says it now but
    /// announcements which that one knew and which had no place in the later card.
    #[test]
    fn an_announcement_that_comes_back_says_nothing_new() {
        let first = card(1, 8, &["outline", "note"], &["old"]);
        let second = card(2, 4, &["outline", "other"], &["old", "note"]);
        let is_said = |d: u32, said_by: &[&str], first: &CalendarRow, second: &CalendarRow| {
            let manifest = read(&["outline", "old", "note", "new"]);
            let dates = [last_class(d, said_by)];
            !said_before(&dates, &[], &manifest, second, &[first])
                .0
                .is_empty()
        };
        assert!(is_said(8, &["note"], &first, &second));
        assert!(is_said(8, &["old", "note"], &first, &second));
        // Nobody was told this day.
        assert!(!is_said(10, &["note"], &first, &second));
        // Another announcement says it, a document does, or no material.
        assert!(!is_said(8, &["note", "new"], &first, &second));
        assert!(!is_said(8, &["outline"], &first, &second));
        assert!(!is_said(8, &[], &first, &second));
        // The later card read it with another text, or it wasn't there: it is posted again.
        for without in [&[][..], &["old"]] {
            let second = card(2, 4, &["outline", "other"], without);
            assert!(!is_said(8, &["note"], &first, &second));
        }
        // It was changed after the first answer, to say this day.
        let mut changed = first.clone();
        changed.manifest[1].content_hash = Some("another text".into());
        assert!(!is_said(8, &["note"], &changed, &second));
    }

    /// The same for an option of a question: an announcement that had no place said a day that
    /// the card told, while it has the same text.
    #[test]
    fn an_announcement_without_a_place_had_said_what_the_card_told() {
        let rows = [card(1, 8, &["outline", "note"], &["old"])];
        let day = |d| (DateKind::LastClass, last_class(d, &[]).date, None);
        let entry = |id| read(&[id]).remove(0);
        assert!(had_said(&rows, &day(8), &entry("note")));
        assert!(had_said(&rows, &day(8), &entry("old")));
        assert!(!had_said(&rows, &day(8), &entry("new")));
        assert!(!had_said(&rows, &day(4), &entry("old")));
        let edited = ManifestEntry {
            content_hash: Some("another text".into()),
            ..entry("old")
        };
        assert!(!had_said(&rows, &day(8), &edited));
    }

    /// What counts is the last answer that the material was read for. A new announcement with the
    /// text of an older one says the day itself; a file is the same one, uploaded again.
    #[test]
    fn a_material_said_a_day_when_it_was_last_read() {
        let note = |n: &str| format!("canvas:demo.edu/announcement/{n}");
        let (one, new) = (note("1"), note("2"));
        let text = |id: &str, text: &str| ManifestEntry {
            content_hash: Some(text.into()),
            ..read(&[id]).remove(0)
        };
        let told = |id: i64, day: u32, with: ManifestEntry| {
            let words = [with.material_id.as_str()];
            let mut row = answered(last_class(day, &words), &words);
            (row.id, row.course_id) = (id, "canvas:demo.edu/course/101".into());
            row.manifest = vec![with];
            row
        };
        let day = |d| (DateKind::LastClass, last_class(d, &[]).date, None);
        let first = told(1, 10, text(&one, "a"));
        let second = told(2, 4, text(&one, "b"));
        assert!(had_said(
            std::slice::from_ref(&first),
            &day(10),
            &text(&one, "a")
        ));
        // Other words for the same day.
        assert!(had_said(
            std::slice::from_ref(&first),
            &day(10),
            &text(&one, "c")
        ));
        // It went to another day, and goes back.
        let rows = [second, first.clone()];
        assert!(!had_said(&rows, &day(10), &text(&one, "a")));
        assert!(!had_said(&rows, &day(10), &text(&one, "c")));
        assert!(had_said(&rows, &day(4), &text(&one, "c")));
        // An answer that it wasn't read for doesn't count.
        let other = told(3, 4, text(&note("3"), "d"));
        assert!(had_said(
            &[other, first.clone()],
            &day(10),
            &text(&one, "c")
        ));
        // An AI read an earlier text, and its proposal waited beside the scan's. Nothing but an
        // AI's own is older than it.
        let by = |origin, row: &CalendarRow| CalendarRow {
            origin,
            ..row.clone()
        };
        let (scan, ai) = (CalendarOrigin::Scan, CalendarOrigin::Ai);
        for (then, last, said) in [(scan, ai, true), (ai, ai, false), (ai, scan, false)] {
            let rows = [by(last, &rows[0]), by(then, &first)];
            let has = had_said(&rows, &day(10), &text(&one, "a"));
            assert_eq!(has, said, "{then:?} {last:?}");
        }
        // The same text under another id.
        assert!(!had_said(&[first], &day(10), &text(&new, "a")));
        let file = told(1, 10, text("canvas:demo.edu/file/1", "a"));
        let again = text("canvas:demo.edu/file/2", "a");
        assert!(had_said(&[file], &day(10), &again));
    }
}
