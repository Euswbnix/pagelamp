//! How much of the student's study plans was done in the last 7 days: for the digest and the
//! weekly note.
//!
//! Plans are versioned, and only the newest one is shown and ticked off. One made on Thursday
//! replaces that of Sunday, but what was done from Monday to Wednesday was done. So the count goes
//! by days:
//! - Each day belongs to the newest plan that can speak of it: from the day it was saved on, or
//!   from the next one if it was saved in the evening and has nothing for that day, or from its
//!   first item of these days if that is earlier (an AI app can save a plan anew with the days that
//!   are over).
//! - A day's items are those of its plan. What was ticked off in a plan before that one counts too,
//!   also on a day that went over to the newer plan. Its open items there don't: nobody can do them
//!   any more.
//! - Nothing counts twice: the same item of both plans (its course, title and day) is one, done if
//!   it is in either, and an open one that a newer plan has again on another of the days counted
//!   stands there only. Not one that its own plan has on several days, like "Review flashcards":
//!   each of these is a task of its day. Titles are compared as they are: a model gives the same
//!   task another one in each plan, so the days have to tell what was replaced.

use chrono::{Duration, NaiveDate, Timelike};

use super::AsOf;
use crate::Result;
use crate::dates;
use crate::store::{PlannedItem, Store};

/// The hour from which a plan is taken for one that was made in the evening: what was open that
/// day was missed then, not replaced by a plan that has nothing for it.
const EVENING_BEGINS: u32 = 18;

/// The items of the last 7 days, today left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlanProgress {
    pub planned: u32,
    /// Never more than `planned`.
    pub done: u32,
    /// The first day that has one of them, when every plan with an item in these days begins
    /// after the first of the days; `None` when the plans speak of all 7.
    pub since: Option<NaiveDate>,
}

/// What was done of the plans in the last 7 days (hidden and removed courses' items left out);
/// `None` when they have nothing on them.
pub(crate) fn plan_progress(store: &Store, at: AsOf) -> Result<Option<PlanProgress>> {
    let week_ago = at.today - Duration::days(7);
    let mut counted: Vec<PlannedItem> = Vec::new();
    // The first day the plans with an item in these days speak of.
    let mut told_from = at.today;
    // The days from this one on belong to the plans before in the list: the newer ones.
    let mut replaced_from = at.today;
    for plan in store.visible_plans_since(at.days_back(7))? {
        let saved = at.local(plan.created_at);
        let mut from = saved.date_naive();
        if saved.hour() >= EVENING_BEGINS && plan.items.iter().all(|item| item.item.date != from) {
            from = dates::add_days(from, 1);
        }
        let these_days = week_ago..at.today;
        let in_days = |planned: &&PlannedItem| these_days.contains(&planned.item.date);
        let items = plan.items.iter().filter(in_days);
        if let Some(first) = items.clone().map(|planned| planned.item.date).min() {
            from = from.min(first);
            told_from = told_from.min(from);
        }
        let newer = counted.len();
        for planned in items {
            let replaced = planned.item.date >= replaced_from;
            if replaced && !planned.item.done {
                continue;
            }
            let newer = &mut counted[..newer];
            if let Some(same) = newer.iter_mut().find(|other| other.is_same(planned)) {
                same.item.done |= planned.item.done;
            } else if planned.item.done
                || !newer.iter().any(|other| other.is_again(planned))
                || plan.items.iter().any(|other| other.repeats(planned))
            {
                counted.push(planned.clone());
            }
        }
        replaced_from = replaced_from.min(from);
    }
    let Some(first) = counted.iter().map(|planned| planned.item.date).min() else {
        return Ok(None);
    };
    let many = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    Ok(Some(PlanProgress {
        planned: many(counted.len()),
        done: many(counted.iter().filter(|planned| planned.item.done).count()),
        since: (told_from > week_ago).then_some(first),
    }))
}

impl PlannedItem {
    /// Whether both are one item: for the same course, with the same title, on the same day.
    fn is_same(&self, other: &PlannedItem) -> bool {
        self.item.date == other.item.date
            && self.item.title == other.item.title
            && self.course.is_same(&other.course)
    }

    /// Whether both, of one plan, are the same task on two days. (Parts have their numbers.)
    fn repeats(&self, other: &PlannedItem) -> bool {
        self.item.date != other.item.date
            && self.item.title == other.item.title
            && self.course.is_same(&other.course)
    }

    /// Whether both are one task, whatever their days and in how many parts.
    fn is_again(&self, other: &PlannedItem) -> bool {
        whole_title(&self.item.title) == whole_title(&other.item.title)
            && self.course.is_same(&other.course)
    }
}

/// A task's title without the number the scheduler gives each part of a split one: "Read chapter 4"
/// of "Read chapter 4 (1/2)".
fn whole_title(title: &str) -> &str {
    let part = title
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
        .filter(|(_, part)| {
            let is_number = |text: &str| text.parse::<u8>().is_ok();
            (part.split_once('/')).is_some_and(|(part, many)| is_number(part) && is_number(many))
        });
    part.map_or(title, |(whole, _)| whole)
}
