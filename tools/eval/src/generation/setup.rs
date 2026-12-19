//! A case as a student's PageLamp: a fresh data folder, the course folders on disk, the
//! deadlines in a calendar feed on this computer, both added and synced by the facade, and what
//! the student set. It all goes with the value.

use std::io::{Cursor, Write as _};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime, Offset, TimeDelta, TimeZone, Utc};
use pagelamp_app::ai::{
    EstimateRequest, ExplainOptions, OutputLanguage, StudyPlanRequest, WeeklyNoteOptions, prompts,
};
use pagelamp_app::{App, BreakInput, CourseDatesInput, SyncRequest};
use pagelamp_core::ai::{Destination, MaterialSharing};
use pagelamp_core::ai_gate::{
    AnswerLanguage, ContextBudget, GateError, PlanScope, StudentNote, assemble_in, note_context,
    plan_context, week_context_including,
};
use pagelamp_core::model::{AiPolicy, StudyPlan, StudyPlanItem};
use pagelamp_core::secrets::{MemorySecrets, SecretBackend};
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;
use tempfile::TempDir;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::Feature;
use super::case::{Case, Course, Dates};
use super::record::{CourseFact, Due, Facts, HOURS_PER_WEEK};
use crate::key::{EvalKey, EvalSecrets};

/// Characters of course text an explanation in the cloud may carry (`pagelamp_app::ai::estimate`
/// keeps it to itself; a test compares what is built here with what a server got).
const EXPLANATION_CHARS: usize = 200_000;
/// Days a plan covers when the student doesn't say.
const PLAN_DAYS: u32 = 14;

/// A case in a data folder of its own.
pub struct Ready {
    pub app: App,
    /// Its courses as PageLamp has them.
    pub courses: Vec<CourseFact>,
    pub today: NaiveDate,
    folder_source: String,
    _temp: TempDir,
}

/// The key for the model, and in memory what the case's own sources store (the feed's address).
struct CaseSecrets {
    model: EvalSecrets,
    sources: MemorySecrets,
}

impl SecretBackend for CaseSecrets {
    fn get(&self, account: &str) -> pagelamp_core::Result<Option<String>> {
        match self.model.get(account)? {
            Some(key) => Ok(Some(key)),
            None => self.sources.get(account),
        }
    }

    fn set(&self, account: &str, secret: &str) -> pagelamp_core::Result<()> {
        if account.starts_with("llm:") {
            return self.model.set(account, secret);
        }
        self.sources.set(account, secret)
    }

    fn delete(&self, account: &str) -> pagelamp_core::Result<()> {
        self.sources.delete(account)
    }
}

impl Ready {
    pub async fn prepare(case: &Case, key: Arc<EvalKey>) -> Result<Ready> {
        let temp = tempfile::Builder::new()
            .prefix("pagelamp-eval-")
            .tempdir()
            .context("could not make a temporary folder")?;
        let secrets = Arc::new(CaseSecrets {
            model: EvalSecrets(key),
            sources: MemorySecrets::new(),
        });
        let app = App::open_at_with_secrets(temp.path().join("data"), secrets)?;
        let today = AsOf::now_local().today;
        let root = temp.path().join("Courses");
        for course in &case.given.courses {
            write_course(&root.join(course.folder()), course, today)?;
        }
        let folder = app.add_folder_source(&root, None, None)?;
        sync(&app, &folder.id, case).await?;
        if !case.given.deadlines.is_empty() {
            let server = MockServer::start().await;
            let feed = ResponseTemplate::new(200).set_body_raw(feed(case, today), "text/calendar");
            Mock::given(method("GET"))
                .respond_with(feed)
                .mount(&server)
                .await;
            let url = format!("{}/feed.ics", server.uri());
            let source = app.add_ical_source(&url, None).await?;
            sync(&app, &source.id, case).await?;
        }
        let courses = case
            .given
            .courses
            .iter()
            .map(|course| CourseFact {
                code: course.code.clone(),
                name: course.name.clone(),
                id: format!("{}/course/{}", folder.id, course.folder()),
            })
            .collect();
        let ready = Ready {
            app,
            courses,
            today,
            folder_source: folder.id,
            _temp: temp,
        };
        ready.settings(case)?;
        Ok(ready)
    }

    /// What the student set: dates, policies, hidden courses, the plan they have already.
    fn settings(&self, case: &Case) -> Result<()> {
        let app = &self.app;
        for (course, fact) in case.given.courses.iter().zip(&self.courses) {
            if let Some(dates) = confirmed_dates(course, self.today) {
                app.set_course_dates(&fact.id, Some(dates))?;
            }
            if course.no_ai {
                app.set_course_policy(&fact.id, AiPolicy::Prohibited, None)?;
            }
            if course.ai_turned_off {
                app.set_course_ai_access(&fact.id, false)?;
            }
            if course.sharing != MaterialSharing::Unanswered {
                app.set_course_material_sharing(&fact.id, course.sharing)?;
            }
            if course.hidden {
                app.set_course_hidden(&fact.id, true)?;
            }
        }
        if case.given.ask.in_the_course_s_language {
            app.set_ai_output_language(OutputLanguage::Course)?;
        }
        let planned = &case.given.planned;
        if let (Some(first), Some(last)) = (
            planned.iter().map(|p| p.in_days).min(),
            planned.iter().map(|p| p.in_days).max(),
        ) {
            let items = planned
                .iter()
                .map(|item| StudyPlanItem {
                    date: self.today + TimeDelta::days(item.in_days),
                    course_id: self.id_of(&item.course),
                    title: item.title.clone(),
                    description: None,
                    material_ids: Vec::new(),
                    minutes: Some(45),
                    done: item.done,
                })
                .collect();
            Store::open(&app.db_path())?.save_study_plan(&StudyPlan {
                horizon_start: self.today + TimeDelta::days(first.min(0)),
                horizon_end: self.today + TimeDelta::days(last.max(0)),
                items,
                notes: None,
            })?;
        }
        Ok(())
    }

    fn id_of(&self, code: &str) -> Option<String> {
        let course = self.courses.iter().find(|c| c.code == code)?;
        Some(course.id.clone())
    }

    /// The code of the course with PageLamp's `id`.
    pub fn code_of(&self, id: &str) -> Option<String> {
        let course = self.courses.iter().find(|c| c.id == id)?;
        Some(course.code.clone())
    }

    /// The id of the material that `file` of `course` became.
    fn material(&self, course: &str, file: &str) -> Option<String> {
        let fact = self.courses.iter().find(|c| c.code == course)?;
        Some(format!(
            "{}/file/{} {}/{file}",
            self.folder_source, fact.code, fact.name
        ))
    }

    // ----- the student's request ------------------------------------------------------------------

    pub fn explain_options(&self, case: &Case) -> ExplainOptions {
        let ask = &case.given.ask;
        ExplainOptions {
            include: ask
                .include
                .iter()
                .filter_map(|file| self.material(case.asked_course(), file))
                .collect(),
            ui_language: ask.ui_language.clone(),
            override_budget: false,
        }
    }

    /// The course an explanation is about, by its id.
    pub fn asked_course(&self, case: &Case) -> String {
        self.id_of(case.asked_course()).unwrap_or_default()
    }

    pub fn plan_request(&self, case: &Case) -> StudyPlanRequest {
        let ask = &case.given.ask;
        StudyPlanRequest {
            horizon_days: ask.days,
            hours_per_week: ask.hours_per_week,
            days_off: ask.days_off.clone(),
            courses: self.plan_courses(case),
            note: ask.focus.clone(),
            ui_language: ask.ui_language.clone(),
            override_budget: false,
        }
    }

    fn plan_courses(&self, case: &Case) -> Vec<String> {
        let wanted = &case.given.ask.courses;
        wanted.iter().filter_map(|code| self.id_of(code)).collect()
    }

    pub fn note_options(&self, case: &Case) -> WeeklyNoteOptions {
        WeeklyNoteOptions {
            ui_language: case.given.ask.ui_language.clone(),
            ..WeeklyNoteOptions::default()
        }
    }

    pub fn estimate_request(&self, case: &Case) -> EstimateRequest {
        match case.feature {
            Feature::Explanation => EstimateRequest::WeeklyExplanation {
                course: self.asked_course(case),
                week: case.given.ask.week,
                include: self.explain_options(case).include,
            },
            Feature::Plan => EstimateRequest::StudyPlan {
                horizon_days: case.given.ask.days,
                courses: self.plan_courses(case),
                note: case.given.ask.focus.clone(),
            },
            Feature::Note => EstimateRequest::WeeklyNote,
        }
    }

    // ----- what is known --------------------------------------------------------------------------

    /// The case as it is today, with the prompt PageLamp builds for it now.
    pub fn facts(&self, case: &Case) -> Result<Facts> {
        let (instructions, sent) = self.prompt(case)?.unwrap_or_default();
        Ok(Facts {
            today: self.today,
            utc_offset_minutes: Local::now().offset().fix().local_minus_utc() / 60,
            courses: self.courses.clone(),
            deadlines: case
                .given
                .deadlines
                .iter()
                .map(|deadline| Due {
                    course: deadline.course.clone(),
                    title: deadline.title.clone(),
                    date: self.today + TimeDelta::days(deadline.in_days),
                    time: deadline.at,
                })
                .collect(),
            instructions,
            sent,
        })
    }

    /// The instructions and the course data of the case's prompt, built by the gate as the
    /// facade does it; `None` when it sends nothing.
    fn prompt(&self, case: &Case) -> Result<Option<(String, String)>> {
        let store = Store::open(&self.app.db_path())?;
        let at = AsOf::now_local();
        let ask = &case.given.ask;
        let ui = match ask.ui_language.as_deref() {
            Some("zh-CN") => AnswerLanguage::SimplifiedChinese,
            _ => AnswerLanguage::English,
        };
        let (template, context, note, language) = match case.feature {
            Feature::Explanation => (
                prompts::WEEKLY_EXPLANATION,
                week_context_including(
                    &store,
                    &self.asked_course(case),
                    ask.week,
                    at,
                    Destination::Cloud,
                    ContextBudget {
                        max_chars: EXPLANATION_CHARS,
                    },
                    &self.explain_options(case).include,
                ),
                None,
                Some(if ask.in_the_course_s_language {
                    AnswerLanguage::CourseLanguage
                } else {
                    ui
                }),
            ),
            Feature::Plan => {
                let scope = PlanScope {
                    courses: self.plan_courses(case),
                    horizon_days: ask.days.unwrap_or(PLAN_DAYS),
                    hours_per_week: ask.hours_per_week.unwrap_or(HOURS_PER_WEEK),
                    days_off: ask.days_off.iter().map(|day| day.weekday()).collect(),
                    // As for a model in the cloud, like the explanations above.
                    small_window: false,
                };
                let note = ask.focus.as_deref().and_then(StudentNote::new);
                let context = plan_context(&store, &scope, at);
                (prompts::STUDY_PLAN, context, note, Some(ui))
            }
            Feature::Note => {
                let context = note_context(&store, at);
                (prompts::WEEKLY_NOTE, context, None, Some(ui))
            }
        };
        let context = match context {
            Ok(context) if !context.is_empty() => context,
            Ok(_) | Err(GateError::Blocked(_)) => return Ok(None),
            Err(GateError::Store(err)) => return Err(err.into()),
        };
        let prompt = assemble_in(template, &context, note.as_ref(), language);
        Ok(Some((
            prompt.instructions().to_string(),
            prompt.user_text().to_string(),
        )))
    }
}

async fn sync(app: &App, source: &str, case: &Case) -> Result<()> {
    let result = app
        .sync_source(source, SyncRequest::default(), |_| {})
        .await?;
    if !result.ok {
        bail!("{}: the sync failed", case.name());
    }
    if let Some(warning) = result.warnings.first() {
        bail!("{}: the sync warned: {warning}", case.name());
    }
    Ok(())
}

/// The dates the student confirmed for `course`, if any.
fn confirmed_dates(course: &Course, today: NaiveDate) -> Option<CourseDatesInput> {
    let monday = today - TimeDelta::days(i64::from(today.weekday().num_days_from_monday()));
    let (first, last, exams_end) = match (course.week, course.dates) {
        (Some(week), _) => {
            let start = monday - TimeDelta::weeks(i64::from(week) - 1);
            // Breaks before this week aren't counted as weeks.
            let pauses = course.breaks.iter().filter(|b| b.start < 0).count();
            let start = start - TimeDelta::weeks(i64::try_from(pauses).unwrap_or(0));
            let all = i64::from(course.weeks) + i64::try_from(course.breaks.len()).unwrap_or(0);
            let end = start + TimeDelta::weeks(all) - TimeDelta::days(3);
            (Some(start), Some(end), None)
        }
        (None, Some(dates)) => {
            let day = |days: Option<i64>| days.map(|d| today + TimeDelta::days(d));
            (
                day(dates.first_class),
                day(dates.last_class),
                day(dates.exams_end),
            )
        }
        (None, None) => return None,
    };
    Some(CourseDatesInput {
        first_class: first,
        first_week_number: None,
        last_class: last,
        exams_end,
        breaks: course
            .breaks
            .iter()
            .map(|b| BreakInput {
                kind: b.kind,
                start: monday + TimeDelta::days(b.start),
                end: monday + TimeDelta::days(b.end),
                numbered: false,
                label: None,
            })
            .collect(),
        second_segment: None,
    })
}

// ----- the files ----------------------------------------------------------------------------------

fn write_course(folder: &Path, course: &Course, today: NaiveDate) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    if let Some(dates) = course.folder_dates {
        std::fs::write(folder.join("course.toml"), course_toml(dates, today))?;
    }
    for (name, text) in &course.files {
        let mut text = text.clone();
        if let Some(&characters) = course.padded.get(name) {
            text.push_str("\n\n");
            text.push_str(&padding(characters));
        }
        let content = if name.ends_with(".pptx") {
            slides(&text)?
        } else {
            text.into_bytes()
        };
        let posted = today + TimeDelta::days(course.posted.get(name).copied().unwrap_or(-3));
        write_dated(&folder.join(name), &content, posted)?;
    }
    Ok(())
}

fn course_toml(dates: Dates, today: NaiveDate) -> String {
    let line = |name: &str, days: Option<i64>| {
        days.map(|days| format!("{name} = {}\n", today + TimeDelta::days(days)))
            .unwrap_or_default()
    };
    line("term_start", dates.first_class) + &line("term_end", dates.last_class)
}

/// Plain sentences about nothing, each with a number of its own so that no two are the same.
fn padding(characters: usize) -> String {
    let mut out = String::with_capacity(characters + 100);
    for index in 1.. {
        if out.len() >= characters {
            break;
        }
        out.push_str(&format!(
            "Margin remark {index} repeats what was said in class and adds nothing to it. "
        ));
        if index % 6 == 0 {
            out.push_str("\n\n");
        }
    }
    out
}

/// Write a file posted at noon (UTC) on `posted`: PageLamp takes a folder file's modification
/// time as its posting day.
fn write_dated(path: &Path, content: &[u8], posted: NaiveDate) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    let noon = NaiveTime::from_hms_opt(12, 0, 0).expect("noon");
    let seconds = u64::try_from(posted.and_time(noon).and_utc().timestamp()).unwrap_or(0);
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))?;
    Ok(())
}

/// A PowerPoint file with only what PageLamp reads of one: the slides, in order, and their text.
/// A line of three dashes starts the next slide; its lines are its paragraphs.
fn slides(text: &str) -> Result<Vec<u8>> {
    const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const SHOW: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
    const LINKS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let escape = |line: &str| {
        line.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut file = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut part = |name: &str, xml: &str| -> Result<()> {
        file.start_file(name, zip::write::SimpleFileOptions::default())?;
        file.write_all(xml.as_bytes())?;
        Ok(())
    };
    part(
        "_rels/.rels",
        &format!(
            "<Relationships xmlns=\"{LINKS}\"><Relationship Id=\"r1\" \
             Type=\"{OFFICE}/officeDocument\" Target=\"ppt/presentation.xml\"/></Relationships>"
        ),
    )?;
    let (mut ids, mut links) = (String::new(), String::new());
    for (index, slide) in text.trim().split("\n---\n").enumerate() {
        let number = index + 1;
        let paragraphs: String = slide
            .lines()
            .map(|line| format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>", escape(line)))
            .collect();
        part(
            &format!("ppt/slides/slide{number}.xml"),
            &format!(
                "<p:sld xmlns:p=\"{SHOW}\" xmlns:a=\"{DRAWING}\"><p:cSld><p:spTree><p:sp>\
                 <p:txBody>{paragraphs}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>"
            ),
        )?;
        ids.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"s{number}\"/>",
            255 + number
        ));
        links.push_str(&format!(
            "<Relationship Id=\"s{number}\" Type=\"{OFFICE}/slide\" \
             Target=\"slides/slide{number}.xml\"/>"
        ));
    }
    part(
        "ppt/presentation.xml",
        &format!(
            "<p:presentation xmlns:p=\"{SHOW}\" xmlns:r=\"{OFFICE}\"><p:sldIdLst>{ids}\
             </p:sldIdLst></p:presentation>"
        ),
    )?;
    part(
        "ppt/_rels/presentation.xml.rels",
        &format!("<Relationships xmlns=\"{LINKS}\">{links}</Relationships>"),
    )?;
    Ok(file.finish()?.into_inner())
}

// ----- the feed -----------------------------------------------------------------------------------

/// The case's deadlines as a learning platform's calendar feed gives them: in UTC, the course in
/// brackets behind the title.
fn feed(case: &Case, today: NaiveDate) -> String {
    let mut out = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//Feed//EN\r\n");
    let escape = |text: &str| {
        text.replace('\\', "\\\\")
            .replace(';', "\\;")
            .replace(',', "\\,")
    };
    for (index, deadline) in case.given.deadlines.iter().enumerate() {
        let day = today + TimeDelta::days(deadline.in_days);
        let due = in_utc(day, deadline.at).format("%Y%m%dT%H%M%SZ");
        out.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:event-{index}\r\nDTSTAMP:{due}\r\nDTSTART:{due}\r\nDTEND:{due}\r\n\
             SUMMARY:{} [{}]\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\n",
            escape(&deadline.title),
            deadline.course,
            escape(&deadline.about),
        ));
    }
    out.push_str("END:VCALENDAR\r\n");
    out
}

/// The student's own `time` on `day`, as an instant.
fn in_utc(day: NaiveDate, time: NaiveTime) -> DateTime<Utc> {
    let wanted = day.and_time(time);
    // Twice a year an hour is missing or double.
    Local
        .from_local_datetime(&wanted)
        .earliest()
        .map_or_else(|| wanted.and_utc(), |local| local.with_timezone(&Utc))
}
