//! An outline as a course in PageLamp: a fresh data folder, a folder source with one course,
//! synced by the facade. Both live in one temporary folder that goes with the value.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, NaiveTime};
use pagelamp_app::{App, SyncRequest};
use pagelamp_core::ai::MaterialSharing;
use pagelamp_core::secrets::SecretBackend;
use tempfile::TempDir;

use crate::truth::Fixture;

pub struct Course {
    pub app: App,
    pub course_id: String,
    _temp: TempDir,
}

impl Course {
    /// Put `fixture` into a new data folder and sync it. (The sync also runs PageLamp's own
    /// scan, the proposal without a model.) Its materials may be shared with an AI service:
    /// this project wrote them.
    pub async fn prepare(fixture: &Fixture, secrets: Arc<dyn SecretBackend>) -> Result<Course> {
        let temp = tempfile::Builder::new()
            .prefix("pagelamp-eval-")
            .tempdir()
            .context("could not make a temporary folder")?;
        let app = App::open_at_with_secrets(temp.path().join("data"), secrets)?;
        let root = temp.path().join("Courses");
        let folder = root.join(&fixture.truth.folder);
        for (name, content) in &fixture.files {
            let posted = fixture.truth.posted.get(name).copied();
            let posted = posted.unwrap_or_else(|| fixture.default_posted());
            write_dated(&folder.join(name), content, posted)?;
        }
        let source = app.add_folder_source(&root, None, None)?;
        let result = app
            .sync_source(&source.id, SyncRequest::default(), |_| {})
            .await?;
        if !result.ok {
            bail!("{}: the sync failed", fixture.id);
        }
        if let Some(warning) = result.warnings.first() {
            bail!("{}: the sync warned: {warning}", fixture.id);
        }
        let course_id = format!("{}/course/{}", source.id, fixture.truth.folder);
        app.set_course_material_sharing(&course_id, MaterialSharing::Allowed)?;
        Ok(Course {
            app,
            course_id,
            _temp: temp,
        })
    }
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
