//! iCalendar feed source (see the crate docs): fetch → parse VEVENTs → `Event`s.
//!
//! The feed URL is a SECRET (Canvas feed URLs embed a private token): it is never logged and
//! never appears in an error message — reqwest errors are stripped of their URL.
//! RRULE recurrences are not expanded (v0.1): a recurring event contributes its first
//! occurrence only, which is enough for deadlines (Canvas emits one VEVENT per due date).

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveTime, TimeZone, Utc};
use icalendar::{CalendarDateTime, Component, DatePerhapsTime};
use pagelamp_core::Store;
use pagelamp_core::calendar_entry::{canvas_feed_kind, meeting_kind, named_kind};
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

/// Canvas appends the course in brackets: "Assignment 1 [DEMO101 F LEC0101]".
static BRACKET_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\[([^\[\]]+)\]\s*$").expect("valid regex"));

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
                let end_at = end.as_ref().and_then(|e| instant(e, tz));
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
        let kind = classify(uid, &raw_summary, description, starts_at.is_some());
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
            course_id: bracket
                .and_then(|b| course_for_hint(b, known_courses))
                .map(|c| c.id.clone()),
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

/// What an entry is. Canvas's feed says it (`canvas_feed_kind`), and the title can say more: that
/// an assignment is a quiz or an exam, or that an ordinary entry is one. In another calendar only
/// the words tell: the title's and, for an entry that doesn't last (`lasts`), the description's.
/// A description that says when homework is due belongs to a class as often as not, and Canvas's
/// descriptions are an assignment's instructions ("test your code"), so neither is asked. The
/// description is only used here: it is never stored (docs/ARCHITECTURE.md §3 rule 4).
fn classify(uid: &str, summary: &str, description: &str, lasts: bool) -> EventKind {
    match canvas_feed_kind(uid) {
        Some(EventKind::ClassEvent) => meeting_kind(summary),
        Some(due) => named_kind(summary).unwrap_or(due),
        None if lasts => meeting_kind(summary),
        None => named_kind(summary)
            .or_else(|| named_kind(description))
            .unwrap_or(EventKind::ClassEvent),
    }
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

    #[test]
    fn classification_prefers_the_summary() {
        // An entry of another calendar at one moment.
        let classify =
            |summary, description| classify("1@example.edu", summary, description, false);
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
            (
                "event-calendar-event-5",
                "Assignment 2 due",
                "",
                AssignmentDue,
            ),
        ] {
            for lasts in [false, true] {
                assert_eq!(
                    classify(uid, summary, description, lasts),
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
            ("Lecture 7: Hypothesis test", "", QuizDue, ClassEvent),
            ("Midterm review session", "", Exam, ClassEvent),
            ("Midterm 1", "", Exam, Exam),
            ("Quiz 3", due, QuizDue, QuizDue),
        ] {
            let kind = |lasts| classify("lab-3@example.edu", summary, description, lasts);
            assert_eq!((kind(false), kind(true)), (moment, lasting), "{summary}");
        }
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
