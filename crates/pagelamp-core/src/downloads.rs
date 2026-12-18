//! What PageLamp downloaded from Canvas: the SHA-256 of each file as Canvas sent it.
//!
//! The student can open the download folder, so a file there may be theirs, or hold their
//! changes. A Canvas sync replaces or retires a copy only when its bytes still are the ones
//! recorded here (`copies` in `pagelamp-canvas`). `materials.content_hash` can't tell: it is
//! the hash of the file as it was when its text was last read, so it can be the hash of the
//! student's version.
//!
//! One entry per course in the settings table (material id → SHA-256), so it needs no new
//! schema: an earlier version ignores it, and a copy it doesn't name counts as changed. An
//! entry outlives its material, because the copy stays on disk when the file leaves Canvas. It
//! goes with the course's data (`Store::purge_course`) and with the source
//! (`Store::remove_source`).

use std::collections::BTreeMap;

use crate::Result;
use crate::store::Store;

/// The entries' keys in the `settings` table start with this; the course id follows.
pub const KEY_PREFIX: &str = "canvas.downloads.";

/// The entry's key for `course_id`.
pub fn key(course_id: &str) -> String {
    format!("{KEY_PREFIX}{course_id}")
}

/// What was downloaded for `course_id`: material id → SHA-256 (lower-case hex). Empty when
/// nothing is recorded or the entry can't be read.
pub fn read(store: &Store, course_id: &str) -> Result<BTreeMap<String, String>> {
    Ok(store
        .setting_or_absent(&key(course_id))?
        .unwrap_or_default())
}

/// Record the file downloaded for `material_id`, replacing what was recorded for it.
pub fn record(store: &Store, course_id: &str, material_id: &str, sha256: &str) -> Result<()> {
    let mut known = read(store, course_id)?;
    known.insert(material_id.to_string(), sha256.to_string());
    store.set_setting(&key(course_id), &known)
}

/// Forget what was downloaded for `course_id` (absent is fine).
pub fn remove(store: &Store, course_id: &str) -> Result<()> {
    store.remove_setting(&key(course_id))
}

/// Forget what was downloaded for every course of `source_id`. Course ids start with their
/// source's id and a `/`.
pub fn remove_for_source(store: &Store, source_id: &str) -> Result<usize> {
    store.remove_settings_with_prefix(&format!("{KEY_PREFIX}{source_id}/"))
}
