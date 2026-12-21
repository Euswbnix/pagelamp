//! iCalendar feed source (see the crate docs): fetch → parse VEVENTs → `Event`s.
//!
//! The feed URL is a SECRET (Canvas feed URLs embed a private token): it is never logged and
//! never appears in an error message — reqwest errors are stripped of their URL.
//! RRULE recurrences are not expanded (v0.1): a recurring event contributes its first
//! occurrence only, which is enough for deadlines (Canvas emits one VEVENT per due date).

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveTime, TimeDelta, TimeZone, Utc};
use icalendar::{CalendarDateTime, Component, DatePerhapsTime};
use pagelamp_core::Store;
use pagelamp_core::calendar_entry::{
    assignment_kind, canvas_feed_kind, described_kind, kind_behind_a_code, meeting_kind, named_kind,
};
use pagelamp_core::dates::{end_of_day, local_to_utc, time_zone};
use pagelamp_core::ingest::sha256_hex;
use pagelamp_core::model::{Course, Event, EventKind, course_for_hint};
use pagelamp_core::source::{ProgressFn, SourceError, SyncProgress, SyncStage};
use pagelamp_core::views::AsOf;
use regex::Regex;

use crate::IcalSyncReport;

/// Largest feed we accept.
pub(crate) const MAX_FEED_BYTES: usize = 10 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Canvas appends the course in brackets: "Assignment 1 [DEMO101 F LEC0101]". A course's code can
/// have brackets itself: "Assignment 1 [DEMO101 [2026F]]".
static BRACKET_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\[((?:[^\[\]]|\[[^\[\]]*\])+)\]\s*$").expect("valid regex"));

/// `webcal://` → `https://`; https required except http for localhost (tests). Errors are
/// `Other` with a message that never repeats the URL.
pub(crate) fn normalize_feed_url(input: &str) -> Result<String, SourceError> {
    let input = input.trim();
    let rewritten = match input.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("webcal") => format!("https://{rest}"),
        _ => input.to_string(),
    };
    let invalid = || {
        SourceError::other(
            "That is not a valid calendar feed URL (it should start with https:// or webcal://).",
        )
    };
    let url = url::Url::parse(&rewritten).map_err(|_| invalid())?;
    let local = is_loopback(&url);
    match url.scheme() {
        "https" => {}
        "http" if local => {}
        _ => return Err(invalid()),
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(invalid());
    }
    Ok(url.to_string())
}

/// Redirects to follow at most.
const MAX_REDIRECTS: usize = 5;

/// Why a redirect of the feed was not followed (carried inside reqwest's error, see
/// `request_error`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RedirectRefusal {
    TooMany,
    Insecure,
}

impl std::fmt::Display for RedirectRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RedirectRefusal::TooMany => "too many redirects",
            RedirectRefusal::Insecure => "redirect to an insecure address",
        })
    }
}

impl std::error::Error for RedirectRefusal {}

/// Only this computer may be reached over plain http (tests); exact host names only.
fn is_loopback(url: &url::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Whether the feed may be redirected to `next`, given the URLs requested so far (the
/// original first): at most `MAX_REDIRECTS` redirects, always to https — except from plain
/// http on this computer to plain http on this computer (tests), so https never steps down.
pub(crate) fn redirect_refusal(next: &url::Url, previous: &[url::Url]) -> Option<RedirectRefusal> {
    if previous.len() > MAX_REDIRECTS {
        return Some(RedirectRefusal::TooMany);
    }
    let from_local_http = previous
        .last()
        .is_some_and(|p| p.scheme() == "http" && is_loopback(p));
    match next.scheme() {
        "https" => None,
        "http" if is_loopback(next) && from_local_http => None,
        _ => Some(RedirectRefusal::Insecure),
    }
}

/// Follow redirects per `redirect_refusal`. The feed URL is a secret, so no `Referer` is ever
/// sent either (reqwest would copy the full previous URL into it; see `fetch_ical`).
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match redirect_refusal(attempt.url(), attempt.previous()) {
            None => attempt.follow(),
            Some(refusal) => attempt.error(refusal),
        }
    })
}

pub(crate) async fn fetch_ical(feed_url: &str) -> Result<String, SourceError> {
    let url = normalize_feed_url(feed_url)?;
    let mut builder = reqwest::Client::builder();
    // A feed on this computer is fetched directly: its address is a secret, and an HTTP proxy
    // would get it.
    if url::Url::parse(&url).is_ok_and(|url| is_loopback(&url)) {
        builder = builder.no_proxy();
    }
    let client = builder
        .timeout(FETCH_TIMEOUT)
        .redirect(redirect_policy())
        .referer(false)
        .user_agent(format!(
            "{}/{}",
            pagelamp_core::brand::PRODUCT_NAME,
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .map_err(|err| {
            SourceError::other(format!(
                "could not start an HTTP client: {}",
                err.without_url()
            ))
        })?;
    let mut response = client.get(&url).send().await.map_err(request_error)?;
    let status = response.status();
    match status.as_u16() {
        200..=299 => {}
        401 | 403 => {
            return Err(SourceError::auth(
                "The calendar feed URL was rejected (it may have been reset). Copy a fresh feed URL and update it.",
            ));
        }
        404 | 410 => {
            return Err(SourceError::not_found(
                "The calendar feed no longer exists. Copy a fresh feed URL and update it.",
            ));
        }
        429 => {
            return Err(SourceError::rate_limited(
                "The calendar server is limiting requests. Try again later.",
            ));
        }
        // The server is having trouble: it may pass by itself, like a network failure.
        code @ 500..=599 => {
            return Err(SourceError::network(format!(
                "The calendar server answered HTTP {code}."
            )));
        }
        code => {
            return Err(SourceError::other(format!(
                "The calendar server answered HTTP {code}."
            )));
        }
    }
    let too_large = || {
        SourceError::other(format!(
            "The calendar feed is larger than {} MB.",
            MAX_FEED_BYTES / (1024 * 1024)
        ))
    };
    if response
        .content_length()
        .is_some_and(|len| len > MAX_FEED_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if body.len() + chunk.len() > MAX_FEED_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    if !text.to_ascii_uppercase().contains("BEGIN:VCALENDAR") {
        return Err(SourceError::other(
            "This URL did not return a calendar (iCalendar) feed.",
        ));
    }
    Ok(text)
}

/// Classify a reqwest failure without ever including the URL.
fn request_error(err: reqwest::Error) -> SourceError {
    // A refused redirect: fixed texts (the error would name the URL), and the entered URL
    // is unusable rather than the server unreachable.
    let mut source = std::error::Error::source(&err);
    while let Some(inner) = source {
        if let Some(refusal) = inner.downcast_ref::<RedirectRefusal>() {
            return SourceError::invalid_input(match refusal {
                RedirectRefusal::TooMany => "The calendar feed redirected too many times.",
                RedirectRefusal::Insecure => {
                    "The calendar feed redirected to an insecure (http) address."
                }
            });
        }
        source = inner.source();
    }
    let network = err.is_timeout() || err.is_connect() || err.is_request();
    let detail = err.without_url().to_string();
    if network {
        SourceError::network(format!("Could not reach the calendar server ({detail})."))
    } else {
        SourceError::other(format!("Downloading the calendar feed failed ({detail})."))
    }
}

pub(crate) async fn sync_ical(
    db_path: &Path,
    source_id: &str,
    feed_url: &str,
    progress: ProgressFn<'_>,
) -> Result<IcalSyncReport, SourceError> {
    progress(SyncProgress::Step {
        message: "Downloading the calendar feed".into(),
        current: None,
        total: None,
        stage: Some(SyncStage::DownloadingFeed),
        course: None,
    });
    let ics = fetch_ical(feed_url).await?;
    let db = db_path.to_path_buf();
    let known = blocking(move || Ok(Store::open(&db)?.list_courses(true)?)).await?;
    let parsed = parse_local(source_id, &ics, &known)?;
    let mut report = IcalSyncReport {
        events: parsed.events.len(),
        matched_to_courses: parsed
            .events
            .iter()
            .filter(|e| e.course_id.is_some())
            .count(),
        warnings: Vec::new(),
    };
    if parsed.skipped_without_date > 0 {
        let message = format!(
            "{} calendar entries without a date were skipped",
            parsed.skipped_without_date
        );
        progress(SyncProgress::Warning(message.clone()));
        report.warnings.push(message);
    }
    progress(SyncProgress::Step {
        message: format!("Saving {} calendar events", parsed.events.len()),
        current: None,
        total: Some(u32::try_from(parsed.events.len()).unwrap_or(u32::MAX)),
        stage: Some(SyncStage::SavingEvents),
        course: None,
    });
    let (db, source) = (db_path.to_path_buf(), source_id.to_string());
    blocking(move || Ok(Store::open(&db)?.replace_events(&source, &parsed.events)?)).await?;
    Ok(report)
}

/// Run store work on the blocking pool (never hold a `Store` across `.await`).
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, SourceError> + Send + 'static,
) -> Result<T, SourceError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| SourceError::other(format!("calendar sync crashed: {err}")))?
}

/// Events parsed from a feed plus what was skipped.
pub(crate) struct Parsed {
    pub events: Vec<Event>,
    pub skipped_without_date: usize,
}

pub(crate) fn parse_ical(
    source_id: &str,
    ics: &str,
    known_courses: &[Course],
) -> Result<Vec<Event>, SourceError> {
    Ok(parse_local(source_id, ics, known_courses)?.events)
}

/// `parse_with` in the student's time zone: the one their dates are shown in later
/// (`AsOf::now_local`), so an all-day event keeps its date even when a `TZ` variable says
/// otherwise.
fn parse_local(
    source_id: &str,
    ics: &str,
    known_courses: &[Course],
) -> Result<Parsed, SourceError> {
    match AsOf::now_local().tz {
        Some(tz) => parse_with(source_id, ics, known_courses, &tz),
        None => parse_with(source_id, ics, known_courses, &Local),
    }
}

/// `parse_ical` with an explicit time zone for all-day and floating times (tests pass a
/// fixed offset so results don't depend on the machine).
pub(crate) fn parse_with<Tz: TimeZone>(
    source_id: &str,
    ics: &str,
    known_courses: &[Course],
    tz: &Tz,
) -> Result<Parsed, SourceError> {
    let calendar: icalendar::Calendar = ics.parse().map_err(|err| {
        SourceError::other(format!("The calendar feed could not be read ({err})."))
    })?;
    let now = Utc::now();
    let mut parsed = Parsed {
        events: Vec::new(),
        skipped_without_date: 0,
    };
    // How many entries have the same title and the same description; one that recurs has many.
    let words = |event: &icalendar::Event| {
        let title = event.get_summary().unwrap_or("").trim().to_string();
        (title, event.get_description().unwrap_or("").to_string())
    };
    let mut same_words: HashMap<_, usize> = HashMap::new();
    for event in calendar.events() {
        let recurs = event.property_value("RRULE").is_some();
        *same_words.entry(words(event)).or_default() += if recurs { REPEATED } else { 1 };
    }
    for event in calendar.events() {
        let raw_summary = event.get_summary().unwrap_or("").trim().to_string();
        let (title, bracket) = split_bracket(&raw_summary);
        let start = event.get_start();
        let end = event.get_end();
        let (starts_at, ends_at, due_at) = match (&start, &end) {
            (None, _) => {
                parsed.skipped_without_date += 1;
                continue;
            }
            (Some(DatePerhapsTime::Date(day)), _) => (None, None, Some(end_of_day(*day, tz))),
            (Some(start), end) => {
                let start_at = instant(start, tz);
                // The end, or how long it lasts in place of it.
                let end_at = match end {
                    Some(end) => instant(end, tz),
                    None => event
                        .property_value("DURATION")
                        .and_then(duration)
                        .and_then(|length| start_at?.checked_add_signed(length)),
                };
                match (start_at, end_at) {
                    (None, _) => {
                        parsed.skipped_without_date += 1;
                        continue;
                    }
                    // Canvas assignment events: DTSTART == DTEND (or no DTEND) → a deadline.
                    (Some(s), Some(e)) if s == e => (None, None, Some(s)),
                    (Some(s), None) => (None, None, Some(s)),
                    (Some(s), Some(e)) => (Some(s), Some(e), None),
                }
            }
        };
        let uid = event.get_uid().unwrap_or("").trim();
        let description = event.get_description().unwrap_or("");
        let course = bracket.and_then(|b| course_for_hint(b, known_courses));
        let course_id = course.map(|c| c.id.clone());
        let kind = classify(&Entry {
            uid,
            title: &title,
            bracket: bracket.filter(|_| course.is_none()),
            behind_code: bracket
                .zip(course.and_then(|c| c.code.as_deref()))
                .map(|(bracket, code)| behind_code(bracket, code)),
            description,
            is_repeated: same_words[&words(event)] >= REPEATED,
            lasts: starts_at.zip(ends_at).is_some_and(|(from, to)| from < to),
        });
        let id_part = match uid {
            "" => {
                let dtstart = event.property_value("DTSTART").unwrap_or("");
                sha256_hex(format!("{raw_summary}\n{dtstart}").as_bytes())[..16].to_string()
            }
            // Overrides of a recurring event share the UID; keep them apart.
            uid => match event.property_value("RECURRENCE-ID") {
                Some(rid) => format!("{uid}#{rid}"),
                None => uid.to_string(),
            },
        };
        parsed.events.push(Event {
            id: format!("{source_id}/event/{id_part}"),
            source_id: source_id.to_string(),
            course_id,
            kind,
            title: if title.is_empty() {
                "(untitled)".into()
            } else {
                title
            },
            starts_at,
            ends_at,
            due_at,
            url: event.get_url().map(str::to_string),
            updated_at: now,
            course_hint: bracket.map(str::to_string),
        });
    }
    Ok(parsed)
}

/// "Title [DEMO101 F LEC0101]" → ("Title", Some("DEMO101 F LEC0101")).
fn split_bracket(summary: &str) -> (String, Option<&str>) {
    match BRACKET_SUFFIX.captures(summary) {
        Some(captures) => {
            let whole = captures.get(0).expect("group 0");
            let inner = captures.get(1).expect("group 1").as_str();
            (summary[..whole.start()].trim().to_string(), Some(inner))
        }
        None => (summary.to_string(), None),
    }
}

/// What a bracket that begins with a course's code says behind it: "DEMO 101 Midterm 1" → " Midterm
/// 1". Spaces don't count, as in `course_for_hint`.
fn behind_code<'a>(bracket: &'a str, code: &str) -> &'a str {
    let letters = |text: &str| {
        let text = text.chars().filter(|c| !c.is_whitespace());
        text.flat_map(char::to_uppercase).count()
    };
    let code = letters(code);
    let end = bracket
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .find(|end| letters(&bracket[..*end]) >= code);
    &bracket[end.unwrap_or(bracket.len())..]
}

/// From how many entries on a description is about the course and not about each of them. One exam
/// can be in two or three rooms.
const REPEATED: usize = 4;

/// What a feed says of an entry.
struct Entry<'a> {
    uid: &'a str,
    /// Without the bracket at its end.
    title: &'a str,
    /// What the bracket says, when it names none of the student's courses.
    bracket: Option<&'a str>,
    /// What it says behind the code of a course that it names.
    behind_code: Option<&'a str>,
    description: &'a str,
    /// `REPEATED` entries or more have this title and this description.
    is_repeated: bool,
    /// It has an end after its start.
    lasts: bool,
}

/// What an entry is. Canvas's feed says it (`canvas_feed_kind`), and the title can say more: that
/// an assignment is a quiz or an exam, or that an ordinary entry is one. In another calendar only
/// the words tell: the title's, then the bracket's behind it ("Week 5 [Quiz]"), but not those of a
/// course's name ("[DEMO101 Test Design]", `kind_behind_a_code`), then the description's.
///
/// The description says what an entry is only where that is a moment in another calendar. That of
/// a class says when homework is due as often as not, and Canvas's are an assignment's
/// instructions ("test your code"), so of these it counts only where the title says nothing and it
/// names the quiz, the exam or the due time that this is (`described_kind`), and not where many
/// entries have the same one ("Midterm 1: Oct 14" in each week's lecture). It is only used here: it
/// is never stored (docs/ARCHITECTURE.md §3 rule 4).
fn classify(entry: &Entry<'_>) -> EventKind {
    let canvas = canvas_feed_kind(entry.uid);
    if canvas == Some(EventKind::AssignmentDue) {
        return assignment_kind(entry.title);
    }
    if named_kind(entry.title).is_some() {
        return meeting_kind(entry.title);
    }
    if canvas.is_none() {
        let in_bracket = entry.bracket.map(meeting_kind);
        let in_bracket = in_bracket.filter(|kind| *kind != EventKind::ClassEvent);
        let in_bracket = in_bracket.or_else(|| entry.behind_code.and_then(kind_behind_a_code));
        if let Some(kind) = in_bracket {
            return kind;
        }
        if !entry.lasts {
            return named_kind(entry.description).unwrap_or(EventKind::ClassEvent);
        }
    }
    if entry.is_repeated {
        return EventKind::ClassEvent;
    }
    described_kind(entry.title, entry.description).unwrap_or(EventKind::ClassEvent)
}

/// How long an entry lasts ("PT1H30M", "P1W", RFC 5545 §3.3.6), which a calendar may say in place
/// of when it ends.
fn duration(value: &str) -> Option<TimeDelta> {
    static DURATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^\+?P(?:(\d{1,4})W|(?:(\d{1,5})D)?(?:T(?:(\d{1,6})H)?(?:(\d{1,8})M)?(?:(\d{1,9})S)?)?)$",
        )
        .expect("valid regex")
    });
    let parts = DURATION.captures(value.trim())?;
    let seconds = (1..).zip([7 * 86_400, 86_400, 3_600, 60, 1]);
    let seconds: i64 = seconds
        .filter_map(|(part, unit)| Some(parts.get(part)?.as_str().parse::<i64>().ok()? * unit))
        .sum();
    Some(TimeDelta::seconds(seconds))
}

/// UTC instant of a DTSTART/DTEND value. Floating times and unknown TZIDs are read as `tz`. A
/// TZID goes through PageLamp's own time zones: their rules are current, the feed library's
/// may not be.
fn instant<Tz: TimeZone>(value: &DatePerhapsTime, tz: &Tz) -> Option<DateTime<Utc>> {
    match value {
        DatePerhapsTime::Date(day) => local_to_utc(day.and_time(NaiveTime::MIN), tz),
        DatePerhapsTime::DateTime(date_time) => match date_time {
            CalendarDateTime::Utc(utc) => Some(*utc),
            CalendarDateTime::Floating(naive) => local_to_utc(*naive, tz),
            CalendarDateTime::WithTimezone { date_time, tzid } => match time_zone(tzid) {
                Some(zone) => local_to_utc(*date_time, &zone),
                None => local_to_utc(*date_time, tz),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;
    use pagelamp_core::model::AiPolicy;

    use super::*;

    const SOURCE: &str = "ical:demo";

    fn course(code: &str) -> Course {
        Course {
            id: format!("folder:demo/course/{code}"),
            source_id: "folder:demo".into(),
            external_id: code.into(),
            code: Some(code.into()),
            name: format!("{code} course"),
            term_start: None,
            term_end: None,
            term_source: pagelamp_core::model::TermSource::None,
            url: None,
            ai_policy: AiPolicy::Unknown,
            ai_policy_note: None,
            ai_access: true,
            material_sharing: Default::default(),
            enrollment_active: true,
            hidden: false,
            updated_at: Utc::now(),
        }
    }

    /// Toronto in September (UTC-4) as a fixed offset.
    fn toronto() -> FixedOffset {
        FixedOffset::west_opt(4 * 3600).unwrap()
    }

    fn ics(events: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//Demo//EN\r\n{events}END:VCALENDAR\r\n"
        )
    }

    fn parse(events: &str, courses: &[Course]) -> Parsed {
        parse_with(SOURCE, &ics(events), courses, &toronto()).unwrap()
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn canvas_assignment_instant_is_a_deadline_matched_to_its_course() {
        let courses = [course("DEMO101"), course("DEMO1011"), course("DEMO202")];
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:event-assignment-1\r\nDTSTART:20260930T035900Z\r\n\
             DTEND:20260930T035900Z\r\nSUMMARY:Problem Set 1 [DEMO101 F LEC0101]\r\n\
             URL:https://lms.example.edu/courses/1/assignments/9\r\n\
             DESCRIPTION:Secret instructions that must never be stored\r\nEND:VEVENT\r\n",
            &courses,
        );
        let event = &parsed.events[0];
        assert_eq!(event.id, "ical:demo/event/event-assignment-1");
        assert_eq!(event.title, "Problem Set 1");
        assert_eq!(event.kind, EventKind::AssignmentDue);
        assert_eq!(event.due_at, Some(at("2026-09-30T03:59:00Z")));
        assert_eq!(event.starts_at, None);
        assert_eq!(
            event.course_id.as_deref(),
            Some("folder:demo/course/DEMO101")
        );
        assert_eq!(
            event.url.as_deref(),
            Some("https://lms.example.edu/courses/1/assignments/9")
        );
        let json = serde_json::to_string(event).unwrap();
        assert!(!json.contains("Secret instructions"));
    }

    #[test]
    fn longest_matching_code_wins_and_unknown_codes_stay_unmatched() {
        let courses = [course("DEMO101"), course("DEMO1011")];
        assert_eq!(
            course_for_hint("DEMO1011 S LEC0101", &courses).map(|c| c.id.as_str()),
            Some("folder:demo/course/DEMO1011")
        );
        assert_eq!(
            course_for_hint("demo 101 f", &courses).map(|c| c.id.as_str()),
            Some("folder:demo/course/DEMO101")
        );
        assert!(course_for_hint("OTHER999", &courses).is_none());
    }

    #[test]
    fn all_day_events_are_due_at_the_end_of_the_local_day() {
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:all-day\r\nDTSTART;VALUE=DATE:20261015\r\n\
             DTEND;VALUE=DATE:20261016\r\nSUMMARY:Midterm exam\r\nEND:VEVENT\r\n",
            &[],
        );
        let event = &parsed.events[0];
        assert_eq!(event.kind, EventKind::Exam);
        // 23:59:59 at UTC-4 = 03:59:59 UTC next day.
        assert_eq!(event.due_at, Some(at("2026-10-16T03:59:59Z")));
    }

    /// An all-day entry is a date: the student sees that date in every time zone, also on the
    /// days summer time starts and ends. (Canvas's feed gives work due at 23:59 this way.)
    #[test]
    fn all_day_events_keep_their_date_in_every_time_zone() {
        for zone in [
            "America/Toronto",
            "Pacific/Kiritimati",
            "Pacific/Pago_Pago",
            "UTC",
        ] {
            let tz = pagelamp_core::dates::time_zone(zone).unwrap();
            let student = AsOf {
                tz: Some(tz),
                ..AsOf::now_local()
            };
            for day in [
                "2026-10-15",
                "2026-10-31",
                "2026-11-01",
                "2026-11-02",
                "2027-03-13",
                "2027-03-14",
                "2027-03-15",
            ] {
                let events = format!(
                    "BEGIN:VEVENT\r\nUID:all-day\r\nDTSTART;VALUE=DATE:{}\r\n\
                     SUMMARY:Essay due\r\nEND:VEVENT\r\n",
                    day.replace('-', "")
                );
                let parsed = parse_with(SOURCE, &ics(&events), &[], &tz).unwrap();
                let due = parsed.events[0].due_at.unwrap();
                assert_eq!(
                    student.local(due).naive_local().to_string(),
                    format!("{day} 23:59:59"),
                    "{zone}"
                );
            }
        }
        // As a sync reads it: in the zone its dates are shown in later.
        let events = "BEGIN:VEVENT\r\nUID:all-day\r\nDTSTART;VALUE=DATE:20261015\r\n\
                      SUMMARY:Essay due\r\nEND:VEVENT\r\n";
        let event = &parse_ical(SOURCE, &ics(events), &[]).unwrap()[0];
        let shown = AsOf::now_local().local_date(event.due_at.unwrap());
        assert_eq!(shown.to_string(), "2026-10-15");
    }

    /// The clocks of British Columbia, Alberta and Manitoba weren't set back on 2026-11-01. The
    /// instants are written out, so a zone table from before that change can't agree with
    /// itself here.
    #[test]
    fn feeds_follow_the_clock_rules_in_force() {
        let feed = |tzid: &str, day: &str| {
            ics(&format!(
                "BEGIN:VEVENT\r\nUID:timed\r\nDTSTART;TZID={tzid}:{day}T235900\r\n\
                 SUMMARY:Essay due\r\nEND:VEVENT\r\n\
                 BEGIN:VEVENT\r\nUID:floating\r\nDTSTART:{day}T235900\r\n\
                 SUMMARY:Lab report due\r\nEND:VEVENT\r\n\
                 BEGIN:VEVENT\r\nUID:all-day\r\nDTSTART;VALUE=DATE:{day}\r\n\
                 SUMMARY:Problem set due\r\nEND:VEVENT\r\n"
            ))
        };
        for (zone, day, last_minute) in [
            ("America/Vancouver", "20260710", "2026-07-11T06:59"),
            ("America/Vancouver", "20261221", "2026-12-22T06:59"),
            ("America/Edmonton", "20261221", "2026-12-22T05:59"),
            ("America/Winnipeg", "20261221", "2026-12-22T04:59"),
            ("America/Toronto", "20260710", "2026-07-11T03:59"),
            ("America/Toronto", "20261221", "2026-12-22T04:59"),
            ("America/Halifax", "20261221", "2026-12-22T03:59"),
        ] {
            let tz = time_zone(zone).unwrap();
            let due = |student: &pagelamp_core::dates::Tz, id: &str| {
                let parsed = parse_with(SOURCE, &feed(zone, day), &[], student).unwrap();
                let found = parsed.events.iter().find(|e| e.id.ends_with(id));
                found.and_then(|event| event.due_at).unwrap()
            };
            assert_eq!(
                due(&tz, "timed"),
                at(&format!("{last_minute}:00Z")),
                "{zone}"
            );
            assert_eq!(
                due(&tz, "floating"),
                at(&format!("{last_minute}:00Z")),
                "{zone}"
            );
            assert_eq!(
                due(&tz, "all-day"),
                at(&format!("{last_minute}:59Z")),
                "{zone}"
            );
            // A time with a zone is that moment wherever the student is; a date is their day.
            let shanghai = time_zone("Asia/Shanghai").unwrap();
            assert_eq!(
                due(&shanghai, "timed"),
                at(&format!("{last_minute}:00Z")),
                "{zone}"
            );
        }
        // In the hour that comes twice in autumn, the first: in the entry's own zone.
        let events = "BEGIN:VEVENT\r\nUID:twice\r\n\
                      DTSTART;TZID=America/Toronto:20261101T013000\r\n\
                      SUMMARY:Night shift\r\nEND:VEVENT\r\n";
        let shanghai = time_zone("Asia/Shanghai").unwrap();
        let parsed = parse_with(SOURCE, &ics(events), &[], &shanghai).unwrap();
        assert_eq!(parsed.events[0].due_at, Some(at("2026-11-01T05:30:00Z")));
    }

    #[test]
    fn timed_events_with_tzid_floating_and_ranges() {
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:lecture\r\nDTSTART;TZID=America/Toronto:20261001T100000\r\n\
             DTEND;TZID=America/Toronto:20261001T113000\r\nSUMMARY:Lecture\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:floating\r\nDTSTART:20261002T090000\r\n\
             SUMMARY:Office hours\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:unknown-zone\r\nDTSTART;TZID=Mars/Olympus:20261003T090000\r\n\
             DTEND;TZID=Mars/Olympus:20261003T100000\r\nSUMMARY:Seminar\r\nEND:VEVENT\r\n",
            &[],
        );
        let by_id = |id: &str| {
            parsed
                .events
                .iter()
                .find(|e| e.id.ends_with(id))
                .unwrap()
                .clone()
        };
        let lecture = by_id("lecture");
        assert_eq!(lecture.kind, EventKind::ClassEvent);
        assert_eq!(lecture.starts_at, Some(at("2026-10-01T14:00:00Z")));
        assert_eq!(lecture.ends_at, Some(at("2026-10-01T15:30:00Z")));
        assert_eq!(lecture.due_at, None);
        // No DTEND: a point in time (read in the given zone).
        assert_eq!(by_id("floating").due_at, Some(at("2026-10-02T13:00:00Z")));
        // Unknown TZID falls back to the given zone instead of failing.
        assert_eq!(
            by_id("unknown-zone").starts_at,
            Some(at("2026-10-03T13:00:00Z"))
        );
    }

    #[test]
    fn missing_uid_gets_a_stable_hash_id_and_undated_events_are_skipped() {
        let events = "BEGIN:VEVENT\r\nDTSTART:20261001T100000Z\r\nSUMMARY:Quiz 2\r\nEND:VEVENT\r\n\
                      BEGIN:VEVENT\r\nUID:no-date\r\nSUMMARY:Someday\r\nEND:VEVENT\r\n";
        let first = parse(events, &[]);
        let second = parse(events, &[]);
        assert_eq!(first.events.len(), 1);
        assert_eq!(first.skipped_without_date, 1);
        assert_eq!(first.events[0].id, second.events[0].id);
        assert!(first.events[0].id.starts_with("ical:demo/event/"));
        assert_eq!(first.events[0].kind, EventKind::QuizDue);
    }

    /// A moved meeting of a series has the series' UID: both stay, each with its own id.
    #[test]
    fn a_moved_meeting_of_a_series_keeps_its_own_id() {
        let events = "BEGIN:VEVENT\r\nUID:lecture\r\nDTSTART:20261001T140000Z\r\n\
                      DTEND:20261001T150000Z\r\nSUMMARY:Lecture\r\nEND:VEVENT\r\n\
                      BEGIN:VEVENT\r\nUID:lecture\r\nRECURRENCE-ID:20261008T140000Z\r\n\
                      DTSTART:20261009T140000Z\r\nDTEND:20261009T150000Z\r\n\
                      SUMMARY:Lecture\r\nEND:VEVENT\r\n";
        let parsed = parse(events, &[]);
        let ids: Vec<&str> = parsed.events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "ical:demo/event/lecture",
                "ical:demo/event/lecture#20261008T140000Z"
            ]
        );
    }

    /// `classify` for an entry without a bracket, or with that of one of the student's courses.
    fn kind_of(uid: &str, title: &str, description: &str, lasts: bool) -> EventKind {
        classify(&Entry {
            uid,
            title,
            bracket: None,
            behind_code: None,
            description,
            is_repeated: false,
            lasts,
        })
    }

    #[test]
    fn classification_prefers_the_summary() {
        // An entry of another calendar at one moment.
        let classify = |title, description| kind_of("1@example.edu", title, description, false);
        assert_eq!(classify("Final project due", ""), EventKind::AssignmentDue);
        assert_eq!(classify("Final exam", ""), EventKind::Exam);
        assert_eq!(classify("Quiz 3", ""), EventKind::QuizDue);
        assert_eq!(classify("Tutorial", ""), EventKind::ClassEvent);
        assert_eq!(
            classify("Week 5 check-in", "submit your reflection"),
            EventKind::AssignmentDue
        );
        assert_eq!(
            classify("Lab 2", "latest submission"),
            EventKind::AssignmentDue
        );
        for (description, kind) in [
            ("Deadline 5 pm", EventKind::AssignmentDue),
            ("Abgabe bis 23:59 Uhr", EventKind::AssignmentDue),
            ("À remettre avant 17 h", EventKind::AssignmentDue),
            ("Fecha de entrega: viernes", EventKind::AssignmentDue),
            ("截止时间 23:59", EventKind::AssignmentDue),
            ("期末考试", EventKind::Exam),
            (
                "The deadline to drop courses is today",
                EventKind::ClassEvent,
            ),
            ("Hand in hand with the reading", EventKind::ClassEvent),
        ] {
            assert_eq!(classify("DEMO101", description), kind, "{description}");
        }
    }

    /// Canvas names each entry's kind in its UID: an assignment is due whatever its title is and
    /// in whichever language, and a lecture isn't due because its description speaks of work.
    #[test]
    fn canvas_entries_are_what_canvas_says() {
        use EventKind::{AssignmentDue, ClassEvent, Exam, QuizDue};
        for (uid, summary, description, kind) in [
            ("event-assignment-1", "Lab 3", "", AssignmentDue),
            ("event-assignment-2", "Essay 1", "", AssignmentDue),
            (
                "event-assignment-3",
                "Rapport de laboratoire",
                "",
                AssignmentDue,
            ),
            ("event-assignment-4", "实验报告三", "", AssignmentDue),
            (
                "event-assignment-override-5",
                "Lab 3 (Section 2)",
                "",
                AssignmentDue,
            ),
            (
                "event-sub-assignment-6",
                "Seminar reply (2)",
                "",
                AssignmentDue,
            ),
            // Its instructions don't make it a quiz or an exam, and a review can be due.
            (
                "event-assignment-7",
                "Lab 4",
                "Test your code first.",
                AssignmentDue,
            ),
            (
                "event-assignment-8",
                "Essay 2",
                "10% of the final grade",
                AssignmentDue,
            ),
            ("event-assignment-9", "Literature review", "", AssignmentDue),
            // Its title does.
            ("event-assignment-10", "Quiz 3", "", QuizDue),
            ("event-assignment-11", "Midterm", "", Exam),
            ("event-assignment-12", "Final exam", "", Exam),
            ("event-assignment-13", "Final", "", Exam),
            ("event-assignment-14", "Midterm report exam", "", Exam),
            // What is written and handed in is no exam, whatever it is called.
            ("event-assignment-15", "Final project", "", AssignmentDue),
            ("event-assignment-16", "Midterm essay", "", AssignmentDue),
            // The kind that the title names, also where the rest of it says it is about it.
            ("event-assignment-17", "作业1要求", "", AssignmentDue),
            ("event-assignment-18", "复习作业", "", AssignmentDue),
            ("event-assignment-19", "小测2说明", "", QuizDue),
            ("event-assignment-20", "Prelim outline", "", AssignmentDue),
            ("event-sub-assignment-17", "Final paper", "", AssignmentDue),
            (
                "event-calendar-event-1",
                "Lecture 5",
                "Assignment 2 is due next week",
                ClassEvent,
            ),
            (
                "event-calendar-event-2",
                "Review session",
                "For the final exam",
                ClassEvent,
            ),
            ("event-calendar-event-3", "Midterm review", "", ClassEvent),
            ("event-calendar-event-4", "Midterm 1", "", Exam),
            // Nothing is handed in there: it is told like an exam.
            ("event-calendar-event-6", "Final presentation", "", Exam),
            (
                "event-calendar-event-5",
                "Assignment 2 due",
                "",
                AssignmentDue,
            ),
        ] {
            for lasts in [false, true] {
                assert_eq!(
                    kind_of(uid, summary, description, lasts),
                    kind,
                    "{uid}: {summary} / {description} / {lasts}"
                );
            }
        }
    }

    /// Another calendar has only its words. An entry that lasts is a class, whatever its
    /// description says, unless its title says otherwise.
    #[test]
    fn a_class_of_another_calendar_is_not_what_it_is_about() {
        use EventKind::{AssignmentDue, ClassEvent, Exam, QuizDue};
        let due = "Assignment 2 is due on Friday";
        for (summary, description, moment, lasting) in [
            ("Lab 3", "", ClassEvent, ClassEvent),
            ("Lab 3", "Submit it online", AssignmentDue, ClassEvent),
            ("Lecture 8", due, AssignmentDue, ClassEvent),
            ("Lecture 7: Hypothesis test", "", ClassEvent, ClassEvent),
            ("Midterm review session", "", ClassEvent, ClassEvent),
            // Without a word for it, a description that begins with the exam says it.
            ("DEMO101", "Final exam, seat 43", Exam, Exam),
            ("Unit 2 in-class part", "Midterm: chapters 1-5", Exam, Exam),
            ("DEMO101", "Exam review, bring questions", Exam, ClassEvent),
            ("DEMO101", "For the final exam", Exam, ClassEvent),
            (
                "DEMO101",
                "Test your code before class",
                QuizDue,
                ClassEvent,
            ),
            ("DEMO101", "Final examination, seat 43", Exam, Exam),
            ("DEMO101", "Final: chapters 1-12", Exam, Exam),
            ("DEMO101", "Mid-term exam", Exam, Exam),
            ("DEMO101", "Type: Oral exam", Exam, Exam),
            ("DEMO101", "DEMO101 Second midterm", Exam, Exam),
            ("DEMO101", "<b>Midterm 1</b>", Exam, Exam),
            ("DEMO101", "Final exam info: bring ID", Exam, Exam),
            ("DEMO101", "Term test 1, room 20", QuizDue, QuizDue),
            ("DEMO101", "Quiz 3, room 201", QuizDue, QuizDue),
            ("DEMO101", "Final remarks", Exam, ClassEvent),
            ("DEMO101", "Quiz yourself before class", QuizDue, ClassEvent),
            ("Lecture 9", "Midterm in two weeks", Exam, ClassEvent),
            ("Final lecture", "Exam on Friday", ClassEvent, ClassEvent),
            ("Midterm 1", "", Exam, Exam),
            ("Quiz 3", due, QuizDue, QuizDue),
        ] {
            let kind = |lasts| kind_of("lab-3@example.edu", summary, description, lasts);
            assert_eq!((kind(false), kind(true)), (moment, lasting), "{summary}");
        }
    }

    /// An entry that lasts, or one of Canvas's calendar, whose title says nothing is what its
    /// description begins with or has on a line of its own. What else a description says is about
    /// another entry.
    #[test]
    fn a_description_can_say_what_an_entry_is() {
        use EventKind::{AssignmentDue, ClassEvent, Exam, QuizDue};
        for (title, description, kind) in [
            ("DEMO101", "Event type: Exam", Exam),
            ("DEMO101", "Type: Exam", Exam),
            ("DEMO101", "Activity: Exam", Exam),
            ("DEMO101", "Category: Exam", Exam),
            ("DEMO101", "Component: Exam", Exam),
            ("DEMO101", "Course: DEMO101\nType: Exam", Exam),
            (
                "DEMO101",
                "Introduction to Demo Studies\nFinal Exam\nRoom B12",
                Exam,
            ),
            ("DEMO101", "Intro<br>Final Exam<br>Gym A", Exam),
            ("DEMO101", "<p>Intro to Demo</p><p>Final Exam</p>", Exam),
            ("DEMO101", "Intro to Demo Studies\nFinal Exam\nGym A", Exam),
            ("DEMO101", "In-class midterm", Exam),
            ("DEMO101", "First midterm", Exam),
            ("DEMO101", "1st midterm", Exam),
            ("DEMO101", "Online exam", Exam),
            ("DEMO101", "Lab exam", Exam),
            ("DEMO101", "Cumulative final exam", Exam),
            ("DEMO101", "Deferred exam", Exam),
            ("DEMO101", "Final (cumulative)", Exam),
            ("DEMO101", "Final", Exam),
            ("DEMO101", "&nbsp;Midterm 1", Exam),
            ("DEMO101", "DEMO101H1 F\nFinal exam", Exam),
            ("DEMO101", "Examination", Exam),
            ("DEMO101", "Instructor: A. Demo\nFinal exam", Exam),
            ("DEMO101", "Midterm in two weeks", Exam),
            ("DEMO101", "Final exam, seat 43", Exam),
            ("DEMO101", "DEMO101 - Final exam", Exam),
            ("DEMO101", "Quiz", QuizDue),
            ("DEMO101", "In-class quiz", QuizDue),
            ("DEMO101", "Term test", QuizDue),
            ("DEMO101", "Unit test 2", QuizDue),
            ("DEMO101", "Term test 1", QuizDue),
            ("DEMO101", "Quiz 1", QuizDue),
            ("DEMO101", "Intro to Demo Studies\nUnit test", QuizDue),
            (
                "DEMO101",
                "Intro to Demo Studies\r\nFinal Exam\r\nGym A",
                Exam,
            ),
            ("DEMO101", "Closed-book exam", Exam),
            (
                "DEMO101",
                "Intro to Demo Studies\nOpen-book final exam",
                Exam,
            ),
            ("DEMO101", "Practical exam", Exam),
            ("DEMO101", "In-person midterm", Exam),
            ("DEMO101", "Mid-semester exam", Exam),
            ("DEMO101", "Pop quiz", QuizDue),
            ("DEMO101", "Weekly quiz", QuizDue),
            ("DEMO101", "Mid-semester test", QuizDue),
            // An outline of the course, or another entry.
            ("DEMO101", "Final remarks", ClassEvent),
            ("DEMO101", "Quiz yourself before class", ClassEvent),
            ("DEMO101", "Test your code before class", ClassEvent),
            ("DEMO101", "Exam review, bring questions", ClassEvent),
            ("DEMO101", "For the final exam", ClassEvent),
            (
                "DEMO101",
                "Intro to Demo\nMidterm: Oct 14\nFinal exam: Dec 10",
                ClassEvent,
            ),
            ("DEMO101", "Grading: midterm 30%, final 40%", ClassEvent),
            ("DEMO101", "Assessment: Exam", ClassEvent),
            ("DEMO101", "Recursion\nMidterm 1 on Friday", ClassEvent),
            (
                "DEMO101",
                "Homework 30%\nMidterm 30%\nFinal 40%",
                ClassEvent,
            ),
            (
                "DEMO101",
                "Intro to Demo\nAssessment:\n- Homework\n- Midterm\n- Final exam",
                ClassEvent,
            ),
            (
                "DEMO101",
                "Intro to Demo\n• Midterm\n• Final exam",
                ClassEvent,
            ),
            (
                "DEMO101",
                "Intro to Demo<ul>\n<li>Midterm</li>\n<li>Final exam</li>\n</ul>",
                ClassEvent,
            ),
            (
                "DEMO101",
                "Intro to Demo\nFinal exam:\nDecember",
                ClassEvent,
            ),
            ("DEMO101", "Assignment 2 is due on Friday", ClassEvent),
            ("DEMO101", "Homework 2 is due tomorrow", ClassEvent),
            ("DEMO101", "Submit it online", ClassEvent),
            ("DEMO101", "Due next week: Homework 3", ClassEvent),
            ("DEMO101", "Due Friday: Homework 3", ClassEvent),
            ("DEMO101", "Due to the holiday, no class", ClassEvent),
            ("DEMO101", "Homework 30\nMidterm 30\nFinal 40", ClassEvent),
            // In a class a quiz can be held, unless it is on another day.
            ("Lecture 12", "Midterm 1 (covers lectures 1-11)", Exam),
            ("DEMO101 Lecture", "Midterm 1 in class, chapters 1-5", Exam),
            (
                "Tutorial 4",
                "Quiz 2 (first 20 minutes), then problems",
                QuizDue,
            ),
            ("DEMO101 (Lecture Hall 3)", "Final exam", Exam),
            ("Lecture 12", "Recursion\nMidterm 1", Exam),
            ("Lecture 12", "Midterm 1 is today, Oct 14", Exam),
            ("Lecture 12", "Midterm 1 will be held in class", Exam),
            ("Lecture 9", "Midterm in two weeks", ClassEvent),
            ("Lecture 9", "Midterm 1 is next week", ClassEvent),
            ("Lecture 9", "Midterm 1 on Friday! Recursion", ClassEvent),
            ("Lecture 9", "Quiz 12 tomorrow", ClassEvent),
            ("Lecture 9", "Midterm 1 will be held on Monday", ClassEvent),
            ("Lecture 9", "Midterm is Oct 14", ClassEvent),
            ("Tutorial 4", "Quiz 2 next class", ClassEvent),
            ("Lecture 9", "Quiz 2 solutions, then recursion", ClassEvent),
            ("Lecture 9", "Quiz 3 prep", ClassEvent),
            ("Lecture 9", "Midterm 1 review", ClassEvent),
            // A review is about the exam, and what is due in a class is homework.
            ("Midterm review", "Midterm 1, chapters 1-5", ClassEvent),
            ("Review session", "For the final exam", ClassEvent),
            ("Review session", "Final exam\nRoom 5", ClassEvent),
            ("Lecture 5", "Assignment 2 is due next week", ClassEvent),
            ("Lecture 5", "Due 11:59 pm: homework 2", ClassEvent),
            ("Tutorial 5", "Submit homework 2 by 5 pm", ClassEvent),
            // Due then.
            ("Essay 1", "Due 11:59 pm on the course site", AssignmentDue),
            ("Project proposal", "Submit the PDF by 5 pm", AssignmentDue),
            ("Lab report 2", "Due today", AssignmentDue),
            ("Reading response 3", "due before class", AssignmentDue),
            ("Case study write-up", "Due at noon", AssignmentDue),
            ("Pset 3", "Due at 5pm", AssignmentDue),
            ("Poster", "Assignment due: upload the PDF", AssignmentDue),
            ("Poster", "Deadline 5 pm", AssignmentDue),
            ("Poster", "<p>Due at noon</p>", AssignmentDue),
            ("Poster", "Submit by noon", AssignmentDue),
            ("Poster", "Please submit by noon", AssignmentDue),
            // Nothing is handed in there.
            ("Registration", "Deadline to drop courses", ClassEvent),
            ("Registration", "Deadline to enrol", ClassEvent),
            ("Registration", "Deadline to enroll", ClassEvent),
            ("Registration", "Deadline to register", ClassEvent),
            (
                "Registration",
                "Deadline to withdraw from a course",
                ClassEvent,
            ),
            ("Registration", "Deadline to add a course", ClassEvent),
            ("Lab 3", "Submit it online", ClassEvent),
        ] {
            for (uid, lasts) in [
                ("1@example.edu", true),
                ("event-calendar-event-1", true),
                ("event-calendar-event-1", false),
            ] {
                assert_eq!(
                    kind_of(uid, title, description, lasts),
                    kind,
                    "{uid} {lasts}: {title} / {description}"
                );
            }
        }
    }

    /// What many entries have in their description is about the course: each week's lecture isn't the
    /// midterm because it says when that is.
    #[test]
    fn a_description_that_repeats_is_about_the_course() {
        use EventKind::{AssignmentDue, ClassEvent, Exam};
        let entry = |uid: &str, day: usize, end: usize, title: &str, description: &str| {
            format!(
                "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:202610{day:02}T140000Z\r\n\
                 DTEND:202610{day:02}T{end}0000Z\r\nSUMMARY:{title}\r\n\
                 DESCRIPTION:{description}\r\nEND:VEVENT\r\n"
            )
        };
        let kinds = |feed: &str| -> Vec<EventKind> {
            let events = parse(feed, &[course("DEMO101")]).events;
            events.into_iter().map(|event| event.kind).collect()
        };
        let class = "DEMO101 LEC0101";
        for (description, kind) in [
            ("Midterm 1: Oct 14", Exam),
            ("Homework\\nMidterm\\nFinal exam", Exam),
            ("Due every Friday", AssignmentDue),
        ] {
            for canvas in [false, true] {
                let uid = |n: usize| match canvas {
                    true => format!("event-calendar-event-{n}"),
                    false => format!("{n}@example.edu"),
                };
                let times = |number: usize| -> String {
                    let entry = |n| entry(&uid(n), n, 15, class, description);
                    (1..=number).map(entry).collect()
                };
                // One exam can be in three rooms.
                assert_eq!(kinds(&times(3)), [kind; 3], "{description}");
                assert_eq!(kinds(&times(4)), [ClassEvent; 4], "{description}");
                assert_eq!(kinds(&times(12)), [ClassEvent; 12], "{description}");
                // One more with its own words, beside them.
                let own = entry("own@example.edu", 20, 15, class, "Midterm 1 in class");
                let all = kinds(&(times(12) + &own));
                assert_eq!((all[0], all[12]), (ClassEvent, Exam), "{description}");
            }
            // One that recurs, and a date of it that was moved.
            let recurs = entry("1@example.edu", 1, 15, class, description)
                .replace("SUMMARY", "RRULE:FREQ=WEEKLY;COUNT=12\r\nSUMMARY");
            assert_eq!(kinds(&recurs), [ClassEvent], "{description}");
            let moved = |n: usize| {
                entry("1@example.edu", n, 15, class, description).replace(
                    "SUMMARY",
                    &format!("RECURRENCE-ID:202610{n:02}T140000Z\r\nSUMMARY"),
                )
            };
            assert_eq!(
                kinds(&(recurs + &moved(8))),
                [ClassEvent; 2],
                "{description}"
            );
            let each: String = (1..=12).map(moved).collect();
            assert_eq!(kinds(&each), [ClassEvent; 12], "{description}");
        }
        // The exams of four courses have the same words, but not the same title.
        let exam = |n: usize| {
            let title = format!("DEMO{n}01");
            entry(&format!("{n}@example.edu"), n, 15, &title, "Final exam")
        };
        let exams: String = (1..=4).map(exam).collect();
        assert_eq!(kinds(&exams), [Exam; 4]);
        // What is due each week is, and so is an exam that its title names.
        let due = |n: usize| {
            entry(
                &format!("{n}@example.edu"),
                n,
                14,
                "DEMO101",
                "Homework due",
            )
        };
        let due: String = (1..=12).map(due).collect();
        assert_eq!(kinds(&due), [AssignmentDue; 12]);
        let exam = |n: usize| entry(&format!("{n}@example.edu"), n, 15, "Midterm 1", "Bring ID");
        let exam: String = (1..=12).map(exam).collect();
        assert_eq!(kinds(&exam), [Exam; 12]);
    }

    /// The bracket at the end of a title is the course in Canvas's feed, and in another calendar
    /// where it names one of the student's: what the course is called says nothing about the entry.
    /// Else it can be the kind itself.
    #[test]
    fn a_course_s_name_is_not_the_kind() {
        use EventKind::{AssignmentDue, ClassEvent, Exam, QuizDue};
        let courses = [course("DEMO101"), course("DEMO210")];
        for (uid, summary, kind) in [
            (
                "event-calendar-event-1",
                "Midterm 1 [DEMO101 Lecture]",
                Exam,
            ),
            ("2@example.edu", "Midterm 1 [DEMO101 Lecture]", Exam),
            (
                "event-calendar-event-3",
                "Quiz 3 [DEMO404 Tutorial]",
                QuizDue,
            ),
            (
                "event-assignment-4",
                "Essay 1 [DEMO210 Test Design]",
                AssignmentDue,
            ),
            (
                "event-assignment-5",
                "Essay 1 [DEMO404 Test Design]",
                AssignmentDue,
            ),
            (
                "event-calendar-event-6",
                "Seminar 2 [DEMO404 Test Design]",
                ClassEvent,
            ),
            (
                "7@example.edu",
                "Seminar 2 [DEMO210 Test Design]",
                ClassEvent,
            ),
            ("8@example.edu", "Week 5 [Quiz]", QuizDue),
            ("9@example.edu", "DEMO101 [Midterm]", Exam),
            ("10@example.edu", "Week 6 [Midterm break]", ClassEvent),
            // Behind the course's code it can be the kind as well.
            ("12@example.edu", "Room B12 [DEMO101 Midterm 1]", Exam),
            ("13@example.edu", "Room B12 [demo 101 Quiz 2]", QuizDue),
            ("14@example.edu", "Room B12 [DEMO101 Test 2]", QuizDue),
            (
                "15@example.edu",
                "Room B12 [DEMO101 Midterm review]",
                ClassEvent,
            ),
            (
                "16@example.edu",
                "Room B12 [DEMO101 Final Year Project]",
                ClassEvent,
            ),
            (
                "event-calendar-event-17",
                "Room B12 [DEMO101 Midterm 1]",
                ClassEvent,
            ),
            ("11@example.edu", "Homework 2 [Quiz]", AssignmentDue),
            ("18@example.edu", "Room B12 [DEMO101 Final]", Exam),
            ("19@example.edu", "Room B12 [DEMO101 Mid-term 1]", Exam),
            ("20@example.edu", "Room B12 [DEMO101 Term test]", QuizDue),
            ("21@example.edu", "Room B12 [DEMO101 Unit test]", QuizDue),
            ("22@example.edu", "Room B12 [DEMO101 Test II]", QuizDue),
            (
                "23@example.edu",
                "Chapter 3 problems [DEMO101 Homework 2]",
                AssignmentDue,
            ),
            (
                "24@example.edu",
                "Chapter 3 problems [DEMO101 Assignment 2 due]",
                AssignmentDue,
            ),
            ("25@example.edu", "Essay 1 [DEMO101 due]", AssignmentDue),
            (
                "26@example.edu",
                "Room B12 [DEMO101 Due Process]",
                ClassEvent,
            ),
            (
                "27@example.edu",
                "Room B12 [DEMO101 Homework Help]",
                ClassEvent,
            ),
            (
                "28@example.edu",
                "Room B12 [DEMO101 Software Test]",
                ClassEvent,
            ),
            (
                "29@example.edu",
                "Room B12 [DEMO101 Unit Test Design]",
                ClassEvent,
            ),
            (
                "30@example.edu",
                "Room B12 [DEMO101 Final Year Project II]",
                ClassEvent,
            ),
            // The same in the other languages.
            ("31@example.edu", "Room B12 [DEMO101 Klausur]", Exam),
            ("32@example.edu", "Room B12 [DEMO101 Partiel 1]", Exam),
            ("33@example.edu", "Room B12 [DEMO101 Parcial]", Exam),
            ("34@example.edu", "Room B12 [DEMO101 期末考试]", Exam),
            ("35@example.edu", "Room B12 [DEMO101 Contrôle 2]", QuizDue),
            ("36@example.edu", "Room B12 [DEMO101 Lab Practical 2]", Exam),
            (
                "37@example.edu",
                "Room B12 [DEMO101 Contrôle de gestion]",
                ClassEvent,
            ),
            (
                "38@example.edu",
                "Room B12 [DEMO101 Audit et contrôle]",
                ClassEvent,
            ),
            (
                "39@example.edu",
                "Room B12 [DEMO101 Teoría de la prueba]",
                ClassEvent,
            ),
            ("40@example.edu", "Room B12 [DEMO101 作业系统]", ClassEvent),
            (
                "41@example.edu",
                "Room B12 [DEMO101 Chemistry Lab Practical]",
                ClassEvent,
            ),
        ] {
            let entry = |end: &str| {
                format!(
                    "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261014T140000Z\r\n\
                     DTEND:20261014T{end}0000Z\r\nSUMMARY:{summary}\r\nEND:VEVENT\r\n"
                )
            };
            for end in ["14", "15"] {
                let parsed = parse(&entry(end), &courses);
                assert_eq!(parsed.events[0].kind, kind, "{uid}: {summary}");
            }
        }
    }

    /// A course's code can have brackets itself.
    #[test]
    fn a_bracket_can_hold_another() {
        for (summary, title, hint) in [
            (
                "Midterm 1 [DEMO101 [2026F]]",
                "Midterm 1",
                Some("DEMO101 [2026F]"),
            ),
            (
                "Midterm 1 [[2026F] DEMO101]",
                "Midterm 1",
                Some("[2026F] DEMO101"),
            ),
            ("Quiz 2 [a] [DEMO101]", "Quiz 2 [a]", Some("DEMO101")),
            (
                "Quiz 2 [DEMO101] (online)",
                "Quiz 2 [DEMO101] (online)",
                None,
            ),
            ("Quiz 2 [[DEMO101]", "Quiz 2 [", Some("DEMO101")),
            ("Quiz 2 []", "Quiz 2 []", None),
        ] {
            assert_eq!(split_bracket(summary), (title.to_string(), hint));
        }
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:event-calendar-event-7\r\nDTSTART:20261014T140000Z\r\n\
             DTEND:20261014T150000Z\r\nSUMMARY:Midterm 1 [DEMO101 [2026F]]\r\nEND:VEVENT\r\n",
            &[course("DEMO101")],
        );
        assert!(parsed.events[0].course_id.is_some());
    }

    /// A calendar may say how long an entry lasts in place of when it ends.
    #[test]
    fn a_duration_is_an_end() {
        let entry = |length: &str| {
            let parsed = parse(
                &format!(
                    "BEGIN:VEVENT\r\nUID:8@example.edu\r\nDTSTART:20261014T140000Z\r\n\
                     DURATION:{length}\r\nSUMMARY:Lecture 8\r\n\
                     DESCRIPTION:Assignment 2 is due on Friday\r\nEND:VEVENT\r\n"
                ),
                &[],
            );
            parsed.events.into_iter().next().unwrap()
        };
        let starts = at("2026-10-14T14:00:00Z");
        for (length, end) in [
            ("PT1H", "2026-10-14T15:00:00Z"),
            ("PT1H30M", "2026-10-14T15:30:00Z"),
            ("PT50M", "2026-10-14T14:50:00Z"),
            ("+PT90S", "2026-10-14T14:01:30Z"),
            ("P1DT2H", "2026-10-15T16:00:00Z"),
            ("P1W", "2026-10-21T14:00:00Z"),
        ] {
            let event = entry(length);
            assert_eq!(event.kind, EventKind::ClassEvent, "{length}");
            assert_eq!(
                (event.starts_at, event.ends_at, event.due_at),
                (Some(starts), Some(at(end)), None),
                "{length}"
            );
        }
        // No time, or nothing that can be read: one moment, as work that is due is written.
        for length in [
            "PT0S",
            "P0D",
            "-PT1H",
            "P",
            "PT",
            "1 hour",
            "PT99999999999H",
            "",
        ] {
            let event = entry(length);
            assert_eq!(event.kind, EventKind::AssignmentDue, "{length}");
            assert_eq!(
                (event.starts_at, event.due_at),
                (None, Some(starts)),
                "{length}"
            );
        }
        // An entry that ends before it starts lasts no time: its description counts.
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:3\r\nDTSTART:20261014T140000Z\r\nDTEND:20261014T130000Z\r\n\
             SUMMARY:Lab 3\r\nDESCRIPTION:Submit it online\r\nEND:VEVENT\r\n",
            &[],
        );
        assert_eq!(parsed.events[0].kind, EventKind::AssignmentDue);
        // A day stays one, and a given end wins.
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:1\r\nDTSTART;VALUE=DATE:20261014\r\nDURATION:P1D\r\n\
             SUMMARY:Reading week\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:2\r\nDTSTART:20261014T140000Z\r\nDURATION:PT1H\r\n\
             DTEND:20261014T160000Z\r\nSUMMARY:Lecture 9\r\nEND:VEVENT\r\n",
            &[],
        );
        let [day, lecture] = &parsed.events[..] else {
            panic!("two entries")
        };
        assert_eq!(
            (day.starts_at, day.due_at),
            (None, Some(at("2026-10-15T03:59:59Z")))
        );
        assert_eq!(lecture.ends_at, Some(at("2026-10-14T16:00:00Z")));
    }

    /// Canvas writes work due at the end of a day as an all-day entry without an end.
    #[test]
    fn canvas_entries_keep_their_kind_and_time() {
        let parsed = parse(
            "BEGIN:VEVENT\r\nUID:event-assignment-21\r\nDTSTART;VALUE=DATE:20261015\r\n\
             SUMMARY:Lab 3 [DEMO101]\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:event-assignment-override-7\r\nDTSTART:20261016T190000Z\r\n\
             DTEND:20261016T190000Z\r\nSUMMARY:Lab 4 (Section 2) [DEMO101]\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:event-calendar-event-3\r\nDTSTART;VALUE=DATE:20261012\r\n\
             SUMMARY:Thanksgiving [DEMO101]\r\nDESCRIPTION:Homework 2 is due tomorrow\r\n\
             END:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:lecture@example.edu\r\nDTSTART:20261014T140000Z\r\n\
             DTEND:20261014T150000Z\r\nSUMMARY:Seminar 5 [DEMO101]\r\n\
             DESCRIPTION:Homework 2 is due tomorrow\r\nEND:VEVENT\r\n",
            &[course("DEMO101")],
        );
        let found: Vec<_> = parsed
            .events
            .iter()
            .map(|e| (e.title.as_str(), e.kind, e.when().unwrap()))
            .collect();
        assert_eq!(
            found,
            [
                // 23:59:59 at UTC-4.
                (
                    "Lab 3",
                    EventKind::AssignmentDue,
                    at("2026-10-16T03:59:59Z")
                ),
                (
                    "Lab 4 (Section 2)",
                    EventKind::AssignmentDue,
                    at("2026-10-16T19:00:00Z")
                ),
                (
                    "Thanksgiving",
                    EventKind::ClassEvent,
                    at("2026-10-13T03:59:59Z")
                ),
                (
                    "Seminar 5",
                    EventKind::ClassEvent,
                    at("2026-10-14T14:00:00Z")
                ),
            ]
        );
        assert!(parsed.events.iter().all(|e| e.course_id.is_some()));
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(parse_with(SOURCE, "not a calendar", &[], &toronto()).is_err());
        let parsed = parse_with(SOURCE, &ics(""), &[], &toronto()).unwrap();
        assert!(parsed.events.is_empty());
    }

    #[test]
    fn redirects_stay_on_https_and_stop_after_five() {
        let url = |text: &str| url::Url::parse(text).unwrap();
        let https = [url("https://calendar.example.edu/feed.ics")];
        let local_http = [url("http://127.0.0.1:8080/feed.ics")];
        let allowed =
            |next: &str, previous: &[url::Url]| redirect_refusal(&url(next), previous).is_none();
        assert!(allowed("https://cdn.example.net/x.ics", &https));
        assert!(allowed("https://cdn.example.net/x.ics", &local_http));
        assert!(allowed("http://localhost:9/x.ics", &local_http));
        assert!(allowed("http://[::1]:9/x.ics", &local_http));
        for (next, previous) in [
            ("http://calendar.example.edu/x.ics", &https[..]),
            ("http://127.0.0.1:9/x.ics", &https[..]), // https never steps down
            ("http://calendar.example.edu/x.ics", &local_http[..]),
            ("http://127.0.0.2/x.ics", &local_http[..]),
            ("http://0.0.0.0/x.ics", &local_http[..]),
            ("http://localhost.evil.com/x.ics", &local_http[..]),
            ("webcal://calendar.example.edu/x.ics", &https[..]),
            ("ftp://calendar.example.edu/x.ics", &https[..]),
            ("file:///etc/passwd", &https[..]),
        ] {
            assert_eq!(
                redirect_refusal(&url(next), previous),
                Some(RedirectRefusal::Insecure),
                "{next}"
            );
        }
        let chain: Vec<url::Url> = (0..6)
            .map(|i| url(&format!("https://calendar.example.edu/{i}.ics")))
            .collect();
        assert!(
            allowed("https://calendar.example.edu/x.ics", &chain[..5]),
            "5th hop"
        );
        assert_eq!(
            redirect_refusal(&url("https://calendar.example.edu/x.ics"), &chain),
            Some(RedirectRefusal::TooMany),
            "6th hop"
        );
    }

    #[test]
    fn feed_urls_are_normalised_and_never_echoed_in_errors() {
        assert_eq!(
            normalize_feed_url(" webcal://calendar.example.edu/feed.ics?token=abc ").unwrap(),
            "https://calendar.example.edu/feed.ics?token=abc"
        );
        assert!(normalize_feed_url("http://127.0.0.1:8080/feed.ics").is_ok());
        for bad in [
            "http://calendar.example.edu/feed?token=abc",
            "ftp://x.example.edu/f",
            "nonsense token=abc",
            "",
        ] {
            let err = normalize_feed_url(bad).unwrap_err();
            assert!(!err.message.contains("token=abc"), "{}", err.message);
        }
    }
}
