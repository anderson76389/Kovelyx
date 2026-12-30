//! Target subtitle timelines for AutoSync: SRT/WebVTT timing lines and ASS/SSA `[Events]`
//! (the subset of `AutoSyncSubtitleCueParser` the retimer needs), with
//! `AutoSyncAssDialogueFilter.dialogueEvents` and `normalizeExternalTimeline` at `3bc13a527`.

use super::Span;
use crate::subtitle_cues::timestamp;
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Event {
    pub start: i64,
    pub end: i64,
    pub style: String,
    pub name: String,
    pub effect: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Style {
    pub name: String,
    pub alignment: Option<i32>,
}

/// BOM stripped, newlines normalised (`cleanText`).
pub(super) fn clean(body: &str) -> String {
    body.replace('\u{feff}', "")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

pub(super) fn is_ttml(text: &str) -> bool {
    static TT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<tt[\s>]").unwrap());
    TT.is_match(&text[..text.floor_char_boundary(512)])
}

/// `hasAssEventsHeader`: any `[Events]` line, wherever embedded fonts push it.
pub(super) fn has_ass_events(text: &str) -> bool {
    text.lines()
        .any(|line| line.trim().eq_ignore_ascii_case("[events]"))
}

fn ass(text: &str) -> (Vec<Event>, Vec<Style>) {
    let (mut events, mut styles) = (Vec::new(), Vec::new());
    let mut section = String::new();
    let mut event_fields: Vec<String> = [
        "layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text",
    ]
    .map(String::from)
    .to_vec();
    let mut style_fields: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            section = line.to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let in_styles = section.contains("styles");
        if key == "format" {
            let fields = value
                .split(',')
                .map(|field| field.trim().to_ascii_lowercase())
                .collect();
            if section == "[events]" {
                event_fields = fields;
            } else if in_styles {
                style_fields = fields;
            }
        } else if key == "style" && in_styles {
            let parts: Vec<&str> = value.split(',').map(str::trim).collect();
            let field = |name: &str| {
                style_fields
                    .iter()
                    .position(|it| it == name)
                    .and_then(|index| parts.get(index))
            };
            if let Some(name) = field("name").or(parts.first()) {
                let raw_alignment = field("alignment").and_then(|value| value.parse::<i32>().ok());
                let alignment = if section == "[v4 styles]" {
                    match raw_alignment {
                        Some(value @ 5..=7) => Some(value + 2),
                        Some(value @ 9..=11) => Some(value - 5),
                        other => other,
                    }
                } else {
                    raw_alignment
                };
                styles.push(Style {
                    name: (*name).to_owned(),
                    alignment,
                });
            }
        } else if key == "dialogue" && section == "[events]" {
            let parts: Vec<&str> = value.splitn(event_fields.len().max(1), ',').collect();
            let field = |name: &str| {
                event_fields
                    .iter()
                    .position(|it| it == name)
                    .and_then(|index| parts.get(index))
                    .map(|value| value.trim())
                    .unwrap_or_default()
            };
            let (Some(start), Some(end)) = (timestamp(field("start")), timestamp(field("end"))) else {
                continue;
            };
            events.push(Event {
                start,
                end,
                style: field("style").to_owned(),
                name: field("name").to_owned(),
                effect: field("effect").to_owned(),
                text: event_fields
                    .iter()
                    .position(|it| it == "text")
                    .and_then(|index| parts.get(index))
                    .copied()
                    .unwrap_or_default()
                    .to_owned(),
            });
        }
    }
    (events, styles)
}

fn timing_lines(text: &str) -> Vec<Event> {
    let mut events = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if matches!(line.split_whitespace().next(), Some("NOTE" | "STYLE" | "REGION")) {
            lines.by_ref().take_while(|line| !line.is_empty()).for_each(drop);
        } else if let Some((start, end)) = line.split_once("-->") {
            let body = lines
                .by_ref()
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            if let (Some(start), Some(end)) = (timestamp(start.trim()), timestamp(end.trim())) {
                events.push(Event {
                    start,
                    end,
                    text: body,
                    ..Event::default()
                });
            }
        }
    }
    events
}

/// The analysed target timeline: ASS dialogue only (`dialogueEvents`), invalid spans dropped,
/// then `normalizeExternalTimeline` (sorted, exact duplicates by end and text removed).
pub(super) fn timeline(text: &str) -> Vec<Span> {
    timeline_for(text, None)
}

/// [`timeline`] with the format chosen like `AutoSyncSubtitleCueParser.parse(text, sourceUrl)`
/// (`AutoSyncSubtitleCueParser.kt:84-95`): WebVTT, ASS/SSA, TTML (by URL or `<tt`), else SRT.
/// TTML is parsed for matching (`AutomaticSubtitleSync.kt:1587-1599`); only its retime fails.
pub(super) fn timeline_for(text: &str, source_url: Option<&str>) -> Vec<Span> {
    let path = source_url
        .map(|url| url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase())
        .unwrap_or_default();
    let mut events = if path.ends_with(".vtt")
        || path.ends_with(".webvtt")
        || starts_with_trimmed(text, "WEBVTT")
    {
        timing_lines(text)
    } else if path.ends_with(".ass") || path.ends_with(".ssa") || has_ass_events(text) {
        let (events, styles) = ass(text);
        dialogue_events(events, &styles)
    } else if path.ends_with(".ttml") || path.ends_with(".dfxp") || path.ends_with(".xml") || is_ttml(text) {
        parse_ttml(text)
            .into_iter()
            .map(|cue| Event {
                start: cue.start_time_ms,
                end: cue.end_time_ms,
                text: cue.text,
                ..Event::default()
            })
            .collect()
    } else {
        timing_lines(text)
    };
    events.retain(|event| event.start >= 0 && event.end > event.start);
    events.sort_by_key(|event| event.start);
    let mut normalized: Vec<Event> = Vec::with_capacity(events.len());
    let mut group = 0;
    for event in events {
        if normalized.last().is_none_or(|last| last.start != event.start) {
            group = normalized.len();
            normalized.push(event);
        } else if !normalized[group..]
            .iter()
            .any(|kept| kept.end == event.end && kept.text == event.text)
        {
            normalized.push(event);
        }
    }
    sdh_dialogue(normalized)
        .into_iter()
        .map(|event| (event.start, event.end))
        .collect()
}

const SDH_MIN_DIALOGUE_CUES: usize = 20;
const SDH_MIN_CUES_TO_FILTER: usize = 10;
const SDH_MIN_RATIO_TO_FILTER: f64 = 0.05;

fn music(ch: char) -> bool {
    ('\u{2669}'..='\u{266C}').contains(&ch)
}

/// Port of `isPureSdhLine`: an optional speaker dash, then only music symbols, a lyric wrapped
/// in music symbols, or bracketed/parenthesised groups separated by whitespace or punctuation.
fn pure_sdh_line(line: &str) -> bool {
    let line = line
        .strip_prefix(['-', '\u{2013}', '\u{2014}'])
        .map_or(line, str::trim_start);
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return false;
    }
    let has_music = chars.iter().any(|ch| music(*ch));
    let has_word = chars.iter().any(|ch| !music(*ch) && ch.is_alphanumeric());
    if (has_music && !has_word) || (chars.len() >= 2 && music(chars[0]) && music(chars[chars.len() - 1])) {
        return true;
    }
    let (mut cursor, mut group) = (0, false);
    while cursor < chars.len() {
        let ch = chars[cursor];
        if ch == '[' || ch == '(' {
            let close = if ch == '[' { ']' } else { ')' };
            let mut depth = 1;
            cursor += 1;
            while cursor < chars.len() && depth > 0 {
                if chars[cursor] == ch {
                    depth += 1;
                } else if chars[cursor] == close {
                    depth -= 1;
                }
                cursor += 1;
            }
            if depth != 0 {
                return false;
            }
            group = true;
        } else if ch.is_whitespace() || ",.:;-".contains(ch) || music(ch) {
            cursor += 1;
        } else {
            return false;
        }
    }
    group
}

/// Port of `isPureSdhCueText` on the cue text without markup: every non-blank line is a pure
/// sound or music description.
pub(super) fn pure_sdh(text: &str) -> bool {
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^<>\n]*>|\{[^{}\n]*\}").unwrap());
    let plain = MARKUP
        .replace_all(text, "")
        .replace("\\N", "\n")
        .replace("\\n", "\n");
    let lines: Vec<&str> = plain
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    !lines.is_empty() && lines.iter().all(|line| pure_sdh_line(line))
}

/// Port of `AutoSyncSdhCueFilter.dialogueCues`: drops pure SDH cues when there are at least ten,
/// they are 5 % of the cues and 20 dialogue cues remain.
fn sdh_dialogue(events: Vec<Event>) -> Vec<Event> {
    let total = events.len();
    if total < SDH_MIN_DIALOGUE_CUES + SDH_MIN_CUES_TO_FILTER {
        return events;
    }
    let sdh: Vec<bool> = events.iter().map(|event| pure_sdh(&event.text)).collect();
    let count = sdh.iter().filter(|it| **it).count();
    if count < SDH_MIN_CUES_TO_FILTER
        || total - count < SDH_MIN_DIALOGUE_CUES
        || (count as f64 / total as f64) < SDH_MIN_RATIO_TO_FILTER
    {
        return events;
    }
    events
        .into_iter()
        .zip(sdh)
        .filter(|(_, sdh)| !sdh)
        .map(|(event, _)| event)
        .collect()
}

const MIN_DIALOGUE_EVENTS: usize = 20;
const TYPESET_STYLE_RATIO: f64 = 0.5;

static NON_DIALOGUE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^a-z])(?:signs?|songs?|lyrics?|karaoke|kara|kfx|fx|op|ed|opening|ending|insert|romaji|kanji|title|eyecatch|preview|next|logo|credits?|staff|notes?|tl ?note|typeset|ts|ruby|furigana|screen|text)(?:$|[^a-z])",
    )
    .unwrap()
});
static DIALOGUE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^a-z])(?:default|main|dialog|dialogue|dial|italics?|flashback|thoughts?|internal|narrat\w*|overlap|top|alt|sub|subs|subtitles?)(?:$|[^a-z])",
    )
    .unwrap()
});

/// Port of `hasTypesetTag`: `\pos(`, `\move(`, `\org(`, `\clip(`, `\iclip(`, `\t(`, `\p1-9`,
/// karaoke `\k`/`\kf`/`\ko` with digits, `\fr[xyz]` with a number and `\fax`/`\fay` inside `{...}`.
pub(super) fn has_typeset_tag(raw: &str) -> bool {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\(?i:(?:pos|move|org|i?clip)\s*\(|t\s*\(|k[fo]?[0-9]|fr[xyz]?-?[0-9]|fa[xy])|\\p[1-9]")
            .unwrap()
    });
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{[^}]*\}?").unwrap());
    BLOCK.find_iter(raw).any(|block| TAG.is_match(block.as_str()))
}

fn dialogue_style(name: &str, style: Option<&Style>, total: usize, typeset: usize) -> bool {
    let named = DIALOGUE_NAME.is_match(name);
    if !named && NON_DIALOGUE_NAME.is_match(name) {
        return false;
    }
    if !named
        && style
            .and_then(|it| it.alignment)
            .is_some_and(|alignment| (4..=6).contains(&alignment))
    {
        return false;
    }
    (typeset as f64) < total as f64 * TYPESET_STYLE_RATIO
}

/// Port of `dialogueEvents`: dialogue styles (by name, middle-row alignment and typeset share),
/// minus typeset events, events with an Effect and non-dialogue actors. Falls back to every event
/// below 20.
pub(super) fn dialogue_events(events: Vec<Event>, styles: &[Style]) -> Vec<Event> {
    if events.len() < MIN_DIALOGUE_EVENTS {
        return events;
    }
    let by_name: HashMap<String, &Style> = styles
        .iter()
        .map(|style| (style.name.to_lowercase(), style))
        .collect();
    let typeset: Vec<bool> = events.iter().map(|event| has_typeset_tag(&event.text)).collect();
    let mut totals: HashMap<String, (usize, usize)> = HashMap::new();
    for (event, typeset) in events.iter().zip(&typeset) {
        let entry = totals.entry(event.style.to_lowercase()).or_default();
        entry.0 += 1;
        entry.1 += usize::from(*typeset);
    }
    let dialogue: Vec<Event> = events
        .iter()
        .zip(&typeset)
        .filter(|(event, typeset)| {
            let style = event.style.to_lowercase();
            let (total, typeset_count) = totals[&style];
            if !dialogue_style(&style, by_name.get(&style).copied(), total, typeset_count) || **typeset {
                return false;
            }
            if !event.effect.trim().is_empty() {
                return false;
            }
            let actor = event.name.to_lowercase();
            actor.is_empty() || DIALOGUE_NAME.is_match(&actor) || !NON_DIALOGUE_NAME.is_match(&actor)
        })
        .map(|(event, _)| event.clone())
        .collect();
    if dialogue.len() < MIN_DIALOGUE_EVENTS {
        events
    } else {
        dialogue
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleSyncCue {
    pub start_time_ms: i64,
    pub end_time_ms: i64,
    pub text: String,
}

fn trim_start_index(text: &str, start: usize, end: usize) -> usize {
    let mut i = start;
    while i < end {
        let ch = text[i..].chars().next().unwrap();
        if !kotlin_is_whitespace(ch) {
            break;
        }
        i += ch.len_utf8();
    }
    i
}
fn trim_end_index(text: &str, start: usize, end: usize) -> usize {
    let mut i = end;
    while i > start {
        let ch = text[..i].chars().next_back().unwrap();
        if !kotlin_is_whitespace(ch) {
            break;
        }
        i -= ch.len_utf8();
    }
    i
}
fn kotlin_is_whitespace(ch: char) -> bool {
    (ch.is_whitespace() && ch != '\u{0085}') || ('\u{001C}'..='\u{001F}').contains(&ch)
}
fn is_all_digits(text: &str, start: usize, end: usize) -> bool {
    start < end && text[start..end].chars().all(|c| c.is_ascii_digit())
}
fn parse_timestamp_ms_range(text: &str, raw_start: usize, raw_end: usize) -> Option<i64> {
    let start = trim_start_index(text, raw_start, raw_end);
    let end = trim_end_index(text, start, raw_end);
    if start >= end {
        return None;
    }
    let bytes = &text[start..end];
    let mut i = 0usize;
    let parse_digits = |i: &mut usize| -> (i64, usize) {
        let mut value = 0i64;
        let mut count = 0usize;
        while *i < bytes.len() && bytes.as_bytes()[*i].is_ascii_digit() {
            value = value * 10 + i64::from(bytes.as_bytes()[*i] - b'0');
            count += 1;
            *i += 1;
        }
        (value, count)
    };
    let (p1, d1) = parse_digits(&mut i);
    if d1 == 0 || i >= bytes.len() || bytes.as_bytes()[i] != b':' {
        return None;
    }
    i += 1;
    let (p2, d2) = parse_digits(&mut i);
    if d2 == 0 {
        return None;
    }
    let (hours, minutes, seconds);
    if i < bytes.len() && bytes.as_bytes()[i] == b':' {
        i += 1;
        if d2 > 2 {
            return None;
        }
        let (p3, d3) = parse_digits(&mut i);
        if d3 != 2 {
            return None;
        }
        hours = p1;
        minutes = p2;
        seconds = p3;
    } else {
        if d1 > 2 || d2 != 2 {
            return None;
        }
        hours = 0;
        minutes = p1;
        seconds = p2;
    }
    let mut millis = 0i64;
    if i < bytes.len() {
        let sep = bytes.as_bytes()[i];
        if sep != b'.' && sep != b',' {
            return None;
        }
        i += 1;
        let mut frac = 0usize;
        while i < bytes.len() {
            let b = bytes.as_bytes()[i];
            if !b.is_ascii_digit() {
                return None;
            }
            if frac < 3 {
                millis = millis * 10 + i64::from(b - b'0');
            }
            frac += 1;
            i += 1;
        }
        if frac == 0 {
            return None;
        }
        if frac == 1 {
            millis *= 100;
        } else if frac == 2 {
            millis *= 10;
        }
    }
    if i != bytes.len() {
        return None;
    }
    Some(((hours * 3600) + (minutes * 60) + seconds) * 1000 + millis)
}
fn index_of_arrow(text: &str, start: usize, end: usize) -> Option<usize> {
    if end < start + 3 {
        return None;
    }
    text[start..end].find("-->").map(|it| start + it)
}
fn parse_start_end_time_ms_range(text: &str, start: usize, end: usize) -> Option<(i64, i64)> {
    let arrow = index_of_arrow(text, start, end)?;
    if index_of_arrow(text, arrow + 3, end).is_some() {
        return None;
    }
    let mut left_start = trim_start_index(text, start, arrow);
    let mut left_end = trim_end_index(text, left_start, arrow);
    if let Some(space) = text[left_start..left_end].find([' ', '\t']) {
        left_end = left_start + space;
    }
    let mut right_start = trim_start_index(text, arrow + 3, end);
    let mut right_end = trim_end_index(text, right_start, end);
    if let Some(space) = text[right_start..right_end].find([' ', '\t']) {
        right_end = right_start + space;
    }
    let _ = (&mut left_start, &mut right_start);
    let start_ms = parse_timestamp_ms_range(text, left_start, left_end)?;
    let end_ms = parse_timestamp_ms_range(text, right_start, right_end)?;
    Some((start_ms, end_ms))
}
fn matches_literal(text: &str, offset: usize, literal: &str) -> bool {
    text[offset..].starts_with(literal)
}
fn is_strippable_tag(text: &str, start: usize, end: usize) -> bool {
    if start >= end {
        return false;
    }
    let content = &text[start..end];
    let mut i = 0usize;
    let bytes = content.as_bytes();
    if bytes.first() == Some(&b'/') {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            i += 1;
        } else {
            break;
        }
    }
    if i > name_start && (i == bytes.len() || bytes[i] == b' ') {
        return true;
    }
    parse_timestamp_ms_range(text, start, end).is_some()
}
fn normalize_cue_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut line_has_content = false;
    let mut pending_space = false;
    let mut i = 0usize;
    let push_char = |ch: char, out: &mut String, line_has_content: &mut bool, pending_space: &mut bool| {
        if ch == ' ' || ch == '\t' {
            if *line_has_content {
                *pending_space = true;
            }
        } else if ch == '\n' {
            *line_has_content = false;
            *pending_space = false;
        } else if kotlin_is_whitespace(ch) {
            if *line_has_content {
                if *pending_space {
                    out.push(' ');
                    *pending_space = false;
                }
                out.push(ch);
            }
        } else {
            if !*line_has_content && !out.is_empty() {
                out.push('\n');
            } else if *pending_space {
                out.push(' ');
            }
            *pending_space = false;
            *line_has_content = true;
            out.push(ch);
        }
    };
    while i < input.len() {
        let ch = input[i..].chars().next().unwrap();
        if ch == '<' {
            if let Some(rel) = input[i + 1..].find('>') {
                let close = i + 1 + rel;
                if close > i + 1 && is_strippable_tag(input, i + 1, close) {
                    i = close + 1;
                    continue;
                }
            }
            push_char('<', &mut out, &mut line_has_content, &mut pending_space);
            i += 1;
        } else if ch == '&' {
            if matches_literal(input, i, "&nbsp;") {
                if line_has_content {
                    pending_space = true;
                }
                i += 6;
            } else if matches_literal(input, i, "&amp;") {
                push_char('&', &mut out, &mut line_has_content, &mut pending_space);
                i += 5;
            } else if matches_literal(input, i, "&lt;") {
                push_char('<', &mut out, &mut line_has_content, &mut pending_space);
                i += 4;
            } else if matches_literal(input, i, "&gt;") {
                push_char('>', &mut out, &mut line_has_content, &mut pending_space);
                i += 4;
            } else if matches_literal(input, i, "&quot;") {
                push_char('"', &mut out, &mut line_has_content, &mut pending_space);
                i += 6;
            } else {
                push_char('&', &mut out, &mut line_has_content, &mut pending_space);
                i += 1;
            }
        } else {
            push_char(ch, &mut out, &mut line_has_content, &mut pending_space);
            i += ch.len_utf8();
        }
    }
    while let Some(ch) = out.chars().next_back() {
        if kotlin_is_whitespace(ch) && ch != '\n' {
            out.pop();
        } else {
            break;
        }
    }
    out
}
fn skip_to_blank_line(text: &str, mut pos: usize) -> usize {
    let bytes = text.as_bytes();
    while pos < bytes.len() {
        let line_end = text[pos..].find('\n').map(|it| pos + it).unwrap_or(bytes.len());
        let next = line_end + 1;
        let trimmed = trim_start_index(text, pos, line_end);
        pos = next;
        if trimmed >= line_end {
            break;
        }
    }
    pos
}
fn parse_srt(text: &str) -> Vec<SubtitleSyncCue> {
    let len = text.len();
    let mut cues = Vec::new();
    let mut pos = 0usize;
    while pos < len {
        let mut line_end = text[pos..].find('\n').map(|it| pos + it).unwrap_or(len);
        let mut t_start = trim_start_index(text, pos, line_end);
        let mut t_end = trim_end_index(text, t_start, line_end);
        while t_start >= t_end {
            pos = line_end + 1;
            if pos >= len {
                return cues;
            }
            line_end = text[pos..].find('\n').map(|it| pos + it).unwrap_or(len);
            t_start = trim_start_index(text, pos, line_end);
            t_end = trim_end_index(text, t_start, line_end);
        }
        let mut timing_start = t_start;
        let mut timing_end = t_end;
        pos = line_end + 1;
        if is_all_digits(text, t_start, t_end) && pos < len {
            let next_end = text[pos..].find('\n').map(|it| pos + it).unwrap_or(len);
            let next_start = trim_start_index(text, pos, next_end);
            let next_trim = trim_end_index(text, next_start, next_end);
            pos = next_end + 1;
            if next_start >= next_trim {
                continue;
            }
            timing_start = next_start;
            timing_end = next_trim;
        }
        let Some((start, end)) = parse_start_end_time_ms_range(text, timing_start, timing_end) else {
            pos = skip_to_blank_line(text, pos);
            continue;
        };
        if end <= start {
            pos = skip_to_blank_line(text, pos);
            continue;
        }
        let mut body = String::new();
        while pos < len {
            let n_end = text[pos..].find('\n').map(|it| pos + it).unwrap_or(len);
            let nt_start = trim_start_index(text, pos, n_end);
            let nt_end = trim_end_index(text, nt_start, n_end);
            if nt_start >= nt_end {
                pos = n_end + 1;
                break;
            }
            if !body.is_empty() {
                if parse_start_end_time_ms_range(text, nt_start, nt_end).is_some() {
                    break;
                }
                if is_all_digits(text, nt_start, nt_end) && n_end + 1 < len {
                    let peek_end = text[n_end + 1..]
                        .find('\n')
                        .map(|it| n_end + 1 + it)
                        .unwrap_or(len);
                    let p_start = trim_start_index(text, n_end + 1, peek_end);
                    let p_end = trim_end_index(text, p_start, peek_end);
                    if p_start < p_end && parse_start_end_time_ms_range(text, p_start, p_end).is_some() {
                        break;
                    }
                }
            }
            pos = n_end + 1;
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(&text[nt_start..nt_end]);
        }
        if body.is_empty() {
            continue;
        }
        let cue_text = normalize_cue_text(&body);
        if !cue_text.is_empty() {
            cues.push(SubtitleSyncCue {
                start_time_ms: start,
                end_time_ms: end,
                text: cue_text,
            });
        }
    }
    cues
}
fn starts_with_trimmed(text: &str, prefix: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.len() >= prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix)
}
fn is_vtt_metadata_header(line: &str) -> bool {
    line == "STYLE"
        || line == "REGION"
        || line == "NOTE"
        || line.starts_with("NOTE ")
        || line.starts_with("NOTE\t")
}
fn parse_vtt(text: &str) -> Vec<SubtitleSyncCue> {
    let len = text.len();
    let mut cues = Vec::new();
    let mut pos = 0usize;
    while pos < len {
        let line_end = text[pos..].find('\n').map(|it| pos + it).unwrap_or(len);
        let t_start = trim_start_index(text, pos, line_end);
        let t_end = trim_end_index(text, t_start, line_end);
        let next_pos = line_end + 1;
        if t_start >= t_end
            || text[t_start..t_end].len() >= 6 && text[t_start..t_start + 6].eq_ignore_ascii_case("WEBVTT")
        {
            pos = next_pos;
            continue;
        }
        if is_vtt_metadata_header(&text[t_start..t_end]) {
            let peek_end = if next_pos < len {
                text[next_pos..].find('\n').map(|it| next_pos + it).unwrap_or(len)
            } else {
                len
            };
            let peek_start = if next_pos < len {
                trim_start_index(text, next_pos, peek_end)
            } else {
                len
            };
            let peek_end_trim = if next_pos < len {
                trim_end_index(text, peek_start, peek_end)
            } else {
                len
            };
            if peek_start >= peek_end_trim || index_of_arrow(text, peek_start, peek_end_trim).is_none() {
                pos = skip_to_blank_line(text, next_pos);
                continue;
            }
        }
        let mut timing_start = t_start;
        let mut timing_end = t_end;
        let mut text_pos = next_pos;
        if index_of_arrow(text, timing_start, timing_end).is_none() {
            if next_pos >= len {
                pos = next_pos;
                continue;
            }
            let next_line_end = text[next_pos..].find('\n').map(|it| next_pos + it).unwrap_or(len);
            let next_t_start = trim_start_index(text, next_pos, next_line_end);
            let next_t_end = trim_end_index(text, next_t_start, next_line_end);
            if index_of_arrow(text, next_t_start, next_t_end).is_none() {
                pos = next_pos;
                continue;
            }
            timing_start = next_t_start;
            timing_end = next_t_end;
            text_pos = next_line_end + 1;
        }
        let Some((start, end)) = parse_start_end_time_ms_range(text, timing_start, timing_end) else {
            pos = next_pos;
            continue;
        };
        if end <= start {
            pos = next_pos;
            continue;
        }
        let mut body = String::new();
        let mut scan_pos = text_pos;
        while scan_pos < len {
            let n_end = text[scan_pos..].find('\n').map(|it| scan_pos + it).unwrap_or(len);
            let nt_start = trim_start_index(text, scan_pos, n_end);
            let nt_end = trim_end_index(text, nt_start, n_end);
            scan_pos = n_end + 1;
            if nt_start >= nt_end {
                break;
            }
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(&text[nt_start..nt_end]);
        }
        if !body.is_empty() {
            let cue_text = normalize_cue_text(&body);
            if !cue_text.is_empty() {
                cues.push(SubtitleSyncCue {
                    start_time_ms: start,
                    end_time_ms: end,
                    text: cue_text,
                });
            }
        }
        pos = scan_pos;
    }
    cues
}
fn strip_ass_overrides(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '{' {
            if let Some(close) = chars[i + 1..].iter().position(|c| *c == '}') {
                i += close + 2;
                continue;
            }
        } else if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == 'N' || next == 'n' {
                out.push('\n');
                i += 2;
                continue;
            } else if next == 'h' {
                out.push(' ');
                i += 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}
fn parse_ass_cues(text: &str) -> Vec<SubtitleSyncCue> {
    let (events, styles) = ass(text);
    let filtered = dialogue_events(events, &styles);
    let mut cues: Vec<SubtitleSyncCue> = filtered
        .into_iter()
        .filter_map(|event| {
            let body = normalize_cue_text(&strip_ass_overrides(&event.text));
            (!body.is_empty()).then_some(SubtitleSyncCue {
                start_time_ms: event.start,
                end_time_ms: event.end,
                text: body,
            })
        })
        .collect();
    cues.sort_by_key(|cue| cue.start_time_ms);
    cues
}
fn ttml_frame_rate(text: &str) -> f64 {
    static ROOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<tt\b([^>]*)>").unwrap());
    static TTP_FR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bttp:frameRate\s*=\s*["']([^"']+)["']"#).unwrap());
    static FR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bframeRate\s*=\s*["']([^"']+)["']"#).unwrap());
    static TTP_MUL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bttp:frameRateMultiplier\s*=\s*["']([^"']+)["']"#).unwrap());
    static MUL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bframeRateMultiplier\s*=\s*["']([^"']+)["']"#).unwrap());
    let root = ROOT
        .captures(text)
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str())
        .unwrap_or("");
    let base = TTP_FR
        .captures(root)
        .or_else(|| FR.captures(root))
        .and_then(|cap| cap[1].trim().parse::<f64>().ok())
        .unwrap_or(30.0);
    let multiplier = TTP_MUL
        .captures(root)
        .or_else(|| MUL.captures(root))
        .and_then(|cap| {
            let parts: Vec<&str> = cap[1].split_whitespace().collect();
            if parts.len() == 2 {
                let a = parts[0].parse::<f64>().ok()?;
                let b = parts[1].parse::<f64>().ok()?;
                (b > 0.0).then_some(a / b)
            } else {
                None
            }
        })
        .unwrap_or(1.0);
    let effective = base * multiplier;
    if effective.is_finite() && effective > 0.0 {
        effective
    } else {
        30.0
    }
}
fn parse_ttml_timestamp(raw: &str, frame_rate: f64) -> Option<i64> {
    let cleaned = raw.trim().split(' ').next().unwrap_or("");
    if cleaned.is_empty() {
        return None;
    }
    let parts: Vec<&str> = cleaned.split(':').collect();
    if parts.len() == 4 && frame_rate.is_finite() && frame_rate > 0.0 {
        let hours = parts[0].parse::<i64>().ok()?;
        let minutes = parts[1].parse::<i64>().ok()?;
        let seconds = parts[2].parse::<i64>().ok()?;
        let frames = parts[3].parse::<f64>().ok()?;
        let frame_ms = frames * 1_000.0 / frame_rate;
        return Some(
            ((hours as f64 * 3_600_000.0 + minutes as f64 * 60_000.0 + seconds as f64 * 1_000.0 + frame_ms)
                as i64)
                .max(0),
        );
    }
    if let Some(ms) = parse_timestamp_ms_range(cleaned, 0, cleaned.len()) {
        return Some(ms);
    }
    static OFFSET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([0-9]+(?:\.[0-9]+)?)(ms|h|m|s)$").unwrap());
    let cap = OFFSET.captures(cleaned)?;
    let value = cap[1].parse::<f64>().ok()?;
    let multiplier = match cap[2].to_ascii_lowercase().as_str() {
        "h" => 3_600_000.0,
        "m" => 60_000.0,
        "s" => 1_000.0,
        "ms" => 1.0,
        _ => return None,
    };
    Some(((value * multiplier) as i64).max(0))
}
fn parse_ttml(text: &str) -> Vec<SubtitleSyncCue> {
    static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<p\b([^>]*)>(.*?)</p>").unwrap());
    static BEGIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bbegin\s*=\s*["']([^"']+)["']"#).unwrap());
    static START: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bstart\s*=\s*["']([^"']+)["']"#).unwrap());
    static END: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bend\s*=\s*["']([^"']+)["']"#).unwrap());
    static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
    let frame_rate = ttml_frame_rate(text);
    let attr = |attrs: &str, re: &Regex| {
        re.captures(attrs)
            .and_then(|cap| cap.get(1))
            .map(|m| m.as_str().trim().to_string())
            .filter(|it| !it.is_empty())
    };
    let mut cues: Vec<SubtitleSyncCue> = PARAGRAPH
        .captures_iter(text)
        .filter_map(|cap| {
            let attrs = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let start_raw = attr(attrs, &BEGIN).or_else(|| attr(attrs, &START))?;
            let start = parse_ttml_timestamp(&start_raw, frame_rate)?;
            let end = attr(attrs, &END)
                .and_then(|it| parse_ttml_timestamp(&it, frame_rate))
                .unwrap_or(start + 3000);
            if end - start <= 0 {
                return None;
            }
            let raw_body = cap.get(2).map(|m| m.as_str()).unwrap_or("");
            let with_breaks = if raw_body.contains('<') {
                BR.replace_all(raw_body, "\n").to_string()
            } else {
                raw_body.to_string()
            };
            let body = normalize_cue_text(&with_breaks);
            (!body.is_empty()).then_some(SubtitleSyncCue {
                start_time_ms: start,
                end_time_ms: end,
                text: body,
            })
        })
        .collect();
    cues.sort_by_key(|cue| cue.start_time_ms);
    cues
}
/// `PlayerSubtitleCueParser.fileExtension` (`PlayerSubtitleCueParser.kt:27-33,48-67`): the
/// extension of the copy an external player gets, from the URL path or the text itself.
pub fn subtitle_file_extension(text: &str, source_url: &str) -> &'static str {
    let cleaned = clean(text);
    let path = source_url
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let sample = cleaned.chars().take(4_096).collect::<String>().to_lowercase();
    if path.ends_with(".vtt") || path.ends_with(".webvtt") || cleaned.trim_start().starts_with("WEBVTT") {
        "vtt"
    } else if path.ends_with(".ass")
        || path.ends_with(".ssa")
        || (sample.contains("[events]") && sample.contains("dialogue:"))
    {
        "ass"
    } else if path.ends_with(".ttml")
        || path.ends_with(".dfxp")
        || path.ends_with(".xml")
        || is_ttml(&cleaned)
    {
        "ttml"
    } else {
        "srt"
    }
}

pub fn parse_cues(text: &str, source_url: Option<&str>) -> Vec<SubtitleSyncCue> {
    let cleaned = clean(text);
    let path = source_url
        .map(|url| url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase())
        .unwrap_or_default();
    if path.ends_with(".vtt") || path.ends_with(".webvtt") || starts_with_trimmed(&cleaned, "WEBVTT") {
        parse_vtt(&cleaned)
    } else if path.ends_with(".ass") || path.ends_with(".ssa") || has_ass_events(&cleaned) {
        parse_ass_cues(&cleaned)
    } else if path.ends_with(".ttml")
        || path.ends_with(".dfxp")
        || path.ends_with(".xml")
        || is_ttml(&cleaned)
    {
        parse_ttml(&cleaned)
    } else {
        parse_srt(&cleaned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_copies_take_the_upstream_file_extension() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nHi\n";
        assert_eq!(
            subtitle_file_extension(srt, "https://example.invalid/sub?id=1"),
            "srt"
        );
        assert_eq!(
            subtitle_file_extension(
                "\u{feff}WEBVTT\n\n00:01.000 --> 00:02.000\nHi",
                "https://example.invalid/download"
            ),
            "vtt"
        );
        assert_eq!(
            subtitle_file_extension(srt, "https://example.invalid/a.VTT#t"),
            "vtt"
        );
        assert_eq!(
            subtitle_file_extension(
                "[Script Info]\n[Events]\nDialogue: 0,0:00:01.00,0:00:02.00,,,0,0,0,,Hi",
                "https://example.invalid/x"
            ),
            "ass"
        );
        assert_eq!(
            subtitle_file_extension("[Events]\nno dialogue lines", "https://example.invalid/x"),
            "srt"
        );
        assert_eq!(
            subtitle_file_extension(
                "<?xml version=\"1.0\"?><tt xmlns=\"x\"></tt>",
                "https://example.invalid/x"
            ),
            "ttml"
        );
        assert_eq!(
            subtitle_file_extension(srt, "https://example.invalid/a.dfxp"),
            "ttml"
        );
    }

    #[test]
    fn pure_sdh_cues_are_recognised_and_filtered() {
        assert!(pure_sdh("[door slams]"));
        assert!(pure_sdh("- (sighs)\n<i>[music playing]</i>"));
        assert!(pure_sdh("\u{266a} la la \u{266a}"));
        assert!(pure_sdh("\u{266a} \u{266a}"));
        assert!(!pure_sdh("(whispering) Come here."));
        assert!(!pure_sdh("[door slams\nHello"));
        let mut text = String::new();
        for index in 0..40 {
            let body = if index % 4 == 0 { "[thunder]" } else { "Line" };
            text += &format!(
                "{index}\n00:00:{:02},000 --> 00:00:{:02},500\n{body}\n\n",
                index, index
            );
        }
        assert_eq!(timeline(&text).len(), 30);
    }

    #[test]
    fn typeset_tags_are_detected_only_inside_override_blocks() {
        assert!(has_typeset_tag(r"{\pos(320,50)}Sign"));
        assert!(has_typeset_tag(r"{\an8\k25}ka{\k30}ra"));
        assert!(has_typeset_tag(r"{\frz-12}Tilted"));
        assert!(has_typeset_tag(r"{\p1}m 0 0 l 10 10"));
        assert!(!has_typeset_tag(r"{\i1}Hello{\i0} \pos(1,2)"));
        assert!(!has_typeset_tag(r"{\fs20\c&H00FF00&}Plain"));
    }

    #[test]
    fn ass_targets_keep_only_dialogue_and_vtt_skips_notes() {
        let mut ass = String::from(
            "[Script Info]\n[V4+ Styles]\nFormat: Name, Fontname, Alignment\nStyle: Default,Arial,2\nStyle: Sign,Arial,8\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        );
        for index in 0..25 {
            let start = index * 4;
            ass += &format!(
                "Dialogue: 0,0:00:{start:02}.00,0:00:{:02}.50,Default,,0,0,0,,Line, with comma\n",
                start + 2
            );
        }
        ass += "Dialogue: 0,0:01:50.00,0:01:59.00,Sign,,0,0,0,,{\\pos(1,1)}Shop\n";
        ass += "Dialogue: 0,0:01:51.00,0:01:52.00,Default,,0,0,0,Signs,Scroll\n";
        let cues = timeline(&clean(&ass));
        assert_eq!(cues.len(), 25);
        assert_eq!(cues[1], (4_000, 6_500));
        let vtt = "WEBVTT\n\nNOTE skipped\n00:01.000 --> 00:02.000\n\n00:00:03.000 --> 00:00:04.500 line:0\nHi\n\n00:00:03.000 --> 00:00:04.500\nHi\n";
        assert_eq!(timeline(vtt), [(3_000, 4_500)]);
        assert!(is_ttml("<?xml version=\"1.0\"?><tt xmlns=\"x\">"));
    }
    #[test]
    fn ttml_targets_have_a_timeline_for_matching() {
        let ttml = "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\"><body><div>\
            <p begin=\"00:00:01.000\" end=\"00:00:02.000\">One</p>\
            <p begin=\"00:00:05.000\" end=\"00:00:06.500\">Two<br/>lines</p></div></body></tt>";
        assert_eq!(timeline(ttml), vec![(1_000, 2_000), (5_000, 6_500)]);
        let dfxp = ttml.replacen("<tt xmlns", "<root><x", 1);
        assert!(timeline(&dfxp).is_empty());
        assert_eq!(
            timeline_for(&dfxp, Some("https://example.invalid/sub.dfxp?x=1")),
            vec![(1_000, 2_000), (5_000, 6_500)]
        );
    }

    #[test]
    fn full_cue_parser_reads_srt_vtt_ass_and_ttml() {
        let srt = "1\n00:00:01,000 --> 00:00:02,500\n<i>Hello</i> &amp; bye\n\n2\n00:00:03,000 --> 00:00:04,000\nSecond\n";
        let cues = parse_cues(srt, Some("https://x/a.srt"));
        assert_eq!(cues.len(), 2);
        assert_eq!(
            cues[0],
            SubtitleSyncCue {
                start_time_ms: 1000,
                end_time_ms: 2500,
                text: "Hello & bye".into()
            }
        );
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000\nHi\n";
        assert_eq!(parse_cues(vtt, None)[0].text, "Hi");
        let ttml =
            "<tt ttp:frameRate=\"30\"><p begin=\"00:00:01.000\" end=\"00:00:02.000\">Line<br/>Two</p></tt>";
        assert_eq!(parse_cues(ttml, None)[0].text, "Line\nTwo");
    }

    #[test]
    fn kotlin_whitespace_matches_char_is_whitespace() {
        for ch in '\u{001C}'..='\u{001F}' {
            assert!(kotlin_is_whitespace(ch), "U+{:04X}", ch as u32);
        }
        assert!(!kotlin_is_whitespace('\u{0085}'));
        assert!(kotlin_is_whitespace('\u{00A0}'));
        assert!(kotlin_is_whitespace('\u{2028}'));
        assert!(kotlin_is_whitespace(' '));
        assert!(!kotlin_is_whitespace('a'));
    }
}
