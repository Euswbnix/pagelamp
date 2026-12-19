//! What PageLamp downloaded from Canvas: for each file, its SHA-256 as Canvas sent it, where it
//! was put, and where Canvas had it.
//!
//! The student can open the download folder, so a file there may be theirs, or hold their
//! changes. A Canvas sync replaces or retires a copy only when its bytes still are the ones
//! recorded here (`copies` in `pagelamp-canvas`). `materials.content_hash` can't tell: it is
//! the hash of the file as it was when its text was last read, so it can be the hash of the
//! student's version.
//!
//! One entry per course in the settings table (material id → `Download`), so it needs no new
//! schema: an earlier version ignores it, and a copy it doesn't name counts as changed. An
//! entry outlives its material, because the copy stays on disk when the file leaves Canvas. It
//! goes with the course's data (`Store::purge_course`) and with the source
//! (`Store::remove_source`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::store::Store;

/// The entries' keys in the `settings` table start with this; the course id follows.
pub const KEY_PREFIX: &str = "canvas.downloads.";

/// One downloaded file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    /// SHA-256 of the file as Canvas sent it (lower-case hex).
    pub sha256: String,
    /// Where it was put.
    pub path: String,
    /// Canvas's id of the folder the file is in there, and its name there. An upload that
    /// replaces a file has both in common with it, and another id.
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

/// The entry's key for `course_id`.
pub fn key(course_id: &str) -> String {
    format!("{KEY_PREFIX}{course_id}")
}

/// What was downloaded for `course_id`, by material id. Empty when nothing is recorded or the
/// entry can't be read.
pub fn read(store: &Store, course_id: &str) -> Result<BTreeMap<String, Download>> {
    Ok(store
        .setting_or_absent(&key(course_id))?
        .unwrap_or_default())
}

/// Record the file downloaded for `material_id`, replacing what was recorded for it.
pub fn record(
    store: &Store,
    course_id: &str,
    material_id: &str,
    download: &Download,
) -> Result<()> {
    let mut known = read(store, course_id)?;
    known.insert(material_id.to_string(), download.clone());
    store.set_setting(&key(course_id), &known)
}

/// The downloads of files that `download`, just recorded for `material_id`, was uploaded in
/// place of: they were in the same folder of Canvas under the same name, and are gone there
/// (no material has their id any more). Canvas gives such an upload an id of its own.
pub fn replaced_by(
    store: &Store,
    course_id: &str,
    material_id: &str,
    download: &Download,
) -> Result<Vec<(String, Download)>> {
    if download.folder.is_none() || download.name.is_none() {
        return Ok(Vec::new());
    }
    let mut replaced = Vec::new();
    for (id, old) in read(store, course_id)? {
        if id != material_id
            && old.folder == download.folder
            && old.name == download.name
            && store.get_material(&id)?.is_none()
        {
            replaced.push((id, old));
        }
    }
    Ok(replaced)
}

/// Forget what was downloaded for one material: its copy is none of PageLamp's any more.
pub fn forget(store: &Store, course_id: &str, material_id: &str) -> Result<()> {
    let mut known = read(store, course_id)?;
    if known.remove(material_id).is_some() {
        store.set_setting(&key(course_id), &known)?;
    }
    Ok(())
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
