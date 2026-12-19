//! Measures PageLamp's AI features against real models, with invented courses whose right answers
//! are written down: "Read the syllabus with AI" (docs/design/v0.3-course-calendar.md §7), and in
//! `generation` what PageLamp writes (weekly explanations, study plans, weekly notes).
//!
//! - It runs PageLamp's own path, not a copy of it: each reading gets a fresh data folder, a
//!   folder source holding one outline, the facade's estimate and then
//!   `App::read_course_calendar` with its gate, prompt, driver, checks and stored proposal. The
//!   written texts get the same, with their own calls.
//! - Nothing here ships: no release job builds this crate and no shipped crate depends on it.
//! - The only data sent is the invented outlines in `tests/outlines` and the invented courses in
//!   `tests/cases` and `tests/judge`. The real data folder and the real keychain are never opened.
//! - The API key comes from `PAGELAMP_EVAL_KEY` only (`key`), and everything printed or written
//!   goes through `key::EvalKey::redact`.
//!
//! Layout: `truth` (the outlines and their right answers), `course` (an outline as a PageLamp
//! course), `run` (the readings and the cost ceiling), `calls` (the calls behind one reading,
//! and what they can cost), `record` (what one reading leaves),
//! `score` and `report` (pure: the same records give the same report), `mock` (a stand-in for
//! the provider), `key`. `generation` has modules of the same names for the written texts, and
//! `case`, `setup` and `judge`.

pub mod calls;
pub mod cli;
pub mod course;
pub mod generation;
pub mod key;
pub mod mock;
pub mod record;
pub mod report;
pub mod run;
pub mod score;
pub mod truth;
