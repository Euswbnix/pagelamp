//! A material's text for quote checks (docs/design/v0.3-course-calendar.md §7.5 V3): rebuilt
//! from its stored chunks with the chunk overlap removed, and compared in a normalised form.
//!
//! How chunks overlap (read from `pagelamp_extract::chunk`, which `ingest` calls with
//! `DEFAULT_CHUNK_CHARS` = 1800):
//! - every extracted segment (a page, a slide, a notebook cell, an HTML section) is chunked on
//!   its own; chunks never span segments and carry the segment's locator;
//! - within one segment, the next chunk starts about `max_chars / 10` characters (180) before
//!   the previous chunk's cut, moved forward to the start of a word, so the start of a chunk
//!   repeats the end of the previous one (at most 180 characters; exactly 180 in text without
//!   spaces);
//! - chunk texts are trimmed, and whitespace was normalised before chunking.
//!
//! So the rule implemented here: consecutive chunks with the same locator are joined after
//! removing the longest prefix of the later chunk (at most `MAX_OVERLAP_CHARS`, at least
//! `MIN_OVERLAP_CHARS` characters) that equals a suffix of the text built so far; chunks with
//! another locator (or no such overlap: a new segment with the same locator) start a new part.
//! Parts keep their locator, so a found quote can cite "p. 2".
//!
//! Matching form (V3): NFKC, lowercase, every run of whitespace one space, all dashes '-' and
//! all quotation marks straight quotes. A hyphen at the end of a line either broke a word
//! ("Decem-" / "ber 2") or belongs to it ("mid-" / "term"); a quote may write the word in one
//! piece either way, so it is looked for in the text as it stands and in both joined forms.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::model::Chunk;

/// Longest overlap removed between chunks: `DEFAULT_CHUNK_CHARS / 10`.
pub const MAX_OVERLAP_CHARS: usize = pagelamp_extract::DEFAULT_CHUNK_CHARS / 10;
/// Shorter common text between two chunks is a coincidence, not the chunker's overlap.
pub const MIN_OVERLAP_CHARS: usize = 20;

/// A stretch of a material's text under one locator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPart {
    pub locator: Option<String>,
    pub text: String,
}

/// The material's text from its chunks (in `ord` order), overlap removed.
pub fn rebuild_parts(chunks: &[Chunk]) -> Vec<TextPart> {
    let mut ordered: Vec<&Chunk> = chunks.iter().collect();
    ordered.sort_by_key(|chunk| chunk.ord);
    let mut parts: Vec<TextPart> = Vec::new();
    for chunk in ordered {
        if let Some(last) = parts.last_mut()
            && last.locator == chunk.locator
            && let Some(overlap) = overlap_chars(&last.text, &chunk.text)
        {
            let rest: String = chunk.text.chars().skip(overlap).collect();
            last.text.push_str(&rest);
            continue;
        }
        parts.push(TextPart {
            locator: chunk.locator.clone(),
            text: chunk.text.clone(),
        });
    }
    parts
}

/// The text that the calendar is read from: [`rebuild_parts`], without the addresses of links.
pub fn calendar_parts(chunks: &[Chunk]) -> Vec<TextPart> {
    let mut parts = rebuild_parts(chunks);
    for part in &mut parts {
        if let Cow::Owned(text) = without_addresses(&part.text) {
            part.text = text;
        }
    }
    parts
}

/// `text` without the addresses of its links, whose numbers and words are no dates or weeks of the
/// course: "Glass (https://example.edu/2025/10/12/no-class.html)" is "Glass". An address without
/// words of its own keeps its first part, so that its line or cell isn't empty.
pub fn without_addresses(text: &str) -> Cow<'_, str> {
    static OF_WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(\S)(?: \((?:https?://|mailto:|tel:|/|\.\.?/)[^\s()]*(?:\([^\s()]*\)[^\s()]*)*\))+",
        )
        .expect("valid regex")
    });
    static ALONE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)((?:https?://|(?-u:\b)www\.)[^\s/?#()|<>"]+)[/?#](?:[!-~&&[^|<>"]]*[a-z0-9/_=&#%+~$*@-])?"#,
        )
        .expect("valid regex")
    });
    match OF_WORDS.replace_all(text, "$1") {
        Cow::Borrowed(text) => ALONE.replace_all(text, "$1"),
        Cow::Owned(text) => Cow::Owned(ALONE.replace_all(&text, "$1").into_owned()),
    }
}

/// The length in characters of the longest prefix of `next` that `built` ends with, within
/// `MIN_OVERLAP_CHARS..=MAX_OVERLAP_CHARS`.
fn overlap_chars(built: &str, next: &str) -> Option<usize> {
    let next_chars: Vec<char> = next.chars().collect();
    let longest = MAX_OVERLAP_CHARS.min(next_chars.len());
    (MIN_OVERLAP_CHARS..=longest).rev().find(|&k| {
        let prefix: String = next_chars[..k].iter().collect();
        built.ends_with(&prefix)
    })
}

/// The matching form of `text` (see the module docs).
pub fn match_form(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.nfkc().flat_map(char::to_lowercase) {
        let c = match c {
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{fe58}' | '\u{fe63}' | '\u{ff0d}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' | '`' | '\u{00b4}' => {
                '\''
            }
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' | '\u{2033}' | '«' | '»' | '「'
            | '」' => '"',
            other => other,
        };
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    out
}

/// Where a quote was found: the part (for its locator), or across parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuoteMatch {
    /// The part holding the whole quote; None when it spans parts (e.g. two pages).
    pub part: Option<usize>,
}

/// How a hyphen before a line end is read when a quote is looked for.
#[derive(Clone, Copy)]
enum LineEnd {
    AsWritten,
    /// "decem- ber" is "december".
    BrokenWord,
    /// "mid- term" is "mid-term".
    Hyphenated,
}

impl LineEnd {
    const ALL: [LineEnd; 3] = [LineEnd::AsWritten, LineEnd::BrokenWord, LineEnd::Hyphenated];

    /// `text` (in matching form) with the hyphens between two letters joined this way.
    fn join(self, text: &str) -> Cow<'_, str> {
        static HYPHEN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(\p{L})- (\p{L})").expect("valid regex"));
        match self {
            LineEnd::AsWritten => Cow::Borrowed(text),
            LineEnd::BrokenWord => HYPHEN.replace_all(text, "$1$2"),
            LineEnd::Hyphenated => HYPHEN.replace_all(text, "$1-$2"),
        }
    }
}

/// Whether `quote` is in `parts` (V3). Parts are joined by a space for quotes that span them.
pub fn find_quote(parts: &[TextPart], quote: &str) -> Option<QuoteMatch> {
    let needle = match_form(quote);
    if needle.is_empty() {
        return None;
    }
    let texts: Vec<String> = parts.iter().map(|part| match_form(&part.text)).collect();
    let joined = texts.join(" ");
    LineEnd::ALL.into_iter().find_map(|form| {
        let needle = form.join(&needle);
        if let Some(index) = texts
            .iter()
            .position(|text| form.join(text).contains(needle.as_ref()))
        {
            return Some(QuoteMatch { part: Some(index) });
        }
        form.join(&joined)
            .contains(needle.as_ref())
            .then_some(QuoteMatch { part: None })
    })
}

/// Where `quote` starts in the parts joined by a space, for "is the header before the row"
/// checks: how many letters and digits come before it (the same however a line-end hyphen is
/// read).
pub fn quote_position(parts: &[TextPart], quote: &str) -> Option<usize> {
    let needle = match_form(quote);
    if needle.is_empty() {
        return None;
    }
    let joined = parts
        .iter()
        .map(|part| match_form(&part.text))
        .collect::<Vec<_>>()
        .join(" ");
    LineEnd::ALL.into_iter().find_map(|form| {
        let text = form.join(&joined);
        let at = text.find(form.join(&needle).as_ref())?;
        Some(text[..at].chars().filter(|c| c.is_alphanumeric()).count())
    })
}

/// A quote as the material writes it (its own line breaks, tabs and bars, which a reader's copy
/// may lack), and the text around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalWords {
    pub before: String,
    pub text: String,
    pub after: String,
}

/// The words of `quote` in `parts`, with the marks around them that fill up their lines (the
/// bar or the dash a table row starts with).
pub fn original_words(parts: &[TextPart], quote: &str) -> Option<OriginalWords> {
    let letters = |text: &str| {
        match_form(text)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count()
    };
    let (skipped, wanted) = (quote_position(parts, quote)?, letters(quote));
    let text: String = parts
        .iter()
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let (mut seen, mut start, mut end) = (0, None, None);
    for (at, c) in text.char_indices() {
        let counts = if c.is_ascii() {
            usize::from(c.is_ascii_alphanumeric())
        } else {
            letters(c.encode_utf8(&mut [0; 4]))
        };
        if counts == 0 {
            continue;
        }
        if seen >= skipped && start.is_none() {
            start = Some(at);
        }
        seen += counts;
        if seen >= skipped + wanted {
            end = Some(at + c.len_utf8());
            break;
        }
    }
    let (mut start, mut end) = (start?, end?);
    if match_form(&text[start..end])
        .chars()
        .filter(|c| c.is_alphanumeric())
        .ne(match_form(quote).chars().filter(|c| c.is_alphanumeric()))
    {
        return None;
    }
    let no_letter = |text: &str| !text.chars().any(char::is_alphanumeric);
    let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    if no_letter(&text[line_start..start]) {
        start = line_start;
    }
    let line_end = text[end..].find('\n').map_or(text.len(), |at| end + at);
    if no_letter(&text[end..line_end]) {
        end = line_end;
    }
    Some(OriginalWords {
        before: text[..start].to_string(),
        text: text[start..end].to_string(),
        after: text[end..].to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pagelamp_extract::{DEFAULT_CHUNK_CHARS, Segment, chunk_segments};

    /// Store-shaped chunks of `segments`, exactly as `ingest` makes them.
    fn stored(segments: &[Segment]) -> Vec<Chunk> {
        (0..)
            .zip(chunk_segments(segments, DEFAULT_CHUNK_CHARS))
            .map(|(ord, chunk)| Chunk {
                material_id: "m".into(),
                ord,
                locator: chunk.locator,
                text: chunk.text,
            })
            .collect()
    }

    fn segment(locator: &str, text: &str) -> Segment {
        Segment {
            locator: Some(locator.into()),
            text: text.into(),
        }
    }

    #[test]
    fn a_link_is_its_words() {
        for (text, expected) in [
            (
                "3\tGlass (https://example.edu/f/12?wrap=1)\tCh. 3",
                "3\tGlass\tCh. 3",
            ),
            ("Glass (/courses/1/files/12), then ash", "Glass, then ash"),
            (
                "Slides (https://a.example/1) (https://a.example/2).",
                "Slides.",
            ),
            (
                "Clay (https://example.edu/Clay_(pot)) on Oct 6",
                "Clay on Oct 6",
            ),
            ("Write to us (mailto:demo@example.edu).", "Write to us."),
            // Without words of its own.
            (
                "3\t(https://example.edu/2026/10/12)\tCh. 3",
                "3\t(https://example.edu)\tCh. 3",
            ),
            (
                "See https://example.edu/2026/10/12. No class today.",
                "See https://example.edu. No class today.",
            ),
            (
                "https://example.edu?week=3|Oct 6",
                "https://example.edu|Oct 6",
            ),
            (
                "www.example.edu/dates/2026-27/, www.example.edu",
                "www.example.edu, www.example.edu",
            ),
            (
                "见https://example.edu/10/12，10月14日停课",
                "见https://example.edu，10月14日停课",
            ),
        ] {
            assert_eq!(without_addresses(text), expected, "{text}");
        }
        for text in [
            "Reading week (October 26-30)",
            "Essay (and/or quiz) due Oct 6",
            "Lab 3 (DH 2060/65)",
            "Write to https://example.edu. Thank you",
        ] {
            assert!(
                matches!(without_addresses(text), Cow::Borrowed(_)),
                "{text}"
            );
        }
    }

    /// An address may be cut by a chunk's end; the stored text keeps it.
    #[test]
    fn addresses_go_after_the_chunks_are_put_together() {
        let link = format!(" (https://example.edu/{}2026/10/12)", "a/".repeat(60));
        for before in (DEFAULT_CHUNK_CHARS - 200..DEFAULT_CHUNK_CHARS + 20).step_by(7) {
            let page: String = long_page(40).chars().take(before).collect();
            let page = format!("{}x{link} {}", page.trim_end(), long_page(60));
            let chunks = stored(&[segment("p. 1", &page)]);
            assert_eq!(rebuild_parts(&chunks)[0].text, page);
            let parts = calendar_parts(&chunks);
            assert_eq!(parts[0].text, page.replace(&link, ""));
        }
    }

    /// A long synthetic outline page: numbered sentences, so any text is unique.
    fn long_page(sentences: usize) -> String {
        (0..sentences)
            .map(|i| format!("Sentence {i} of the synthetic outline talks about topic {i}."))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn rebuilding_removes_the_chunk_overlap() {
        let page = long_page(200);
        let chunks = stored(&[segment("p. 1", &page)]);
        assert!(chunks.len() > 4, "several chunks");
        let parts = rebuild_parts(&chunks);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].locator.as_deref(), Some("p. 1"));
        assert_eq!(parts[0].text, page);
    }

    #[test]
    fn rebuilding_handles_text_without_spaces() {
        let page: String = (0..900)
            .map(|i| char::from_u32(0x4e00 + (i % 500) as u32).unwrap())
            .collect::<String>()
            .repeat(3);
        let parts = rebuild_parts(&stored(&[segment("p. 2", &page)]));
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].text, page);
    }

    #[test]
    fn segments_stay_apart_and_keep_their_locators() {
        let chunks = stored(&[
            segment("p. 1", &long_page(60)),
            segment("p. 2", "Reading week: Oct 26–30."),
            segment("p. 3", &long_page(60)),
        ]);
        let parts = rebuild_parts(&chunks);
        let locators: Vec<Option<&str>> = parts.iter().map(|p| p.locator.as_deref()).collect();
        assert_eq!(locators, [Some("p. 1"), Some("p. 2"), Some("p. 3")]);
        let found = find_quote(&parts, "reading week: oct 26-30").unwrap();
        assert_eq!(found.part, Some(1));
    }

    /// CAL-39 (the chunk part): a 250-character quote across a chunk boundary is found.
    #[test]
    fn a_quote_across_a_chunk_boundary_is_found() {
        let page = long_page(200);
        let chunks = stored(&[segment("p. 4", &page)]);
        let first_end = chunks[0].text.chars().count();
        let chars: Vec<char> = page.chars().collect();
        // From before the second chunk's start (≤ 180 characters before the cut) to after the
        // first chunk's end.
        let quote: String = chars[first_end - 220..first_end + 30].iter().collect();
        assert_eq!(quote.chars().count(), 250);
        // Neither chunk holds all of it…
        assert!(chunks.iter().all(|c| !c.text.contains(&quote)));
        // …the rebuilt text does.
        let parts = rebuild_parts(&chunks);
        assert_eq!(
            find_quote(&parts, &quote),
            Some(QuoteMatch { part: Some(0) })
        );
    }

    #[test]
    fn matching_ignores_case_width_whitespace_dashes_and_quotes() {
        let parts = vec![TextPart {
            locator: None,
            text: "Reading Week:\n  Oct 26\u{2013}30 (\u{201c}no classes\u{201d})".into(),
        }];
        assert!(find_quote(&parts, "reading week: oct 26-30 (\"no classes\")").is_some());
        assert!(find_quote(&parts, "ＲＥＡＤＩＮＧ WEEK").is_some());
        assert!(find_quote(&parts, "reading week: oct 27").is_none());
        assert!(find_quote(&parts, "   ").is_none());
    }

    /// A reader may put a word back together that a line end broke, or keep its hyphen.
    #[test]
    fn a_word_broken_at_a_line_end_matches_however_it_is_quoted() {
        let parts = vec![
            TextPart {
                locator: Some("p. 1".into()),
                text: "Week  Topic\nThe last class is on Decem-\nber 2. The mid-\nterm is".into(),
            },
            TextPart {
                locator: Some("p. 2".into()),
                text: "in class. No class on Octo-".into(),
            },
            TextPart {
                locator: Some("p. 3".into()),
                text: "ber 12.".into(),
            },
        ];
        for quote in [
            "The last class is on Decem-\nber 2.",
            "The last class is on Decem- ber 2.",
            "The last class is on Decem-ber 2.",
            "The last class is on December 2.",
            "The mid-term is",
            "The mid-\nterm is",
        ] {
            let found = find_quote(&parts, quote);
            assert_eq!(found, Some(QuoteMatch { part: Some(0) }), "{quote}");
        }
        assert_eq!(
            find_quote(&parts, "No class on October 12."),
            Some(QuoteMatch { part: None })
        );
        // Only the hyphen is forgiven: other words and dates are still not in the text.
        for quote in [
            "The last class is on December 3.",
            "The last class is on Novem-\nber 2.",
            "The last class was on December 2.",
        ] {
            assert_eq!(find_quote(&parts, quote), None, "{quote}");
        }
        // Positions count the same in every form: a header stays before its row.
        let header = quote_position(&parts, "Week Topic");
        let row = quote_position(&parts, "class is on December 2");
        assert_eq!(header, Some(0));
        assert!(header < row, "{row:?}");
        assert_eq!(row, quote_position(&parts, "class is on Decem- ber 2"));
    }

    #[test]
    fn a_quote_spanning_two_pages_is_found_without_a_locator() {
        let parts = vec![
            TextPart {
                locator: Some("p. 1".into()),
                text: "Final exam period:".into(),
            },
            TextPart {
                locator: Some("p. 2".into()),
                text: "Dec 10-22".into(),
            },
        ];
        assert_eq!(
            find_quote(&parts, "final exam period: dec 10-22"),
            Some(QuoteMatch { part: None })
        );
    }

    #[test]
    fn short_common_text_is_not_an_overlap() {
        // Two separate segments with the same locator that happen to share a few characters.
        let chunks = vec![
            Chunk {
                material_id: "m".into(),
                ord: 0,
                locator: None,
                text: "Week 1: introduction.".into(),
            },
            Chunk {
                material_id: "m".into(),
                ord: 1,
                locator: None,
                text: "introduction. Week 2".into(),
            },
        ];
        let parts = rebuild_parts(&chunks);
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn a_quote_is_found_again_as_the_material_writes_it() {
        let part = |text: &str| TextPart {
            locator: None,
            text: text.into(),
        };
        let words = |parts: &[TextPart], quote: &str| {
            original_words(parts, quote).map(|words| (words.before, words.text))
        };
        let table = [
            part("Schedule"),
            part("Week\tTopic\n| 8 |\tReading week |\n– | Café ½ | Sept 8"),
        ];
        assert_eq!(
            words(&table, "8 Reading week"),
            None,
            "the bar is in the text"
        );
        assert_eq!(
            words(&table, "8 | Reading week"),
            Some((
                "Schedule\nWeek\tTopic\n".into(),
                "| 8 |\tReading week |".into()
            ))
        );
        // Marks that fill up the line belong to the row; other words don't.
        assert_eq!(
            words(&table, "Café ½ | Sept 8").unwrap().1,
            "– | Café ½ | Sept 8"
        );
        assert_eq!(words(&table, "Reading week |").unwrap().1, "Reading week |");
        assert_eq!(words(&table, "Writing week"), None);
        // Quoted from a Word file that was stored with a paragraph for each cell.
        let word = [part("7\tOct 20\tFish\n8\tOct 27\tBirds\tChapter 8")];
        assert_eq!(
            words(&word, "8\n\nOct 27\n\nBirds").unwrap().1,
            "8\tOct 27\tBirds"
        );
        let broken = [part("The last class is on Decem-\nber 8. Bye")];
        assert_eq!(
            words(&broken, "last class is on December 8").unwrap().1,
            "last class is on Decem-\nber 8"
        );
    }
}
