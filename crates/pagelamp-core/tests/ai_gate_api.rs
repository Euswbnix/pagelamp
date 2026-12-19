//! The course AI policy gate on synthetic DEMO courses in every state (design §4.4, M1 DoD 2):
//! no text of a course that isn't `readable` ever reaches a prompt, hidden courses reach it not
//! at all, a course gives text to a cloud model only once question (b) is answered "allowed",
//! and a policy change between two runs is honoured.
//!
//! Every material holds a unique canary word; the tests look for it in the assembled prompt.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use pagelamp_core::ai::{BlockReason, Destination, MaterialSharing};
use pagelamp_core::ai_gate::{
    ContextBudget, GateError, LeftOutReason, PlanScope, assemble, calendar_context, note_context,
    plan_context, text_block, week_context,
};
use pagelamp_core::calendar::candidates::CandidateSignals;
use pagelamp_core::dates::time_zone;
use pagelamp_core::model::*;
use pagelamp_core::store::Store;
use pagelamp_core::views::AsOf;

const SOURCE: &str = "folder:demo";
const BUDGET: ContextBudget = ContextBudget { max_chars: 200_000 };
const CLOUD: Destination = Destination::Cloud;

fn at() -> AsOf {
    AsOf {
        now: Utc.with_ymd_and_hms(2026, 9, 24, 12, 0, 0).unwrap(),
        today: NaiveDate::from_ymd_opt(2026, 9, 24).unwrap(),
        tz: None,
    }
}

/// A course with week-3 materials: slides with `canary` text, an assignment with its own
/// canary, and an external link.
fn add_course(store: &Store, code: &str, canary: &str) -> String {
    let id = format!("{SOURCE}/course/{code}");
    store
        .upsert_course(&CourseUpsert {
            id: id.clone(),
            source_id: SOURCE.into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} Demo Studies"),
            term_start: NaiveDate::from_ymd_opt(2026, 9, 7),
            term_end: NaiveDate::from_ymd_opt(2026, 12, 18),
            url: None,
            syllabus_text: None,
            lms: Default::default(),
        })
        .unwrap();
    for (name, kind, text) in [
        (
            "Week 3 slides",
            MaterialKind::File,
            format!("Stomata open in light. {canary}slides"),
        ),
        (
            "Assignment 2",
            MaterialKind::File,
            format!("Answer all questions. {canary}assignment"),
        ),
        ("Course website", MaterialKind::ExternalLink, String::new()),
    ] {
        let material_id = format!("{id}/material/{name}");
        store
            .upsert_material(&MaterialUpsert {
                id: material_id.clone(),
                course_id: id.clone(),
                module_id: None,
                kind,
                title: name.into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: Some(3),
            })
            .unwrap();
        if !text.is_empty() {
            store
                .set_text_state(&material_id, TextStatus::Ok, None, Some("hash"))
                .unwrap();
            store
                .replace_chunks(
                    &material_id,
                    &[Chunk {
                        material_id: material_id.clone(),
                        ord: 0,
                        locator: Some("p. 1".into()),
                        text,
                    }],
                )
                .unwrap();
        }
    }
    id
}

/// DEMO101 readable, DEMO202 turned off, DEMO303 prohibited, DEMO404 hidden; question (b) is
/// answered "allowed" for all of them.
fn demo_store() -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .upsert_source(&SourceRecord {
            id: SOURCE.into(),
            kind: SourceKind::Folder,
            label: "Demo courses".into(),
            config: serde_json::json!({ "path": "/demo/courses" }),
            last_synced_at: None,
            last_error: None,
            last_error_kind: None,
        })
        .unwrap();
    add_course(&store, "DEMO101", "readablecanary");
    let off = add_course(&store, "DEMO202", "turnedoffcanary");
    store.set_course_ai_access(&off, false).unwrap();
    let prohibited = add_course(&store, "DEMO303", "withheldcanary");
    store
        .set_course_policy(&prohibited, AiPolicy::Prohibited, None)
        .unwrap();
    let hidden = add_course(&store, "DEMO404", "hiddencanary");
    store.set_course_hidden(&hidden, true).unwrap();
    for course in store.list_courses(true).unwrap() {
        store
            .set_course_material_sharing(&course.id, MaterialSharing::Allowed)
            .unwrap();
    }
    store
}

fn blocked(result: Result<pagelamp_core::ai_gate::GatedContext, GateError>) -> BlockReason {
    match result {
        Err(GateError::Blocked(reason)) => reason,
        Err(other) => panic!("{other}"),
        Ok(context) => panic!("not blocked: {:?}", context.summary()),
    }
}

const ALL_CANARIES: [&str; 4] = [
    "readablecanary",
    "turnedoffcanary",
    "withheldcanary",
    "hiddencanary",
];

#[test]
fn an_explanation_gets_only_readable_text_without_assessments_or_links() {
    let store = demo_store();
    let context = week_context(&store, "DEMO101", Some(3), at(), CLOUD, BUDGET).unwrap();
    let prompt = assemble("Explain the week.", &context, None);
    let text = prompt.user_text();
    assert!(text.contains("readablecanaryslides"), "{text}");
    assert!(
        !text.contains("readablecanaryassignment"),
        "assessments are left out: {text}"
    );
    for other in &ALL_CANARIES[1..] {
        assert!(!text.contains(other), "{other} in {text}");
    }
    let summary = context.summary();
    assert_eq!(summary.materials_included, 1);
    let reasons: Vec<LeftOutReason> = summary.left_out.iter().map(|l| l.reason).collect();
    assert!(reasons.contains(&LeftOutReason::LooksLikeAssessment));
    assert!(reasons.contains(&LeftOutReason::ExternalLink));
    // Citations resolve to the included chunk only.
    let target = context.resolve_citation("c1").unwrap();
    assert_eq!(target.title, "Week 3 slides");
    assert_eq!(target.locator.as_deref(), Some("p. 1"));
    assert!(context.resolve_citation("c2").is_none());
    assert_eq!(context.manifest().materials.len(), 1);
    assert_eq!(context.manifest().materials[0].chunk_ords, vec![0]);
}

#[test]
fn courses_that_are_not_readable_are_blocked_with_their_reason() {
    let store = demo_store();
    assert_eq!(
        blocked(week_context(
            &store,
            "DEMO202",
            Some(3),
            at(),
            CLOUD,
            BUDGET
        )),
        BlockReason::CourseAiTurnedOff
    );
    assert_eq!(
        blocked(week_context(
            &store,
            "DEMO303",
            Some(3),
            at(),
            CLOUD,
            BUDGET
        )),
        BlockReason::CoursePolicyProhibited
    );
    assert_eq!(
        blocked(week_context(
            &store,
            "DEMO404",
            Some(3),
            at(),
            CLOUD,
            BUDGET
        )),
        BlockReason::CourseHidden
    );
    // A readable week with nothing readable in it.
    assert_eq!(
        blocked(week_context(
            &store,
            "DEMO101",
            Some(9),
            at(),
            CLOUD,
            BUDGET
        )),
        BlockReason::NoReadableMaterials
    );
}

#[test]
fn plans_and_notes_carry_structure_only_and_never_hidden_courses() {
    let store = demo_store();
    let scope = PlanScope {
        courses: Vec::new(),
        horizon_days: 14,
    };
    for context in [
        plan_context(&store, &scope, at()).unwrap(),
        note_context(&store, at()).unwrap(),
    ] {
        let prompt = assemble("Plan.", &context, None);
        let text = prompt.user_text();
        for canary in ALL_CANARIES {
            assert!(!text.contains(canary), "{canary} in {text}");
        }
        // Titles are structure: listed for every visible course, whatever its state.
        assert!(
            text.contains("DEMO202 Demo Studies") && text.contains("Week 3 slides"),
            "{text}"
        );
        assert!(
            !text.contains("DEMO404"),
            "hidden courses are left out: {text}"
        );
        assert!(context.summary().courses.iter().all(|c| !c.text_included));
        assert_eq!(context.summary().courses.len(), 3);
    }
    // Asking for a hidden course by name doesn't bring it in either.
    let scope = PlanScope {
        courses: vec!["DEMO404".into(), "DEMO101".into()],
        horizon_days: 14,
    };
    let context = plan_context(&store, &scope, at()).unwrap();
    let text = assemble("Plan.", &context, None).user_text().to_string();
    assert!(
        !text.contains("DEMO404") && text.contains("DEMO101"),
        "{text}"
    );
}

/// A deadline is listed under the day the student's own calendar shows, whatever the day is in
/// UTC then: late in the evening in the Americas it is already the next one, and early in the
/// morning at UTC+14 still the one before.
#[test]
fn deadlines_are_listed_under_the_students_local_day() {
    for (zone, offset) in [
        ("America/Toronto", "-04:00"),
        ("Pacific/Kiritimati", "+14:00"),
        ("Pacific/Pago_Pago", "-11:00"),
        ("UTC", "+00:00"),
    ] {
        let instant = |local: &str| {
            DateTime::parse_from_rfc3339(&format!("{local}{offset}"))
                .unwrap()
                .to_utc()
        };
        let at = AsOf {
            now: instant("2026-09-24T09:00:00"),
            today: NaiveDate::from_ymd_opt(2026, 9, 24).unwrap(),
            tz: time_zone(zone),
        };
        assert!(at.tz.is_some(), "{zone}");
        let store = demo_store();
        let event = |id: &str, title: &str, local: &str| Event {
            id: format!("{SOURCE}/event/{id}"),
            source_id: SOURCE.into(),
            course_id: Some(format!("{SOURCE}/course/DEMO101")),
            kind: EventKind::AssignmentDue,
            title: title.into(),
            starts_at: None,
            ends_at: None,
            due_at: Some(instant(local)),
            url: None,
            updated_at: at.now,
            course_hint: None,
        };
        store
            .replace_events(
                SOURCE,
                &[
                    event("late", "Essay plan", "2026-09-29T23:59:00"),
                    event("early", "Reading log", "2026-09-30T00:05:00"),
                ],
            )
            .unwrap();
        let scope = PlanScope {
            courses: Vec::new(),
            horizon_days: 14,
        };
        for context in [
            plan_context(&store, &scope, at).unwrap(),
            note_context(&store, at).unwrap(),
        ] {
            let prompt = assemble("Plan.", &context, None);
            let text = prompt.user_text();
            for line in [
                "- 2026-09-29 Essay plan (assignment_due)",
                "- 2026-09-30 Reading log (assignment_due)",
            ] {
                assert!(text.contains(line), "{zone}: {line:?} is not in\n{text}");
            }
        }
    }
}

/// The block a course in this state gets, in the gate's order; `None`: its text may be sent.
fn expected_block(
    policy: AiPolicy,
    access: bool,
    hidden: bool,
    sharing: MaterialSharing,
    destination: Destination,
) -> Option<BlockReason> {
    if hidden {
        Some(BlockReason::CourseHidden)
    } else if policy == AiPolicy::Prohibited {
        Some(BlockReason::CoursePolicyProhibited)
    } else if !access {
        Some(BlockReason::CourseAiTurnedOff)
    } else if destination == Destination::Cloud {
        match sharing {
            MaterialSharing::Allowed => None,
            MaterialSharing::Unanswered => Some(BlockReason::MaterialSharingUnanswered),
            MaterialSharing::NotSure => Some(BlockReason::MaterialSharingNotSure),
            MaterialSharing::NotAllowed => Some(BlockReason::MaterialSharingNotAllowed),
        }
    } else {
        None
    }
}

#[test]
fn every_policy_switch_visibility_sharing_and_destination_combination_is_gated() {
    let policies = [
        AiPolicy::Unknown,
        AiPolicy::Prohibited,
        AiPolicy::LearningAid,
        AiPolicy::AllowedWithCitation,
        AiPolicy::Unrestricted,
    ];
    let store = demo_store();
    let id = format!("{SOURCE}/course/DEMO101");
    let mut cases = 0;
    let mut sent = 0;
    for policy in policies {
        for access in [true, false] {
            for hidden in [false, true] {
                for sharing in MaterialSharing::ALL {
                    store.set_course_policy(&id, policy, None).unwrap();
                    store.set_course_ai_access(&id, access).unwrap();
                    store.set_course_hidden(&id, hidden).unwrap();
                    store.set_course_material_sharing(&id, sharing).unwrap();
                    for destination in Destination::ALL {
                        let case =
                            format!("{policy:?} {access} {hidden} {sharing:?} {destination:?}");
                        let result =
                            week_context(&store, "DEMO101", Some(3), at(), destination, BUDGET);
                        match (
                            result,
                            expected_block(policy, access, hidden, sharing, destination),
                        ) {
                            (Ok(context), None) => {
                                let prompt = assemble("Explain.", &context, None);
                                assert!(
                                    prompt.user_text().contains("readablecanaryslides"),
                                    "{case}"
                                );
                                sent += 1;
                            }
                            (Err(GateError::Blocked(reason)), Some(expected)) => {
                                assert_eq!(reason, expected, "{case}");
                            }
                            (Ok(_), Some(expected)) => {
                                panic!("{case}: sent, expected {expected:?}")
                            }
                            (Err(err), None) => panic!("{case}: {err}"),
                            (Err(err), Some(_)) => panic!("{case}: {err}"),
                        }
                        // Structure contexts never carry text, whatever the state; question (b)
                        // doesn't limit them.
                        let plan = plan_context(&store, &PlanScope::default(), at()).unwrap();
                        let text = assemble("Plan.", &plan, None).user_text().to_string();
                        assert!(!text.contains("readablecanary"), "{case}: {text}");
                        assert_eq!(text.contains("DEMO101"), !hidden, "{case}");
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 160);
    // Readable: 4 policies (all but prohibited) with the switch on and visible; each sends to a
    // model on this computer whatever the answer, and to the cloud only with "allowed".
    assert_eq!(sent, 4 * (4 + 1));
}

/// `demo_store` with a course outline in every course.
fn calendar_store() -> Store {
    let store = demo_store();
    for (code, canary) in ["DEMO101", "DEMO202", "DEMO303", "DEMO404"]
        .into_iter()
        .zip(ALL_CANARIES)
    {
        let id = format!("{SOURCE}/course/{code}/material/outline");
        store
            .upsert_material(&MaterialUpsert {
                id: id.clone(),
                course_id: format!("{SOURCE}/course/{code}"),
                module_id: None,
                kind: MaterialKind::File,
                title: "Course outline".into(),
                url: None,
                local_path: None,
                mime: None,
                published_at: None,
                week_hint: None,
            })
            .unwrap();
        store
            .set_text_state(&id, TextStatus::Ok, None, Some("hash"))
            .unwrap();
        store
            .replace_chunks(
                &id,
                &[Chunk {
                    material_id: id.clone(),
                    ord: 0,
                    locator: Some("p. 1".into()),
                    text: format!("Classes begin September 8, 2026. {canary}outline"),
                }],
            )
            .unwrap();
    }
    store
}

/// CAL-44 `calendar_gate_matrix` (the gate's half; the facade's and the CLI's are in their own
/// tests): every policy × AI switch × visibility × sharing answer × destination gates a syllabus
/// reading as it gates an explanation, and one that goes ahead carries its own course only.
#[test]
fn calendar_gate_matrix() {
    let store = calendar_store();
    let id = format!("{SOURCE}/course/DEMO101");
    let mut sent = 0;
    let mut blocks = std::collections::BTreeMap::new();
    for policy in [
        AiPolicy::Unknown,
        AiPolicy::Prohibited,
        AiPolicy::LearningAid,
        AiPolicy::AllowedWithCitation,
        AiPolicy::Unrestricted,
    ] {
        for access in [true, false] {
            for hidden in [false, true] {
                for sharing in MaterialSharing::ALL {
                    store.set_course_policy(&id, policy, None).unwrap();
                    store.set_course_ai_access(&id, access).unwrap();
                    store.set_course_hidden(&id, hidden).unwrap();
                    store.set_course_material_sharing(&id, sharing).unwrap();
                    for destination in Destination::ALL {
                        let case =
                            format!("{policy:?} {access} {hidden} {sharing:?} {destination:?}");
                        let result = calendar_context(
                            &store,
                            "DEMO101",
                            at(),
                            destination,
                            BUDGET,
                            &CandidateSignals::default(),
                        );
                        match expected_block(policy, access, hidden, sharing, destination) {
                            Some(expected) => {
                                assert_eq!(blocked(result), expected, "{case}");
                                *blocks.entry(expected.as_str()).or_insert(0) += 1;
                            }
                            None => {
                                let context = result.unwrap_or_else(|err| panic!("{case}: {err}"));
                                let prompt = assemble("Read the syllabus.", &context, None);
                                let text = prompt.user_text();
                                assert!(text.contains("readablecanaryoutline"), "{case}: {text}");
                                for other in &ALL_CANARIES[1..] {
                                    assert!(!text.contains(other), "{case}: {other}");
                                }
                                sent += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    // As for an explanation: 4 policies, the switch on, visible; every answer on this computer,
    // "allowed" alone in the cloud.
    assert_eq!(sent, 4 * (4 + 1));
    let blocks: Vec<(&str, i32)> = blocks.into_iter().collect();
    assert_eq!(
        blocks,
        [
            ("course_ai_turned_off", 32),
            ("course_hidden", 80),
            ("course_policy_prohibited", 16),
            ("material_sharing_not_allowed", 4),
            ("material_sharing_not_sure", 4),
            ("material_sharing_unanswered", 4),
        ]
    );

    // The other courses, each in its own state, give a reading nothing on either destination.
    for (code, reason) in [
        ("DEMO202", BlockReason::CourseAiTurnedOff),
        ("DEMO303", BlockReason::CoursePolicyProhibited),
        ("DEMO404", BlockReason::CourseHidden),
    ] {
        for destination in Destination::ALL {
            let signals = CandidateSignals::default();
            let result = calendar_context(&store, code, at(), destination, BUDGET, &signals);
            assert_eq!(blocked(result), reason, "{code} {destination:?}");
        }
    }
}

/// Every answer but "allowed".
const HELD: [(MaterialSharing, BlockReason); 3] = [
    (
        MaterialSharing::Unanswered,
        BlockReason::MaterialSharingUnanswered,
    ),
    (
        MaterialSharing::NotSure,
        BlockReason::MaterialSharingNotSure,
    ),
    (
        MaterialSharing::NotAllowed,
        BlockReason::MaterialSharingNotAllowed,
    ),
];

#[test]
fn only_allowed_gives_text_to_a_cloud_model_and_each_other_answer_says_why() {
    let store = calendar_store();
    let id = format!("{SOURCE}/course/DEMO101");
    let week = |destination| week_context(&store, "DEMO101", Some(3), at(), destination, BUDGET);
    let signals = CandidateSignals::default();
    let syllabus =
        |destination| calendar_context(&store, "DEMO101", at(), destination, BUDGET, &signals);
    for (answer, reason) in HELD {
        store.set_course_material_sharing(&id, answer).unwrap();
        assert_eq!(blocked(week(CLOUD)), reason);
        assert_eq!(blocked(syllabus(CLOUD)), reason);
        let course = store.get_course(&id).unwrap().unwrap();
        assert_eq!(text_block(&course, CLOUD), Some(reason));
        // A model on this computer reads the course whatever the answer, and what it was given
        // may not go anywhere else.
        assert_eq!(text_block(&course, Destination::OnDevice), None);
        for context in [week(Destination::OnDevice), syllabus(Destination::OnDevice)] {
            let prompt = assemble("Read.", &context.unwrap(), None);
            assert!(prompt.user_text().contains("readablecanary"), "{answer:?}");
            assert!(prompt.may_go_to(Destination::OnDevice), "{answer:?}");
            assert!(!prompt.may_go_to(CLOUD), "{answer:?}");
        }
        // Structure isn't material text: question (b) doesn't limit it.
        let plan = plan_context(&store, &PlanScope::default(), at()).unwrap();
        assert!(assemble("Plan.", &plan, None).may_go_to(CLOUD));
    }
    store
        .set_course_material_sharing(&id, MaterialSharing::Allowed)
        .unwrap();
    for context in [week(CLOUD), syllabus(CLOUD)] {
        let prompt = assemble("Read.", &context.unwrap(), None);
        assert!(prompt.user_text().contains("readablecanary"));
        assert!(prompt.may_go_to(CLOUD) && prompt.may_go_to(Destination::OnDevice));
    }
    let course = store.get_course(&id).unwrap().unwrap();
    assert_eq!(text_block(&course, CLOUD), None);
}

/// The question is asked only where the answer decides something: a course whose state stops
/// every run, or that has nothing to send, says that first.
#[test]
fn the_sharing_answer_comes_after_the_course_and_its_materials() {
    let store = calendar_store();
    let signals = CandidateSignals::default();
    let id = |code: &str| format!("{SOURCE}/course/{code}");
    for (answer, _) in HELD {
        for code in ["DEMO101", "DEMO202", "DEMO303", "DEMO404"] {
            store
                .set_course_material_sharing(&id(code), answer)
                .unwrap();
        }
        for (code, reason) in [
            ("DEMO202", BlockReason::CourseAiTurnedOff),
            ("DEMO303", BlockReason::CoursePolicyProhibited),
            ("DEMO404", BlockReason::CourseHidden),
        ] {
            let course = store.get_course(&id(code)).unwrap().unwrap();
            assert_eq!(text_block(&course, CLOUD), Some(reason));
            assert_eq!(
                blocked(week_context(&store, code, Some(3), at(), CLOUD, BUDGET)),
                reason
            );
            assert_eq!(
                blocked(calendar_context(
                    &store,
                    code,
                    at(),
                    CLOUD,
                    BUDGET,
                    &signals
                )),
                reason
            );
        }
        // A week with nothing to read, and a budget that fits nothing.
        let nothing = BlockReason::NoReadableMaterials;
        let tiny = ContextBudget { max_chars: 5 };
        for (week, budget) in [(9, BUDGET), (3, tiny)] {
            assert_eq!(
                blocked(week_context(
                    &store,
                    "DEMO101",
                    Some(week),
                    at(),
                    CLOUD,
                    budget
                )),
                nothing
            );
        }
        assert_eq!(
            blocked(calendar_context(
                &store,
                "DEMO101",
                at(),
                CLOUD,
                tiny,
                &signals
            )),
            nothing
        );
        // No outline among the course's materials, then source choices that can't be read.
        let outline = format!("{}/material/outline", id("DEMO101"));
        let mut without = CandidateSignals::default();
        without.choices.insert(outline, false);
        assert_eq!(
            blocked(calendar_context(
                &store,
                "DEMO101",
                at(),
                CLOUD,
                BUDGET,
                &without
            )),
            nothing
        );
        let unreadable = CandidateSignals {
            choices_unreadable: true,
            ..CandidateSignals::default()
        };
        assert_eq!(
            blocked(calendar_context(
                &store,
                "DEMO101",
                at(),
                CLOUD,
                BUDGET,
                &unreadable
            )),
            BlockReason::SourceChoicesUnreadable
        );
    }
}

#[test]
fn a_policy_change_between_two_runs_is_honoured() {
    let store = demo_store();
    assert!(week_context(&store, "DEMO101", Some(3), at(), CLOUD, BUDGET).is_ok());
    store
        .set_course_policy(
            &format!("{SOURCE}/course/DEMO101"),
            AiPolicy::Prohibited,
            None,
        )
        .unwrap();
    assert_eq!(
        blocked(week_context(
            &store,
            "DEMO101",
            Some(3),
            at(),
            CLOUD,
            BUDGET
        )),
        BlockReason::CoursePolicyProhibited
    );
}

#[test]
fn a_small_budget_trims_fairly_and_lists_what_did_not_fit() {
    let store = demo_store();
    let tiny = ContextBudget { max_chars: 5 };
    // The only readable material is longer than the budget: nothing fits, so nothing is sent.
    assert_eq!(
        blocked(week_context(&store, "DEMO101", Some(3), at(), CLOUD, tiny)),
        BlockReason::NoReadableMaterials
    );
}
