//! Schema 4 (v0.3 M1): the migration from a real version-3 database, the AI tables and the
//! course lane's tables. Synthetic data only.

use std::path::{Path, PathBuf};

use chrono::{Duration, TimeZone, Utc};
use pagelamp_core::ai::{AiFeature, MaterialSharing, ProviderRow, UsageRecord};
use pagelamp_core::model::*;
use pagelamp_core::store::{
    COURSE_DATES_CONFIRMED, SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_VERSION, Store, backup_path,
};
use tempfile::TempDir;

fn temp_db() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pagelamp.db");
    (dir, path)
}

/// A version-3 database with four courses: one with confirmed dates, one with a 0.1
/// override, one with only an end override and one without overrides.
fn version_3_db(path: &Path) {
    let plain = rusqlite::Connection::open(path).unwrap();
    for schema in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3] {
        plain.execute_batch(schema).unwrap();
    }
    plain.pragma_update(None, "user_version", 3).unwrap();
    plain
        .execute(
            "INSERT INTO sources (id, kind, label) VALUES ('folder:demo', 'folder', 'Demo')",
            [],
        )
        .unwrap();
    for (id, start, end) in [
        (
            "folder:demo/course/CONFIRMED",
            Some("2026-09-08"),
            Some("2026-12-08"),
        ),
        (
            "folder:demo/course/LEGACY",
            Some("2026-09-08"),
            Some("2027-08-31"),
        ),
        ("folder:demo/course/ENDONLY", None, Some("2026-12-08")),
        ("folder:demo/course/NONE", None, None),
    ] {
        plain
            .execute(
                "INSERT INTO courses (id, source_id, external_id, code, name, user_term_start,
                                      user_term_end, updated_at)
                 VALUES (?1, 'folder:demo', ?1, ?1, 'Demo', ?2, ?3, '2026-09-20T00:00:00Z')",
                rusqlite::params![id, start, end],
            )
            .unwrap();
    }
    plain
        .execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, '2026-09-20T00:00:00Z')",
            rusqlite::params![
                COURSE_DATES_CONFIRMED,
                r#"["folder:demo/course/CONFIRMED"]"#
            ],
        )
        .unwrap();
}

#[test]
fn a_version_3_database_migrates_its_term_overrides_into_calendars() {
    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    // (Version 5, done marks, is additive too: tests/done_marks.rs.)
    const { assert!(SCHEMA_VERSION >= 4) };
    // Additive: a still-running v3 reader keeps working.
    assert_eq!(store.min_reader_version().unwrap(), Some(3));
    assert!(backup_path(&path, 3).exists(), "backed up before migrating");

    let rows: Vec<(String, String, String, String)> = {
        let mut statement = store
            .conn()
            .prepare(
                "SELECT course_id, origin, state, calendar_json FROM course_calendars
                 ORDER BY course_id",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        rows.len(),
        2,
        "only courses with a start override: {rows:?}"
    );
    let (confirmed, legacy) = (&rows[0], &rows[1]);
    assert_eq!(
        (
            confirmed.0.as_str(),
            confirmed.1.as_str(),
            confirmed.2.as_str()
        ),
        ("folder:demo/course/CONFIRMED", "user", "accepted")
    );
    assert!(
        confirmed.3.contains(r#""last_class":"2026-12-08""#),
        "{}",
        confirmed.3
    );
    assert_eq!(
        (legacy.0.as_str(), legacy.1.as_str()),
        ("folder:demo/course/LEGACY", "legacy")
    );
    // A year-long span is implausible for 0.1's form: the end is dropped, the start kept.
    assert!(
        legacy.3.contains(r#""first_class":"2026-09-08""#),
        "{}",
        legacy.3
    );
    assert!(legacy.3.contains(r#""last_class":null"#), "{}", legacy.3);
    // The overrides stay for v3 readers; the new question starts unanswered.
    let course = store
        .get_course("folder:demo/course/LEGACY")
        .unwrap()
        .unwrap();
    assert_eq!(course.term_source, TermSource::User);
    assert_eq!(course.material_sharing, MaterialSharing::Unanswered);
}

fn demo_store() -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .upsert_source(&SourceRecord {
            id: "folder:demo".into(),
            kind: SourceKind::Folder,
            label: "Demo".into(),
            config: serde_json::json!({ "path": "/demo/courses" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    store
        .upsert_course(&CourseUpsert {
            id: "folder:demo/course/DEMO101".into(),
            source_id: "folder:demo".into(),
            external_id: "DEMO101".into(),
            code: Some("DEMO101".into()),
            name: "Intro to Demo Studies".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    store
}

#[test]
fn the_material_sharing_answer_survives_sync() {
    let store = demo_store();
    let id = "folder:demo/course/DEMO101";
    store
        .set_course_material_sharing(id, MaterialSharing::NotAllowed)
        .unwrap();
    // A sync upserts the course again.
    store
        .upsert_course(&CourseUpsert {
            id: id.into(),
            source_id: "folder:demo".into(),
            external_id: "DEMO101".into(),
            code: Some("DEMO101".into()),
            name: "Renamed by the LMS".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    let course = store.get_course(id).unwrap().unwrap();
    assert_eq!(course.material_sharing, MaterialSharing::NotAllowed);
    assert!(
        store
            .set_course_material_sharing("nope", MaterialSharing::Allowed)
            .is_err()
    );
}

fn provider(id: &str) -> ProviderRow {
    ProviderRow {
        id: id.into(),
        preset: "openai".into(),
        label: "OpenAI".into(),
        wire: "openai_responses".into(),
        base_url: "https://api.openai.com/v1".into(),
        created_at: Utc.with_ymd_and_hms(2026, 10, 1, 9, 0, 0).unwrap(),
        last_probe_json: None,
    }
}

#[test]
fn providers_are_stored_without_keys() {
    let store = demo_store();
    store.insert_model_provider(&provider("openai")).unwrap();
    assert!(
        store.insert_model_provider(&provider("openai")).is_err(),
        "unique ids"
    );
    store
        .set_model_provider_probe("openai", Some(r#"{"ok":true}"#))
        .unwrap();
    let rows = store.model_providers().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].last_probe_json.as_deref(), Some(r#"{"ok":true}"#));
    assert_eq!(
        store.model_provider("openai").unwrap().unwrap().label,
        "OpenAI"
    );
    assert!(store.delete_model_provider("openai").unwrap());
    assert!(!store.delete_model_provider("openai").unwrap());
    assert!(store.set_model_provider_probe("openai", None).is_err());
}

fn usage(at: chrono::DateTime<Utc>, micro_usd: Option<u64>) -> UsageRecord {
    UsageRecord {
        at,
        backend: "provider:openai".into(),
        model: "gpt-6-luna".into(),
        feature: AiFeature::WeeklyExplanation,
        input_uncached: 1200,
        cache_read: 300,
        cache_write: 0,
        output: 400,
        reasoning: Some(100),
        micro_usd,
        cost_basis: if micro_usd.is_some() {
            "priced"
        } else {
            "unpriced"
        }
        .into(),
        estimated: false,
        outcome: "ok".into(),
    }
}

/// A run's row is written with an estimate first. Once it is deleted, its id can go to another
/// run's row, which the first run's end leaves alone.
#[test]
fn a_usage_row_changes_only_while_it_is_the_same_run_s() {
    let store = demo_store();
    let now = Utc.with_ymd_and_hms(2026, 10, 15, 12, 0, 0).unwrap();
    let all = |store: &Store| {
        let day = Duration::days(1);
        store.ai_usage_between(now - day, now + day).unwrap()
    };
    let later = now + Duration::seconds(5);
    let id = store.record_ai_usage(&usage(now, Some(900))).unwrap();
    let other = store.record_ai_usage(&usage(later, Some(7))).unwrap();
    assert_ne!(id, other);
    let ended = UsageRecord {
        model: "gpt-6-sol".into(),
        input_uncached: 11,
        cache_read: 12,
        cache_write: 13,
        output: 14,
        reasoning: Some(15),
        estimated: true,
        outcome: "cut_off".into(),
        ..usage(now, None)
    };
    store.update_ai_usage(id, &ended).unwrap();
    assert_eq!(all(&store), [ended.clone(), usage(later, Some(7))]);
    store.delete_ai_usage(id, later).unwrap();
    store.update_ai_usage(other, &ended).unwrap();
    assert_eq!(all(&store), [ended, usage(later, Some(7))], "another time");
    store.delete_ai_usage(id, now).unwrap();
    assert_eq!(all(&store), [usage(later, Some(7))]);
}

#[test]
fn the_usage_ledger_keeps_counts_and_cost_and_prunes_old_rows() {
    let store = demo_store();
    let now = Utc.with_ymd_and_hms(2026, 10, 15, 12, 0, 0).unwrap();
    store.record_ai_usage(&usage(now, Some(250))).unwrap();
    store
        .record_ai_usage(&usage(now - Duration::days(40), None))
        .unwrap();
    store
        .record_ai_usage(&usage(now - Duration::days(500), Some(10)))
        .unwrap();
    let month = store
        .ai_usage_between(now - Duration::days(30), now + Duration::days(1))
        .unwrap();
    assert_eq!(month, vec![usage(now, Some(250))]);
    assert_eq!(store.prune_ai_usage(now - Duration::days(400)).unwrap(), 1);
    assert_eq!(
        store
            .ai_usage_between(now - Duration::days(1000), now + Duration::days(1))
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn removing_all_ai_data_empties_the_ai_tables_and_keeps_course_data() {
    let store = demo_store();
    store.insert_model_provider(&provider("openai")).unwrap();
    store.record_ai_usage(&usage(Utc::now(), Some(1))).unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO generations (id, feature, course_id, backend, model, status, created_at,
                                      prompt_version)
             VALUES ('g1', 'weekly_explanation', 'folder:demo/course/DEMO101', 'provider:openai',
                     'gpt-6-luna', 'accepted', '2026-10-01T00:00:00Z', 1)",
            [],
        )
        .unwrap();
    // A plan PageLamp generated keeps its label (compliance item 4); only the run link goes.
    let label = r#"{"backend_label":"OpenAI","model":"gpt-6-luna","created_at":"2026-10-01T00:00:00Z","on_device":false}"#;
    store
        .conn()
        .execute(
            "INSERT INTO study_plans (created_at, plan_json, origin, generation_id, ai_label_json)
             VALUES ('2026-10-01T00:00:00Z', '{}', 'pagelamp', 'g1', ?1)",
            [label],
        )
        .unwrap();
    // Calendars: what the AI read and the student didn't accept goes; the accepted one stays
    // with its label, and calendars of other origins stay.
    for (origin, state) in [
        ("ai", "accepted"),
        ("ai", "proposed"),
        ("ai", "dismissed"),
        ("ai", "superseded"),
        ("scan", "proposed"),
        ("user", "superseded"),
    ] {
        store
            .conn()
            .execute(
                "INSERT INTO course_calendars
                     (course_id, origin, state, calendar_json, evidence_json, checks_json,
                      manifest_json, fingerprint, generation_id, backend, model, created_at)
                 VALUES ('folder:demo/course/DEMO101', ?1, ?2, '{}', '[]', '{}', '[]', 'f',
                         CASE ?1 WHEN 'ai' THEN 'g1' END, CASE ?1 WHEN 'ai' THEN 'OpenAI' END,
                         CASE ?1 WHEN 'ai' THEN 'gpt-6-luna' END, '2026-10-01T00:00:00Z')",
                [origin, state],
            )
            .unwrap();
    }
    let removed = store.remove_all_ai_data(&["openai".to_string()]).unwrap();
    assert_eq!(
        (removed.providers, removed.generations, removed.usage_rows),
        (1, 1, 1)
    );
    let mut statement = store
        .conn()
        .prepare(
            "SELECT origin, state, generation_id, backend, model FROM course_calendars
             ORDER BY id",
        )
        .unwrap();
    type CalendarRow = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let calendars: Vec<CalendarRow> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        calendars,
        [
            (
                "ai".to_string(),
                "accepted".to_string(),
                None,
                Some("OpenAI".to_string()),
                Some("gpt-6-luna".to_string())
            ),
            ("scan".into(), "proposed".into(), None, None, None),
            ("user".into(), "superseded".into(), None, None, None),
        ]
    );
    let (generation_id, kept): (Option<String>, Option<String>) = store
        .conn()
        .query_row(
            "SELECT generation_id, ai_label_json FROM study_plans",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((generation_id, kept.as_deref()), (None, Some(label)));
    assert!(store.model_providers().unwrap().is_empty());
    assert_eq!(
        store.list_courses(true).unwrap().len(),
        1,
        "course data stays"
    );
    assert_eq!(store.remove_all_ai_data(&[]).unwrap().providers, 0);
}

/// A restored course gets its calendar back as it was: the 0.1 calendar the student never
/// checked stays `legacy` (unconfirmed, and still the migrated row), the confirmed one stays
/// `user` and confirmed.
#[test]
fn a_restored_course_keeps_its_calendar_s_origin() {
    use std::collections::BTreeSet;

    use pagelamp_core::removal::RemovalReason;

    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    for id in ["folder:demo/course/CONFIRMED", "folder:demo/course/LEGACY"] {
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        store.purge_course(id, now, false).unwrap();
        // The sync a restore runs brings the course row back, then its settings.
        store
            .upsert_course(&CourseUpsert {
                id: id.into(),
                source_id: "folder:demo".into(),
                external_id: id.into(),
                code: Some(id.into()),
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store.apply_restored_settings(id, now).unwrap();
    }
    let rows: Vec<(String, String, String)> = {
        let mut statement = store
            .conn()
            .prepare(
                "SELECT course_id, origin, fingerprint FROM course_calendars
                 WHERE state = 'accepted' ORDER BY course_id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        rows,
        vec![
            (
                "folder:demo/course/CONFIRMED".to_string(),
                "user".to_string(),
                "legacy".to_string()
            ),
            (
                "folder:demo/course/LEGACY".to_string(),
                "legacy".to_string(),
                "legacy".to_string()
            ),
        ]
    );
    let confirmed: BTreeSet<String> = store
        .setting(COURSE_DATES_CONFIRMED)
        .unwrap()
        .unwrap_or_default();
    assert_eq!(
        confirmed,
        BTreeSet::from(["folder:demo/course/CONFIRMED".to_string()])
    );
}

/// The materials the student added to or removed from a course's syllabus readings come back
/// with it (their ids and true or false are all the record holds of them): what was removed
/// isn't read again. Choices that can't be read stay so, rather than turn into none.
#[test]
fn a_restored_course_keeps_its_source_choices() {
    use std::collections::BTreeMap;

    use pagelamp_core::removal::RemovalReason;

    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    let id = "folder:demo/course/NONE";
    let restore = || {
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        store.purge_course(id, now, false).unwrap();
        let kept = store.tombstone(id).unwrap().unwrap().settings;
        store
            .upsert_course(&CourseUpsert {
                id: id.into(),
                source_id: "folder:demo".into(),
                external_id: id.into(),
                code: Some(id.into()),
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        // The row the sync made has none until the record is applied.
        assert!(store.calendar_signals(id).unwrap().choices.is_empty());
        store.apply_restored_settings(id, now).unwrap();
        kept
    };
    let untouched = restore();
    assert_eq!(untouched.calendar_sources, None);
    assert!(!untouched.customised());

    let choices: BTreeMap<String, bool> = [
        ("folder:demo/file/outline.md".to_string(), false),
        ("folder:demo/file/notes.md".to_string(), true),
    ]
    .into();
    store.set_calendar_sources(id, &choices).unwrap();
    let kept = restore();
    assert!(kept.customised());
    assert_eq!(
        kept.calendar_sources.as_deref(),
        Some(r#"{"folder:demo/file/notes.md":true,"folder:demo/file/outline.md":false}"#)
    );
    assert_eq!(store.calendar_signals(id).unwrap().choices, choices);

    store
        .conn()
        .execute(
            "UPDATE courses SET calendar_sources = '[\"outline.md\"]' WHERE id = ?1",
            [id],
        )
        .unwrap();
    restore();
    let signals = store.calendar_signals(id).unwrap();
    assert!(signals.choices_unreadable);
    assert_eq!(signals.choice("folder:demo/file/new.md", None), Some(false));
    // Choosing again makes them readable.
    store.set_calendar_sources(id, &choices).unwrap();
    assert!(!store.calendar_signals(id).unwrap().choices_unreadable);
}

/// A restored course keeps its answer about sharing: "allowed" lets a cloud model read it again.
/// An answer that can't be read comes back as none, so the course waits to be asked, also once
/// its AI access is turned on again.
#[test]
fn a_restored_course_keeps_its_sharing_answer_or_is_asked_again() {
    use pagelamp_core::ai::{BlockReason, Destination};
    use pagelamp_core::ai_gate::text_block;
    use pagelamp_core::removal::RemovalReason;

    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    let id = "folder:demo/course/CONFIRMED";
    for (record, expected) in [
        ("settings_json", None),
        (
            "json_set(settings_json, '$.material_sharing', 'later')",
            Some(BlockReason::MaterialSharingUnanswered),
        ),
        (
            "json_remove(settings_json, '$.material_sharing')",
            Some(BlockReason::MaterialSharingUnanswered),
        ),
    ] {
        let (_dir, path) = temp_db();
        version_3_db(&path);
        let store = Store::open(&path).unwrap();
        store
            .set_course_material_sharing(id, MaterialSharing::Allowed)
            .unwrap();
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        store.purge_course(id, now, false).unwrap();
        let set = format!("UPDATE course_tombstones SET settings_json = {record}");
        store.conn().execute(&set, []).unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: id.into(),
                source_id: "folder:demo".into(),
                external_id: id.into(),
                code: Some(id.into()),
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        // The row the sync made, before the record is applied: not answered either.
        let cloud = || text_block(&store.get_course(id).unwrap().unwrap(), Destination::Cloud);
        assert_eq!(cloud(), Some(BlockReason::MaterialSharingUnanswered));
        store.apply_restored_settings(id, now).unwrap();
        store.set_course_ai_access(id, true).unwrap();
        assert_eq!(cloud(), expected, "{record}");
    }
}

/// What a removal record no longer tells never opens a course to AI: without a readable policy,
/// AI access, sharing answer or hidden flag it comes back with AI access off, and without
/// readable source choices as "all removed". Each field stands for itself, so the rest comes back.
#[test]
fn a_damaged_removal_record_restores_the_course_closed_to_ai() {
    use pagelamp_core::removal::RemovalReason;

    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    let id = "folder:demo/course/CONFIRMED";
    // (policy, AI access, sharing answer, source choices, choices unreadable, calendar in force)
    let restored = |damage: &str| {
        let (_dir, path) = temp_db();
        version_3_db(&path);
        let store = Store::open(&path).unwrap();
        store
            .set_course_policy(id, AiPolicy::LearningAid, None)
            .unwrap();
        store.set_course_ai_access(id, true).unwrap();
        store
            .set_course_material_sharing(id, MaterialSharing::NotAllowed)
            .unwrap();
        store
            .set_calendar_sources(id, &[("outline".to_string(), false)].into())
            .unwrap();
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        store.purge_course(id, now, false).unwrap();
        let set = format!("UPDATE course_tombstones SET settings_json = {damage}");
        store.conn().execute(&set, []).unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: id.into(),
                source_id: "folder:demo".into(),
                external_id: id.into(),
                code: Some(id.into()),
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store.apply_restored_settings(id, now).unwrap();
        let course = store.get_course(id).unwrap().unwrap();
        let signals = store.calendar_signals(id).unwrap();
        (
            course.ai_policy,
            course.ai_access,
            course.material_sharing,
            signals.choices.len(),
            signals.choices_unreadable,
            store.accepted_calendar(id).unwrap().is_some(),
        )
    };
    let (policy, sharing) = (AiPolicy::LearningAid, MaterialSharing::NotAllowed);
    let (unknown, open) = (AiPolicy::Unknown, MaterialSharing::Unanswered);
    for (damage, expected) in [
        ("settings_json", (policy, true, sharing, 1, false, true)),
        (
            "substr(settings_json, 2)",
            (unknown, false, open, 0, true, false),
        ),
        ("'[]'", (unknown, false, open, 0, true, false)),
        ("'{}'", (unknown, false, open, 0, false, false)),
        (
            "json_set(settings_json, '$.ai_policy', 'later')",
            (unknown, false, sharing, 1, false, true),
        ),
        (
            "json_set(settings_json, '$.ai_access', 'off')",
            (policy, false, sharing, 1, false, true),
        ),
        (
            "json_set(settings_json, '$.material_sharing', 3)",
            (policy, false, open, 1, false, true),
        ),
        (
            "json_set(settings_json, '$.hidden', 'yes')",
            (policy, false, sharing, 1, false, true),
        ),
        (
            "json_set(settings_json, '$.calendar_sources', 3)",
            (policy, true, sharing, 0, true, true),
        ),
        // The calendar says nothing about AI: only it is lost.
        (
            "json_set(settings_json, '$.calendar', 'later')",
            (policy, true, sharing, 1, false, false),
        ),
    ] {
        assert_eq!(restored(damage), expected, "{damage}");
    }
}

/// Undoing a removal whose record can't say whether the course was hidden (hiding it keeps AI
/// out) turns its AI access off; the rest is still the course's own.
#[test]
fn undoing_a_removal_with_a_damaged_record_keeps_ai_out() {
    use pagelamp_core::removal::RemovalReason;

    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    let id = "folder:demo/course/NONE";
    store.set_course_hidden(id, true).unwrap();
    store
        .set_course_policy(id, AiPolicy::LearningAid, None)
        .unwrap();
    for (damage, ai_access, hidden) in [
        ("settings_json", true, true),
        ("json_set(settings_json, '$.hidden', 'yes')", false, false),
    ] {
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        let set = format!("UPDATE course_tombstones SET settings_json = {damage}");
        store.conn().execute(&set, []).unwrap();
        store.undo_removal(id).unwrap();
        let course = store.get_course(id).unwrap().unwrap();
        assert_eq!((course.ai_access, course.hidden), (ai_access, hidden));
        assert_eq!(course.ai_policy, AiPolicy::LearningAid);
    }
}

/// A removal record written before the calendar's origin and fingerprint were kept brings the
/// calendar back as `restored`.
#[test]
fn an_older_removal_record_restores_the_calendar_as_restored() {
    use pagelamp_core::removal::RemovalReason;

    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    let id = "folder:demo/course/CONFIRMED";
    store
        .remove_course(id, RemovalReason::Other, false, false, now)
        .unwrap();
    store.purge_course(id, now, false).unwrap();
    store
        .conn()
        .execute(
            "UPDATE course_tombstones
             SET settings_json = json_remove(settings_json, '$.calendar_origin',
                                             '$.calendar_fingerprint')
             WHERE course_id = ?1",
            [id],
        )
        .unwrap();
    store
        .upsert_course(&CourseUpsert {
            id: id.into(),
            source_id: "folder:demo".into(),
            external_id: id.into(),
            code: Some(id.into()),
            name: "Demo".into(),
            term_start: None,
            term_end: None,
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    store.apply_restored_settings(id, now).unwrap();
    let row: (String, String) = store
        .conn()
        .query_row(
            "SELECT origin, fingerprint FROM course_calendars
             WHERE course_id = ?1 AND state = 'accepted'",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, ("restored".to_string(), "restored".to_string()));
}

/// A doubt about the calendar in force (disputed here) survives removal and restore: the dates
/// came back, not the student's word for them.
#[test]
fn a_restored_calendar_in_doubt_stays_in_doubt() {
    use pagelamp_core::removal::RemovalReason;
    use pagelamp_core::views::calendar_of;

    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    let id = "folder:demo/course/CONFIRMED";
    // A copied calendar, as one course's disputed calendar leaves it in another.
    let open = r#"{"code":"year","segment":0,"date":null,"end":null,"week":null,"evidence":[]}"#;
    for (checks, doubted) in [
        (r#"{"disagrees_with_notes":true}"#.to_string(), true),
        (format!(r#"{{"passing":false,"not_shown":[{open}]}}"#), true),
        (r#"{"disagrees_with_notes":false}"#.to_string(), false),
        // So does that the student saved it.
        (r#"{"saved":true}"#.to_string(), false),
    ] {
        store
            .conn()
            .execute(
                "UPDATE course_calendars SET fingerprint = 'copied', checks_json = ?2
                 WHERE course_id = ?1 AND state = 'accepted'",
                [id, &checks],
            )
            .unwrap();
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        store.purge_course(id, now, false).unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: id.into(),
                source_id: "folder:demo".into(),
                external_id: id.into(),
                code: Some(id.into()),
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store.apply_restored_settings(id, now).unwrap();
        let restored = calendar_of(&store, id).unwrap().unwrap();
        assert!(restored.copied);
        assert_eq!(restored.in_doubt(), doubted);
        assert_eq!(restored.saved, checks.contains("saved"));
    }
}

/// A calendar the scan or a model proposed comes back dates-only (the record keeps no labels
/// or evidence): it keeps its origin but not its reader's fingerprint, so the same materials
/// can be proposed again in full. The student's own and a 0.1 calendar keep theirs (above).
#[test]
fn a_restored_read_calendar_gives_up_its_fingerprint() {
    use pagelamp_core::removal::RemovalReason;

    let (_dir, path) = temp_db();
    version_3_db(&path);
    let store = Store::open(&path).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 10, 19, 12, 0, 0).unwrap();
    // The migrated rows, made into what the scan and an AI reading leave.
    for (id, origin) in [
        ("folder:demo/course/CONFIRMED", "scan"),
        ("folder:demo/course/LEGACY", "ai"),
    ] {
        store
            .conn()
            .execute(
                "UPDATE course_calendars SET origin = ?2, fingerprint = 'candidates-hash'
                 WHERE course_id = ?1 AND state = 'accepted'",
                [id, origin],
            )
            .unwrap();
        store
            .remove_course(id, RemovalReason::Other, false, false, now)
            .unwrap();
        store.purge_course(id, now, false).unwrap();
        store
            .upsert_course(&CourseUpsert {
                id: id.into(),
                source_id: "folder:demo".into(),
                external_id: id.into(),
                code: Some(id.into()),
                name: "Demo".into(),
                term_start: None,
                term_end: None,
                url: None,
                syllabus_text: None,
                lms: Default::default(),
            })
            .unwrap();
        store.apply_restored_settings(id, now).unwrap();
    }
    let mut statement = store
        .conn()
        .prepare(
            "SELECT origin, fingerprint FROM course_calendars WHERE state = 'accepted'
             ORDER BY course_id",
        )
        .unwrap();
    let rows: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        vec![
            ("scan".to_string(), "restored".to_string()),
            ("ai".to_string(), "restored".to_string()),
        ]
    );
}
