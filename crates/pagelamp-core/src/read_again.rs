//! Texts to read once more after an update.
//!
//! A material whose content is unchanged isn't read again, so what a better reader makes of it
//! (`pagelamp_extract::TEXT_VERSION`) would show only once the course changes it. The first sync
//! after such an update makes a list of these materials, and each leaves it when it was read. The
//! content's hash stays the same: what the student has answered about the text stays answered.
//!
//! - On the list are texts that come from HTML or from a Word file: the syllabus, the
//!   announcements, the files of a course folder, the copies of an LMS's files. Reading them asks
//!   the LMS for nothing more than the sync does anyway.
//! - A page needs a request of its own, and the LMS may count it as a view. Only the pages that
//!   the calendar reads are listed, and only a sync that reads the courses' content asks for them:
//!   one that the student starts or is there for (`SyncScope::Everything`).
//! - Until a course's files and pages are read, the scan after a sync leaves it alone
//!   (`course_waits`): the old text would give a weaker calendar, and the student two questions.
//!   What two such syncs couldn't read (a locked page, an LMS that doesn't answer or no longer
//!   lists the course) leaves the list, so no course waits for long.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::calendar::candidates::{MAX_CANDIDATES_WITH_TEXT, course_candidates};
use crate::model::{Course, Material, MaterialKind, TextStatus};
use crate::store::Store;
use crate::views::AsOf;

/// The `settings` key of the list.
pub const READ_AGAIN_KEY: &str = "text.read_again";

/// So many syncs may try to read a material again.
const TRIES: u32 = 2;

#[derive(Debug, Default, Serialize, Deserialize)]
struct ReadAgain {
    /// The readers' version (`TEXT_VERSION`) that the list was made for.
    version: u32,
    /// The materials, each with the number of syncs that couldn't read it.
    materials: BTreeMap<String, u32>,
}

impl Store {
    fn read_again(&self) -> Result<ReadAgain> {
        Ok(self.setting_or_absent(READ_AGAIN_KEY)?.unwrap_or_default())
    }

    /// Make the list, once for each version of the readers. (In a new data folder it is empty.)
    pub fn list_text_to_read_again(&self, at: AsOf) -> Result<()> {
        if self.read_again()?.version >= pagelamp_extract::TEXT_VERSION {
            return Ok(());
        }
        self.in_transaction(|store| {
            if store.read_again()?.version >= pagelamp_extract::TEXT_VERSION {
                return Ok(());
            }
            let mut listed = BTreeMap::new();
            for course in store.list_all_courses()? {
                let pages = pages_of_the_calendar(store, &course, at)?;
                let materials = store.list_materials(&course.id)?;
                let wanted = materials.into_iter().filter(|material| {
                    has_new_text(material)
                        && (material.kind != MaterialKind::Page || pages.contains(&material.id))
                });
                listed.extend(wanted.map(|material| (material.id, 0)));
            }
            tracing::info!("{} stored text(s) to read again", listed.len());
            let list = ReadAgain {
                version: pagelamp_extract::TEXT_VERSION,
                materials: listed,
            };
            store.set_setting(READ_AGAIN_KEY, &list)
        })
    }

    /// The materials on the list.
    pub fn text_to_read_again(&self) -> Result<BTreeSet<String>> {
        Ok(self.read_again()?.materials.into_keys().collect())
    }

    /// Whether this material's stored text is to be read again although its content is the same.
    pub fn is_to_be_read_again(&self, material_id: &str) -> Result<bool> {
        Ok(self.read_again()?.materials.contains_key(material_id))
    }

    /// This material was read, or can't be: it leaves the list.
    pub fn was_read_again(&self, material_id: &str) -> Result<()> {
        let mut list = self.read_again()?;
        if list.materials.remove(material_id).is_some() {
            self.set_setting(READ_AGAIN_KEY, &list)?;
        }
        Ok(())
    }

    /// A sync has read the content of these courses, or tried to. What is still listed of them is
    /// tried once more; what is gone leaves the list.
    pub fn settle_text_to_read_again(&self, course_ids: &BTreeSet<String>) -> Result<()> {
        if self.read_again()?.materials.is_empty() {
            return Ok(());
        }
        self.in_transaction(|store| {
            let ReadAgain { version, materials } = store.read_again()?;
            let mut left = BTreeMap::new();
            for (id, tries) in materials {
                let Some(material) = store.get_material(&id)? else {
                    continue;
                };
                let tries = tries + u32::from(course_ids.contains(&material.course_id));
                if tries < TRIES {
                    left.insert(id, tries);
                }
            }
            let list = ReadAgain {
                version,
                materials: left,
            };
            store.set_setting(READ_AGAIN_KEY, &list)
        })
    }

    /// Whether a page or a file of the course is still to be read again.
    pub fn course_waits(&self, course_id: &str) -> Result<bool> {
        let listed = self.text_to_read_again()?;
        if listed.is_empty() {
            return Ok(false);
        }
        let is_content = |material: &Material| {
            matches!(material.kind, MaterialKind::Page | MaterialKind::File)
                && listed.contains(&material.id)
        };
        Ok(self.list_materials(course_id)?.iter().any(is_content))
    }
}

/// Whether the readers' new version makes another text of this material, as far as its kind says.
fn has_new_text(material: &Material) -> bool {
    let is_read = material.text_status == TextStatus::Ok && material.content_hash.is_some();
    let path = || Path::new(material.local_path.as_deref().unwrap_or(&material.title));
    is_read
        && match material.kind {
            MaterialKind::Page | MaterialKind::Announcement | MaterialKind::Syllabus => true,
            MaterialKind::File => pagelamp_extract::has_tables(path(), material.mime.as_deref()),
            MaterialKind::ExternalLink => false,
        }
}

/// The pages that the calendar of the course is read from.
fn pages_of_the_calendar(store: &Store, course: &Course, at: AsOf) -> Result<BTreeSet<String>> {
    let signals = store.calendar_signals(&course.id)?;
    let candidates = course_candidates(store, course, at, &signals)?.into_iter();
    let read = candidates
        .map(|found| found.candidate)
        .filter(|candidate| candidate.included && candidate.kind == MaterialKind::Page);
    let ids = read.map(|candidate| candidate.material_id);
    Ok(ids.take(MAX_CANDIDATES_WITH_TEXT).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::{IndexOutcome, index_html, index_text};
    use crate::model::{CourseUpsert, MaterialUpsert, SourceKind, SourceRecord};

    const COURSE: &str = "folder:demo/course/DEMO101";
    const TABLE: &str =
        "<table><tr><td>1</td><td>Clay</td></tr><tr><td>2</td><td>Slips</td></tr></table>";

    /// A course whose materials have their text, and what a first sync noted.
    fn demo_store(materials: &[(&str, MaterialKind, &str)]) -> Store {
        let store = Store::open_in_memory().unwrap();
        let source = SourceRecord {
            id: "folder:demo".to_string(),
            kind: SourceKind::Folder,
            label: "Demo courses".to_string(),
            config: serde_json::json!({}),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        };
        store.upsert_source(&source).unwrap();
        let course = CourseUpsert {
            id: COURSE.to_string(),
            source_id: "folder:demo".to_string(),
            external_id: "DEMO101".to_string(),
            code: Some("DEMO101".to_string()),
            name: "Ceramics".to_string(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        };
        store.upsert_course(&course).unwrap();
        for (id, kind, title) in materials {
            let material = MaterialUpsert {
                id: id.to_string(),
                course_id: COURSE.to_string(),
                module_id: None,
                kind: *kind,
                title: title.to_string(),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: None,
            };
            store.upsert_material(&material).unwrap();
            index_html(&store, id, TABLE).unwrap();
        }
        store
    }

    fn listed(store: &Store) -> Vec<String> {
        store.text_to_read_again().unwrap().into_iter().collect()
    }

    #[test]
    fn what_comes_from_html_or_word_is_listed_once() {
        let store = demo_store(&[
            ("announcement", MaterialKind::Announcement, "Welcome"),
            ("outline", MaterialKind::Page, "Course outline"),
            ("page", MaterialKind::Page, "About slips"),
            ("pdf", MaterialKind::File, "outline.pdf"),
            ("syllabus", MaterialKind::Syllabus, "Syllabus"),
            ("word", MaterialKind::File, "outline.docx"),
        ]);
        store.list_text_to_read_again(AsOf::now_local()).unwrap();
        assert_eq!(
            listed(&store),
            ["announcement", "outline", "syllabus", "word"]
        );
        assert!(store.course_waits(COURSE).unwrap());
        for id in ["outline", "word"] {
            store.was_read_again(id).unwrap();
        }
        // The syllabus and the announcements come with every sync.
        assert!(!store.course_waits(COURSE).unwrap());
        store.list_text_to_read_again(AsOf::now_local()).unwrap();
        assert_eq!(listed(&store), ["announcement", "syllabus"]);
    }

    #[test]
    fn unchanged_content_on_the_list_is_read_once_more() {
        let store = demo_store(&[("syllabus", MaterialKind::Syllabus, "Syllabus")]);
        let unchanged =
            || index_html(&store, "syllabus", TABLE).unwrap() == IndexOutcome::Unchanged;
        assert!(unchanged());
        store.list_text_to_read_again(AsOf::now_local()).unwrap();
        assert!(!unchanged());
        assert!(listed(&store).is_empty());
        assert!(unchanged());
        // New content takes it off the list as well.
        store.remove_setting(READ_AGAIN_KEY).unwrap();
        store.list_text_to_read_again(AsOf::now_local()).unwrap();
        index_text(&store, "syllabus", "No class this week").unwrap();
        assert!(listed(&store).is_empty());
    }

    #[test]
    fn two_syncs_try() {
        let store = demo_store(&[("outline", MaterialKind::Page, "Course outline")]);
        store.list_text_to_read_again(AsOf::now_local()).unwrap();
        let settle = |course: &str| {
            let courses = BTreeSet::from([course.to_string()]);
            store.settle_text_to_read_again(&courses).unwrap();
            store.course_waits(COURSE).unwrap()
        };
        assert!(settle("another course"));
        assert!(settle("another course"));
        assert!(settle(COURSE));
        assert!(!settle(COURSE));
    }

    #[test]
    fn what_is_gone_leaves_the_list() {
        let store = demo_store(&[
            ("outline", MaterialKind::Page, "Course outline"),
            ("syllabus", MaterialKind::Syllabus, "Syllabus"),
        ]);
        store.list_text_to_read_again(AsOf::now_local()).unwrap();
        let keep = ["syllabus".to_string()];
        store.prune_materials(COURSE, &keep).unwrap();
        assert_eq!(listed(&store), ["outline", "syllabus"]);
        store.settle_text_to_read_again(&BTreeSet::new()).unwrap();
        assert_eq!(listed(&store), keep);
    }
}
