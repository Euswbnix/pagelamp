//! The weekly digest (v0.3; design §5.3): what the student should know this week, with no model.
//! Reminders and the "weekly digest" notification are built from it; notification text uses
//! titles and codes only, never material text.
//!
//! Per visible, not removed course: for an active one (lifecycle `is_active`, calendar design
//! §8.1) the default week and its materials (count and titles); for every one, whatever its
//! lifecycle, the deadlines of the next 7 days that aren't done (an inactive course without any is
//! left out). Then those no course is linked to. Together they are what the digest's reminder
//! counts (`reminders::schedule`): deadlines only, no lecture or other calendar entry.
//! Plus the study plans' progress (`progress`): last week's items done and planned, and today's
//! items of the latest one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::progress::plan_progress;
use super::{AsOf, Deadline, SessionLends, deadlines, list_courses, week_materials_with};
use crate::Result;
use crate::lifecycle::is_active;
use crate::model::{BreakKind, Confidence, CoursePhase, StudyPlanItem, Timestamp};
use crate::store::Store;

/// Days ahead whose deadlines are in the digest.
pub const DIGEST_DEADLINE_DAYS: u32 = 7;
/// Material titles listed per course (the count covers the rest).
pub const DIGEST_MAX_TITLES: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct WeeklyDigest {
    pub generated_at: Timestamp,
    pub courses: Vec<DigestCourse>,
    /// Those of the same days that no course is linked to (a calendar's "Eye exam"), soonest
    /// first.
    pub unlinked_deadlines: Vec<Deadline>,
    /// `None` when there is no saved study plan.
    pub plan: Option<DigestPlan>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DigestCourse {
    pub course_id: String,
    pub code: Option<String>,
    pub name: String,
    /// Active this week (lifecycle `is_active`): only then are `week` and the materials set.
    pub active: bool,
    /// The course's default week (`CourseTimeline::default_week`).
    pub week: Option<u32>,
    pub confidence: Confidence,
    /// The phase line ("Reading week — catch up", "Exams (after week 12)"): the phase, and
    /// during a break its kind. Codes only; UIs word them.
    pub phase: CoursePhase,
    pub current_break_kind: Option<BreakKind>,
    /// During the exam period: the last teaching week.
    pub last_teaching_week: Option<u32>,
    /// This week's materials.
    pub material_count: u32,
    /// The first `DIGEST_MAX_TITLES` of them.
    pub material_titles: Vec<String>,
    /// Due in the next `DIGEST_DEADLINE_DAYS` days and not done, soonest first.
    pub deadlines: Vec<Deadline>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DigestPlan {
    /// Items of the last 7 days (today excluded), and how many are done.
    pub last_week_planned: u32,
    pub last_week_done: u32,
    pub today: Vec<StudyPlanItem>,
}

/// The digest for `at` (visible, not removed courses only).
pub fn weekly_digest(store: &Store, at: AsOf) -> Result<WeeklyDigest> {
    let mut courses = Vec::new();
    // What the sessions lend, worked out once for every course.
    let lends = SessionLends::load(store, at, false, None)?;
    let mut open = deadlines(store, None, DIGEST_DEADLINE_DAYS, 0, false, at)?;
    open.retain(|d| d.event.kind.is_deadline() && d.is_open());
    let (linked, unlinked_deadlines): (Vec<Deadline>, Vec<Deadline>) =
        open.into_iter().partition(|d| d.event.course_id.is_some());
    for summary in list_courses(store, false, at)? {
        let course = &summary.course;
        let of_course = |d: &&Deadline| d.event.course_id.as_ref() == Some(&course.id);
        let upcoming: Vec<Deadline> = linked.iter().filter(of_course).cloned().collect();
        let active = is_active(&summary.lifecycle, at.today);
        if !active && upcoming.is_empty() {
            continue;
        }
        let mut entry = DigestCourse {
            course_id: course.id.clone(),
            code: course.code.clone(),
            name: course.name.clone(),
            active,
            week: None,
            confidence: summary.timeline.confidence,
            phase: summary.timeline.phase,
            current_break_kind: summary.timeline.current_break_kind,
            last_teaching_week: summary.timeline.last_teaching_week,
            material_count: 0,
            material_titles: Vec::new(),
            deadlines: upcoming,
        };
        if active {
            let week = week_materials_with(store, &course.id, None, false, at, Some(&lends))?;
            entry.week = week.week;
            entry.confidence = week.timeline.confidence;
            entry.material_count = u32::try_from(week.materials.len()).unwrap_or(u32::MAX);
            entry.material_titles = week
                .materials
                .iter()
                .take(DIGEST_MAX_TITLES)
                .map(|m| m.title.clone())
                .collect();
        }
        courses.push(entry);
    }
    // Hidden courses' items left out, like the hidden courses themselves.
    let plan = match store.latest_visible_study_plan()? {
        Some(stored) => {
            let last_week = plan_progress(store, at)?;
            let mut today = stored.plan.items;
            today.retain(|item| item.date == at.today);
            Some(DigestPlan {
                last_week_planned: last_week.map_or(0, |week| week.planned),
                last_week_done: last_week.map_or(0, |week| week.done),
                today,
            })
        }
        None => None,
    };
    Ok(WeeklyDigest {
        generated_at: at.now,
        courses,
        unlinked_deadlines,
        plan,
    })
}
