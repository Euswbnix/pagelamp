//! User-facing notices printed by the CLI (edit the wording here; the product and command
//! names come from `pagelamp_core::brand`).

use chrono::NaiveDate;
use pagelamp_app::ApplySkipReason;
use pagelamp_app::ai::{AdminVisibility, CostKind, DisclosureFacts, RetentionFact, TrainingFact};
use pagelamp_core::ai::{AiFeature, BlockReason, MaterialSharing, ModelErrorKind};
use pagelamp_core::brand::{CLI_NAME, PRODUCT_NAME};

/// docs/ARCHITECTURE.md §3 rule 8: shown by `mcp-config` and on the first `… add`.
pub fn ai_disclosure() -> String {
    format!(
        "When you ask your AI app about a course, it reads that course's materials from \
         {PRODUCT_NAME} and sends them to your AI provider under your own account. \
         {PRODUCT_NAME} itself stores nothing remotely. It sends a course's materials to a cloud \
         AI service only if you set one up, say that this is allowed for the course, and start \
         the reading yourself. If you turn on the weekly note for Mondays, {PRODUCT_NAME} also \
         writes one by itself once on a Monday while it's running (when it starts, or within the \
         hour if it's already running), unless you already wrote one that day, and never over your \
         monthly budget. For it, {PRODUCT_NAME} sends the titles and dates of your courses' \
         materials and deadlines and how much of your study plan you've done, but no text from \
         your materials, to the model you chose for weekly notes. Follow each \
         course's AI policy; you can turn sharing off per course \
         (`{CLI_NAME} course ai-access <course> off`)."
    )
}

/// docs/ARCHITECTURE.md §3 rule 2: shown by `canvas add`.
pub fn canvas_personal_use() -> String {
    format!(
        "Canvas access tokens are for your own personal use only: never generate a token for \
         someone else's app, and don't share yours. Tokens expire — Canvas shows the maximum \
         when you create one (often 30–90 days). When sync reports that the token was \
         rejected, create a new one and run `{CLI_NAME} sources update-secret <source id>`. A \
         course folder plus the calendar feed works without any token."
    )
}

/// Where students create a token (shown right before the token prompt).
pub const CANVAS_TOKEN_HOWTO: &str = "Canvas: Account → Settings → Approved Integrations → + New \
    Access Token (fill in a purpose and an expiry; copy it right away).";

/// Shown before downloading Canvas files (leader research, 2026-09-25).
pub const CANVAS_DOWNLOAD_NOTICE: &str = "Downloading files through Canvas can count as viewing \
    them (e.g. module 'must view' requirements).";

/// Printed after the snippets (each client's notes say how to load it, e.g. quit Claude
/// Desktop first, so no generic "restart" line here).
pub fn try_prompt() -> String {
    format!("Try: \"Using {PRODUCT_NAME}, where is each of my courses this week?\"")
}

// ----- models PageLamp calls itself (`ai …`) ----------------------------------------------------

/// What a backend is sent and what happens to it, before its first use (design §3.8): the
/// facts from the facade plus the fixed limitations-and-risks and ownership paragraphs.
/// `checked`: where the model runs was asked of the server (`ai use` without --no-check).
pub fn disclosure(facts: &DisclosureFacts, checked: bool) -> String {
    let name = &facts.recipient.name;
    let mut lines = vec![format!("What {PRODUCT_NAME} sends to {name}:")];
    lines.push(
        "  • Your courses' names, term dates and current weeks, the titles, dates and week numbers \
         of their modules, materials, class events and deadlines, and for explanations and course \
         calendars the text of course materials."
            .to_string(),
    );
    lines.push(format!(
        "  • A study plan or a weekly note covers several courses, also those AI may not read \
         (which it says; their titles and dates go, never their text), and sends \
         {PRODUCT_NAME}'s ids, which include your Canvas site's address or your folder and file \
         names. They also send the deadlines in your calendar that no course is linked to. An \
         entry whose title has a word such as quiz, test, exam, due or submit counts as one, even \
         if it is your own (\"Eye exam\"). A study plan also sends the days it covers, your study \
         hours and days off, and what you type with --note; a weekly note, how much of your study \
         plan you've done and what it has for today."
    ));
    lines.push(if facts.cost == CostKind::CloudViaLocal {
        format!(
            "  • {name} runs on this computer, but {PRODUCT_NAME} can't confirm that this model \
             does: {name} may pass what {PRODUCT_NAME} sends it on to a cloud service (Ollama \
             does this for its cloud models). {}{}",
            if checked {
                "The"
            } else {
                "If it runs this model in the cloud, the"
            },
            only_allowed()
        )
    } else if facts.on_device {
        format!("  • {name} runs on this computer: nothing leaves it.")
    } else {
        let terms = facts
            .recipient
            .terms_url
            .as_deref()
            .map(|url| format!(" ({url})"))
            .unwrap_or_default();
        format!(
            "  • It goes to {name} under your account and {name}'s terms{terms}. The{}",
            only_allowed()
        )
    });
    lines.push(match &facts.training {
        TrainingFact::NoTraining => format!("  • Training: {name} says it doesn't train on it."),
        TrainingFact::MayTrain {
            how_to_turn_off_url,
        } => format!(
            "  • Training: {name} may train its models on it{}.",
            how_to_turn_off_url
                .as_deref()
                .map(|url| format!(" (to turn that off: {url})"))
                .unwrap_or_default()
        ),
        TrainingFact::MayTrainFreeTier => format!(
            "  • Training: on a free tier, {name} may train on it and people may review it."
        ),
        TrainingFact::Unknown => format!("  • Training: unknown; check {name}'s terms."),
    });
    lines.push(match facts.retention {
        RetentionFact::NotStored => "  • Storage: not kept after the answer.".to_string(),
        RetentionFact::StoredDays { days } => format!("  • Storage: kept up to {days} days."),
        RetentionFact::ProviderTerms => format!("  • Storage: as {name}'s terms say."),
        RetentionFact::OnDevice => "  • Storage: stays on this computer.".to_string(),
    });
    match facts.admin_visibility {
        AdminVisibility::Yes => lines.push(
            "  • Your account is a school or workspace account: its administrators can see what \
             is sent, including text from your course materials."
                .to_string(),
        ),
        AdminVisibility::Unknown => lines.push(
            "  • If your account is an Edu or workspace account, its administrators may be able \
             to see what is sent, including text from your course materials."
                .to_string(),
        ),
        AdminVisibility::No => {}
    }
    if let Some(age) = facts.min_age {
        lines.push(format!(
            "  • Age: you must be at least {age}{}.",
            if facts.guardian_permission {
                ", and under 18 you need a parent's or guardian's permission"
            } else {
                ""
            }
        ));
    }
    lines.push(match facts.cost {
        CostKind::ApiBilling => format!(
            "  • Cost: billed to your API account. {PRODUCT_NAME} estimates each run first and \
                 stops runs that could go over your monthly budget (`{CLI_NAME} ai budget`), except \
                 with a model it has no price for."
        ),
        CostKind::PlanCredits => "  • Cost: counts against your plan's usage limits.".into(),
        CostKind::FreeOnDevice => "  • Cost: free; it runs on this computer.".into(),
        CostKind::CloudViaLocal => format!(
            "  • Cost: unknown to {PRODUCT_NAME}; if {name} runs it in the cloud, that service \
             may charge for it."
        ),
        CostKind::SelfHosted => "  • Costs, if any, are set by whoever runs this server.".into(),
    });
    if let Some(location) = &facts.location {
        lines.push(format!("  • Processed in: {location}."));
    }
    lines.push(String::new());
    lines.push(
        "Generative AI can be wrong: check what it says against your course materials. It \
         doesn't replace your instructors' rules for their courses."
            .to_string(),
    );
    lines.push(
        "Course materials, and anything made from them, remain your institution's and your \
         instructors'."
            .to_string(),
    );
    lines.join("\n")
}

/// The end of "The …" in a note about a model in the cloud: question (b)'s rule.
fn only_allowed() -> String {
    format!(
        " text of a course's materials is only sent once you answered allowed for the course \
         (`{CLI_NAME} course sharing`)."
    )
}

/// Before both notes of an Ollama model chosen with `--no-check`.
pub fn either_place(name: &str) -> String {
    format!(
        "{PRODUCT_NAME} asks {name} where it runs this model before each reading. Both notes \
         below are accepted now: the first applies if it runs the model on this computer, the \
         second if it runs it in the cloud."
    )
}

/// Before the first use of a model without a known price (`unchecked`: the model list wasn't
/// asked, so it may well have one).
pub fn unpriced_model(unchecked: bool) -> String {
    format!(
        "{} {PRODUCT_NAME} can't estimate its cost beforehand, so the monthly budget can't stop its \
         runs. Its cost counts toward the budget only with OpenRouter, which says what it charged; \
         with others, check the usage on the provider's own site.",
        if unchecked {
            format!("If {PRODUCT_NAME} doesn't know this model's price,")
        } else {
            format!("{PRODUCT_NAME} doesn't know this model's price:")
        }
    )
}

pub const REMOVE_ALL_AI_DATA: &str = "Remove all AI data: providers and their keys, model \
    choices, acknowledgements, usage records, generated texts, the calendar proposals PageLamp's \
    AI read that you haven't accepted, and the pre-update database backup? A calendar you \
    accepted keeps its AI label. Proposals your own AI app sent stay.";

/// `ai use` and `ai estimate` for a feature this build doesn't run; `here`: the ones it runs.
pub fn feature_not_here(feature: AiFeature, here: &str) -> String {
    let name = match feature {
        AiFeature::StudyPlan => "study plans",
        AiFeature::WeeklyExplanation => "weekly explanations",
        AiFeature::WeeklyNote => "weekly notes",
        AiFeature::CourseCalendar => "syllabus reading",
    };
    // Not "doesn't have": study plans made by the student's own AI app are in every version.
    format!(
        "this version of {PRODUCT_NAME} doesn't use a model for {name} yet. AI features here: {here}."
    )
}

/// Why a syllabus reading wouldn't start: it has no week, so "nothing to read" isn't about one.
pub fn reading_block_reason(reason: BlockReason) -> String {
    match reason {
        BlockReason::NoReadableMaterials => format!(
            "there is no readable outline or schedule (`{CLI_NAME} course calendar <course>` \
             lists the materials a reading uses)."
        ),
        _ if reason.awaits_sharing_answer() => format!(
            "{} `{CLI_NAME} course calendar <course>` lists what a reading would send.",
            block_reason(reason)
        ),
        _ => block_reason(reason),
    }
}

/// What the student removed from a course's syllabus readings can't be read, so a reading (the
/// scan too) uses nothing.
pub fn sources_unreadable() -> String {
    format!(
        "{PRODUCT_NAME} can't read which of this course's materials you left out, so a reading \
         uses none of them."
    )
}

/// Why a run wouldn't start (`BlockReason`), with the command that changes it.
pub fn block_reason(reason: BlockReason) -> String {
    match reason {
        BlockReason::CoursePolicyProhibited => {
            "the course's AI policy prohibits AI use.".to_string()
        }
        BlockReason::CourseAiTurnedOff => {
            format!("AI access is off for this course (`{CLI_NAME} course ai-access <course> on`).")
        }
        BlockReason::CourseHidden => {
            format!("the course is hidden (`{CLI_NAME} course show <course>`).")
        }
        BlockReason::NoReadableMaterials => {
            "there are no readable materials for that week.".to_string()
        }
        BlockReason::MaterialSharingUnanswered => format!(
            "you haven't said yet whether this course's materials may be shared with an AI \
             service, and this model runs in the cloud, so none of their text is sent. Check the \
             syllabus or ask your instructor, then answer: `{CLI_NAME} course sharing <course> \
             allowed` (or `not-allowed`). Or choose a model on this computer."
        ),
        BlockReason::MaterialSharingNotSure => format!(
            "you weren't sure whether this course's materials may be shared with an AI service, \
             and this model runs in the cloud, so none of their text is sent. Once you know, \
             answer: `{CLI_NAME} course sharing <course> allowed` (or `not-allowed`). Or choose a \
             model on this computer."
        ),
        BlockReason::MaterialSharingNotAllowed => format!(
            "you answered that this course's materials may not be shared with an AI service, and \
             this model runs in the cloud, so none of their text is sent (`{CLI_NAME} course \
             sharing <course> allowed` if that has changed, or choose a model on this computer)."
        ),
        BlockReason::SourceChoicesUnreadable => sources_unreadable(),
        BlockReason::CodingPlanKey => {
            "coding-plan keys may only be used in the vendor's own coding tools.".to_string()
        }
        BlockReason::DisclosureNotAcknowledged => format!(
            "you haven't accepted what this model is sent where it runs (`{CLI_NAME} ai use \
             <feature> <provider> <model>`, without --no-check, shows it)."
        ),
        BlockReason::NoModelChosen => format!(
            "no model is chosen for this feature (`{CLI_NAME} ai use <feature> <provider> <model>`)."
        ),
        BlockReason::BudgetReached => {
            format!("it could go over this month's budget (`{CLI_NAME} ai budget`).")
        }
        BlockReason::PriceUnknownNotAcknowledged => format!(
            "{PRODUCT_NAME} doesn't know this model's price and you haven't accepted that \
             (`{CLI_NAME} ai use …`)."
        ),
        BlockReason::WeeklyRunCapReached => "this week's run limit is reached.".to_string(),
        BlockReason::BackendDisabledInThisBuild => {
            "this way of using a model isn't available in this build.".to_string()
        }
        BlockReason::NothingToWrite => {
            "there is nothing to write about: no active course, no deadline in the next 7 days and \
             no study plan item."
                .to_string()
        }
        BlockReason::NoCourseToPlan => format!(
            "there is no active course to plan for, and hidden courses are skipped \
             (`--course <course>` plans a course you name; `{CLI_NAME} course show <course>` \
             shows a hidden one)."
        ),
        // Only runs that nobody started: none of the command's.
        BlockReason::KeychainAsks => format!(
            "the keychain asks before {PRODUCT_NAME} may read the API key, and nobody was there to \
             answer."
        ),
    }
}

/// Whether the student's secrets are in a Linux keyring, which waits to be unlocked. (macOS asks
/// for one program and one entry; Windows never does.)
pub const KEYRING: bool = cfg!(target_os = "linux");

/// A source that an automatic sync left out; `what`: its token or its address.
pub fn source_waits(what: &str, keyring: bool) -> String {
    if keyring {
        format!(
            "Waits for you: your keyring is locked, so {PRODUCT_NAME} can't read its {what}. Sync \
             it in the app and unlock the keyring."
        )
    } else {
        format!(
            "Waits for you: the keychain asks before {PRODUCT_NAME} may read its {what}. Sync it \
             in the app to answer."
        )
    }
}

/// The same of a provider's API key, among its other facts.
pub fn key_waits(keyring: bool) -> &'static str {
    if keyring {
        "your keyring is locked, and its key is in it"
    } else {
        "the keychain asks before its key is read"
    }
}

/// A model error (`ModelErrorKind`) in a few words.
pub fn model_error(kind: ModelErrorKind) -> &'static str {
    match kind {
        ModelErrorKind::NotSignedIn => "not signed in",
        ModelErrorKind::AuthRejected => "the key was rejected",
        ModelErrorKind::KeyNeedsWorkspace => {
            "the key covers a whole organization; create one for a single workspace in the \
             Claude Console"
        }
        ModelErrorKind::BillingOrQuota => "out of credit or over a spending limit",
        ModelErrorKind::UsageLimit => "the plan's usage limit is reached",
        ModelErrorKind::RateLimited => "too many requests; try again shortly",
        ModelErrorKind::Overloaded => "the service is overloaded or failing",
        ModelErrorKind::InvalidRequest => "the service rejected the request",
        ModelErrorKind::ModelNotFound => "the provider doesn't have that model",
        ModelErrorKind::ContextTooLong => "too much text for the model",
        ModelErrorKind::Refused => "the model declined to answer",
        ModelErrorKind::ContentFiltered => "the provider's content filter stopped the answer",
        ModelErrorKind::CutOff => "the answer was too long and was cut off",
        ModelErrorKind::Network => "couldn't reach the provider",
        ModelErrorKind::Timeout => "the provider took too long",
        ModelErrorKind::BadOutput => "the answer couldn't be used",
        ModelErrorKind::RuntimeMissing => "the local runtime isn't installed",
        ModelErrorKind::RuntimeVerifyFailed => "the downloaded runtime failed its check",
        ModelErrorKind::RuntimeOutdated => "the local runtime needs an update",
        ModelErrorKind::Unsupported => "the model can't do this",
    }
}

/// `text` with the course its commands are about in place of `<course>`.
pub fn for_course(text: &str, course: &str) -> String {
    text.replace("<course>", &shell_arg(course))
}

/// After `course term --start/--end`: the dates the course has now, the one kept included.
pub fn term_dates(first: Option<NaiveDate>, last: Option<NaiveDate>) -> String {
    let day = |date: Option<NaiveDate>| date.map_or("not set".to_string(), |d| d.to_string());
    format!(
        "Your dates for the course: first day of classes {}, last day of classes {}.",
        day(first),
        day(last)
    )
}

/// `course term` for a course with a calendar of its own, which counts instead of dates set here.
pub fn own_calendar_counts(course: &str) -> String {
    format!(
        "A calendar of the course's own counts its weeks, so dates set here would change nothing. \
         Nothing was saved. `{CLI_NAME} course calendar {}` shows that calendar, and any proposal \
         to accept in its place.",
        shell_arg(course)
    )
}

/// After `course term` kept a date from PageLamp 0.1 that the student never checked. `option`
/// is the one that changes it.
pub fn unchecked_date_kept(option: &str, kept: NaiveDate) -> String {
    format!(
        "Please check the date that was kept, {kept}: it was set in {PRODUCT_NAME} 0.1 and counts \
         as confirmed by you from now on. To change it: {CLI_NAME} course term <course> {option} \
         <date>"
    )
}

/// The word `course sharing` takes for an answer ("unanswered" has none).
pub fn sharing_word(answer: MaterialSharing) -> &'static str {
    match answer {
        MaterialSharing::Unanswered => "not answered yet",
        MaterialSharing::Allowed => "allowed",
        MaterialSharing::NotSure => "not-sure",
        MaterialSharing::NotAllowed => "not-allowed",
    }
}

/// What an answer to "may this course's materials be shared with an AI service?" does.
pub fn sharing_meaning(answer: MaterialSharing) -> String {
    match answer {
        MaterialSharing::Allowed => format!(
            "{PRODUCT_NAME} may send this course's material text to the cloud model you chose, \
             when you ask it to read the course."
        ),
        MaterialSharing::Unanswered | MaterialSharing::NotSure => format!(
            "{PRODUCT_NAME} holds this course's material text back from cloud models until you \
             answer allowed."
        ),
        MaterialSharing::NotAllowed => format!(
            "{PRODUCT_NAME} won't send this course's material text to cloud models it runs."
        ),
    }
}

/// What question (b) is not about.
pub const SHARING_SCOPE: &str =
    "Models on this computer and your own AI app (over MCP) are not affected.";

/// The automatic sync setting in words (`status`, `sync --auto`).
pub fn auto_sync(setting: pagelamp_core::auto_sync::AutoSync) -> &'static str {
    use pagelamp_core::auto_sync::AutoSync;
    match setting {
        AutoSync::Off => "off (PageLamp syncs only when you start a sync)",
        AutoSync::Daily => "once a day, while the PageLamp app is running",
        AutoSync::TwiceDaily => "twice a day, while the PageLamp app is running",
    }
}

/// The second line of a course in the sync summary: what a Canvas sync found through links,
/// what it noted as not read, and which lists the course hides. `None` when there is nothing
/// to say.
pub fn coverage_line(course: &pagelamp_core::source::CourseSyncSummary) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let hidden = match (course.pages_hidden, course.files_hidden) {
        (true, true) => Some("Pages and Files lists hidden"),
        (true, false) => Some("Pages list hidden"),
        (false, true) => Some("Files list hidden"),
        (false, false) => None,
    };
    parts.extend(hidden.map(str::to_string));
    if course.linked_pages > 0 || course.linked_files > 0 {
        parts.push(format!(
            "found through links: {} page(s), {} file(s)",
            course.linked_pages, course.linked_files
        ));
    }
    if course.not_read > 0 {
        parts.push(format!("{} not read", course.not_read));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// `text` as one shell argument: bare when it is plain, in double quotes when nothing in it
/// means anything there (bash, zsh, PowerShell and cmd read them alike), else in single quotes
/// (POSIX shells).
fn shell_arg(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:@+,=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else if !text.contains(['"', '$', '`', '\\', '!', '%']) {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// `course copy-dates`: a course the dates weren't copied to (by its code), and why.
pub fn copy_skipped(reason: ApplySkipReason, course: &str) -> String {
    let why = match reason {
        ApplySkipReason::NotSameSession => "not a course of the same session".to_string(),
        ApplySkipReason::FromCourse => "it is the course to copy from".to_string(),
        ApplySkipReason::NoDates => "the course to copy from has no dates you set".to_string(),
        ApplySkipReason::StartsLate => {
            "the dates of the course to copy from start later than the term".to_string()
        }
        ApplySkipReason::DatesNotConfirmed => format!(
            "the dates of the course to copy from were set in {PRODUCT_NAME} 0.1 and never \
             confirmed: save them with `{CLI_NAME} course term` first"
        ),
        ApplySkipReason::OwnCalendar => {
            let arg = shell_arg(course);
            format!(
                "its dates come from a calendar of its own (`{CLI_NAME} course calendar \
                 {arg}`), which a copy doesn't change."
            )
        }
        ApplySkipReason::UnknownCourse => "no such course".to_string(),
    };
    format!("  Skipped {course}: {why}")
}

#[cfg(test)]
mod tests {
    use pagelamp_app::ApplySkipReason;
    use pagelamp_app::ai::{
        AdminVisibility, CostKind, DisclosureFacts, Recipient, RetentionFact, TrainingFact,
    };
    use pagelamp_core::ai::{BlockReason, MaterialSharing};
    use pagelamp_core::source::CourseSyncSummary;

    use super::{
        block_reason, copy_skipped, coverage_line, disclosure, for_course, key_waits,
        reading_block_reason, sharing_meaning, source_waits,
    };

    /// On Linux it is the keyring that waits to be unlocked, not a question about one entry.
    #[test]
    fn a_locked_keyring_has_words_of_its_own() {
        for said in [source_waits("token", true), key_waits(true).to_string()] {
            assert!(said.contains("keyring is locked") && !said.contains("keychain"));
        }
        for said in [source_waits("token", false), key_waits(false).to_string()] {
            assert!(said.contains("keychain asks before") && !said.contains("keyring"));
        }
        assert!(source_waits("address", true).contains("can't read its address"));
    }

    /// Question (b)'s reasons say that no text is sent, and the exact command that answers, with
    /// the course as one argument; a reading that waits for it also where to see what it sends.
    #[test]
    fn what_waits_for_the_sharing_answer_names_the_commands() {
        let course = "DEM240H7 F LEC0101 20289";
        let mut waiting = Vec::new();
        for reason in BlockReason::ALL {
            let explained = for_course(&block_reason(reason), course);
            let reading = for_course(&reading_block_reason(reason), course);
            assert!(!explained.contains("<course>") && !reading.contains("<course>"));
            let answers = format!("`pagelamp course sharing \"{course}\" allowed`");
            let lists = format!("`pagelamp course calendar \"{course}\"` lists what");
            let about_sharing = reason.as_str().starts_with("material_sharing_");
            for text in [&explained, &reading] {
                assert_eq!(text.contains(&answers), about_sharing, "{text}");
                assert_eq!(
                    text.contains("none of their text is sent"),
                    about_sharing,
                    "{text}"
                );
            }
            assert!(!explained.contains(&lists), "{explained}");
            assert_eq!(reading.contains(&lists), reason.awaits_sharing_answer());
            if reason.awaits_sharing_answer() {
                waiting.push(reason.as_str());
            }
        }
        assert_eq!(
            waiting,
            ["material_sharing_unanswered", "material_sharing_not_sure"]
        );
    }

    /// Only "allowed" is said to send anything.
    #[test]
    fn each_sharing_answer_says_what_it_does_in_a_sentence() {
        for answer in MaterialSharing::ALL {
            let meaning = sharing_meaning(answer);
            assert_eq!(meaning.matches(". ").count(), 0, "one sentence: {meaning}");
            let sends = meaning.starts_with("PageLamp may send");
            assert_eq!(sends, answer == MaterialSharing::Allowed, "{meaning}");
        }
    }

    /// The note of each kind of model, by what a run costs and whether it runs here.
    fn notes() -> Vec<(CostKind, bool, String)> {
        [
            (CostKind::FreeOnDevice, true),
            (CostKind::ApiBilling, false),
            (CostKind::PlanCredits, false),
            (CostKind::SelfHosted, false),
            (CostKind::CloudViaLocal, false),
        ]
        .into_iter()
        .map(|(cost, on_device)| {
            let facts = DisclosureFacts {
                version: 1,
                sends: Vec::new(),
                recipient: Recipient {
                    name: "Demo AI".into(),
                    terms_url: None,
                },
                training: TrainingFact::Unknown,
                retention: RetentionFact::ProviderTerms,
                admin_visibility: AdminVisibility::No,
                min_age: None,
                guardian_permission: false,
                cost,
                on_device,
                location: None,
            };
            (cost, on_device, disclosure(&facts, true))
        })
        .collect()
    }

    /// The note of a model in the cloud says the rule of question (b); one here needs none.
    #[test]
    fn only_a_cloud_model_s_note_speaks_of_the_sharing_answer() {
        let rule = "is only sent once you answered allowed for the course";
        for (_, on_device, note) in notes() {
            assert_eq!(note.contains(rule), !on_device, "{note}");
        }
    }

    /// The budget stops nothing of a model without a price, and the note that promises the budget
    /// says so.
    #[test]
    fn the_note_that_promises_the_budget_says_what_it_can_t_stop() {
        for (cost, _, note) in notes() {
            let promises = note.contains("could go over your monthly budget");
            assert_eq!(promises, matches!(cost, CostKind::ApiBilling), "{note}");
            let excepts = note.contains(", except with a model it has no price for.");
            assert_eq!(excepts, promises, "{note}");
        }
    }

    #[test]
    fn a_course_with_a_calendar_is_skipped_with_the_command_that_shows_it() {
        assert_eq!(
            copy_skipped(ApplySkipReason::OwnCalendar, "DEM240H7 F LEC0101 20289"),
            "  Skipped DEM240H7 F LEC0101 20289: its dates come from a calendar of its own \
             (`pagelamp course calendar \"DEM240H7 F LEC0101 20289\"`), which a copy doesn't \
             change."
        );
        assert_eq!(
            super::shell_arg("Demo & Co's $HOME"),
            r#"'Demo & Co'\''s $HOME'"#
        );
        assert_eq!(super::shell_arg("Field (Lab)"), r#""Field (Lab)""#);
        assert_eq!(
            copy_skipped(ApplySkipReason::OwnCalendar, "DEMO101"),
            "  Skipped DEMO101: its dates come from a calendar of its own (`pagelamp course \
             calendar DEMO101`), which a copy doesn't change."
        );
    }

    #[test]
    fn the_coverage_line_says_only_what_there_is_to_say() {
        let quiet = CourseSyncSummary {
            course: "DEMO101".into(),
            pages: 3,
            files: 2,
            ..CourseSyncSummary::default()
        };
        assert_eq!(coverage_line(&quiet), None);
        let hidden = CourseSyncSummary {
            linked_pages: 2,
            linked_files: 3,
            not_read: 14,
            pages_hidden: true,
            files_hidden: true,
            ..quiet.clone()
        };
        assert_eq!(
            coverage_line(&hidden).as_deref(),
            Some(
                "Pages and Files lists hidden · found through links: 2 page(s), 3 file(s) · \
                 14 not read"
            )
        );
        let one = CourseSyncSummary {
            files_hidden: true,
            not_read: 1,
            ..quiet
        };
        assert_eq!(
            coverage_line(&one).as_deref(),
            Some("Files list hidden · 1 not read")
        );
    }
}
