//! Ports of `AutoSyncTimelineTimeMapper` and `AutoSyncSubtitleTextRetimer` at `3bc13a527`:
//! only timestamps are rewritten, so SRT/WebVTT settings and ASS styling stay intact.

use super::Span;
use super::target;
use crate::subtitle_cues::timestamp;

const EXACT_BOUNDARY_TOLERANCE_MS: i64 = 20;
const BOUNDARY_TOLERANCE_MS: i64 = 500;
const ASS_MIN_DURATION_MS: i64 = 10;

/// Port of `SubtitleTimeMapping`: maps an original start or end time to the retimed one.
pub(super) trait SubtitleTimeMapping {
    fn map_start_ms(&self, original_ms: i64) -> i64;
    fn map_end_ms(&self, original_ms: i64) -> i64;
}

/// Maps original times to the nearest retimed cue boundary within 500 ms (keeping the scaled
/// distance beyond 20 ms), otherwise through the whole-film transform.
pub(super) struct Mapper {
    starts: Vec<(i64, i64)>,
    ends: Vec<(i64, i64)>,
    scale: f64,
    intercept_ms: f64,
}

impl Mapper {
    pub fn new(originals: &[Span], retimed: &[Span], scale: f64, intercept_ms: f64) -> Self {
        let mut starts: Vec<(i64, i64)> = originals.iter().zip(retimed).map(|(o, r)| (o.0, r.0)).collect();
        let mut ends: Vec<(i64, i64)> = originals.iter().zip(retimed).map(|(o, r)| (o.1, r.1)).collect();
        starts.sort_by_key(|pair| pair.0);
        ends.sort_by_key(|pair| pair.0);
        Self {
            starts,
            ends,
            scale,
            intercept_ms,
        }
    }

    fn map(&self, original: i64, pairs: &[(i64, i64)]) -> i64 {
        if !pairs.is_empty() {
            let low = pairs.partition_point(|pair| pair.0 < original);
            let mut best: Option<(usize, i64)> = None;
            let first = low.saturating_sub(2);
            for (index, pair) in pairs
                .iter()
                .enumerate()
                .take((low + 2).min(pairs.len() - 1) + 1)
                .skip(first)
            {
                let error = (pair.0 - original).abs();
                if best.is_none_or(|it| error < it.1) {
                    best = Some((index, error));
                }
            }
            if let Some((index, error)) = best
                && error <= BOUNDARY_TOLERANCE_MS
            {
                if error <= EXACT_BOUNDARY_TOLERANCE_MS {
                    return pairs[index].1.max(0);
                }
                let delta = ((original - pairs[index].0) as f64 * self.scale).round() as i64;
                return (pairs[index].1 + delta).max(0);
            }
        }
        ((original as f64 * self.scale + self.intercept_ms).round() as i64).max(0)
    }

    pub fn start(&self, original: i64) -> i64 {
        self.map(original, &self.starts)
    }

    pub fn end(&self, original: i64) -> i64 {
        self.map(original, &self.ends)
    }
}

impl SubtitleTimeMapping for Mapper {
    fn map_start_ms(&self, original_ms: i64) -> i64 {
        self.start(original_ms)
    }

    fn map_end_ms(&self, original_ms: i64) -> i64 {
        self.end(original_ms)
    }
}

struct Entry {
    start_range: (usize, usize),
    end_range: (usize, usize),
    original: Span,
    start: i64,
    end: i64,
}

fn two(out: &mut String, value: i64) {
    out.push_str(&format!("{value:02}"));
}

/// `HH:MM:SS,mmm` in the original's style: same separator, hours if it had them or needs them.
fn like(out: &mut String, ms: i64, sample: &str) {
    let hours = ms / 3_600_000;
    if sample.matches(':').count() >= 2 || hours > 0 {
        two(out, hours);
        out.push(':');
    }
    two(out, ms / 60_000 % 60);
    out.push(':');
    two(out, ms / 1000 % 60);
    out.push(if sample.contains('.') { '.' } else { ',' });
    out.push_str(&format!("{:03}", ms % 1000));
}

/// ASS time `H:MM:SS.CC`, rounded to centiseconds.
fn ass_time(out: &mut String, ms: i64) {
    let centis = (ms + 5) / 10;
    out.push_str(&(centis / 360_000).to_string());
    out.push(':');
    two(out, centis / 6_000 % 60);
    out.push(':');
    two(out, centis / 100 % 60);
    out.push('.');
    two(out, centis % 100);
}

fn trimmed(text: &str, from: usize, to: usize) -> (usize, usize) {
    let slice = &text[from..to];
    let start = from + (slice.len() - slice.trim_start().len());
    (start, start + text[start..to].trim_end().len())
}

/// SRT and WebVTT: every `start --> end` line, keeping cue settings after the end time.
fn timing_lines(text: &str, mapper: &dyn SubtitleTimeMapping) -> Option<String> {
    let mut entries = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let body_end = offset + line.trim_end_matches('\n').len();
        if let Some(arrow) = text[offset..body_end].find("-->").map(|at| offset + at) {
            let start_range = trimmed(text, offset, arrow);
            let end_from = trimmed(text, arrow + 3, body_end).0;
            let end_to = end_from
                + text[end_from..body_end]
                    .bytes()
                    .take_while(|byte| byte.is_ascii_digit() || matches!(byte, b':' | b'.' | b','))
                    .count();
            if let (Some(start), Some(end)) = (
                timestamp(&text[start_range.0..start_range.1]),
                timestamp(&text[end_from..end_to]),
            ) {
                let original_end = end.max(start + 1);
                let mapped_start = mapper.map_start_ms(start);
                entries.push(Entry {
                    start_range,
                    end_range: (end_from, end_to),
                    original: (start, original_end),
                    start: mapped_start,
                    end: mapper.map_end_ms(original_end).max(mapped_start + 1),
                });
            }
        }
        offset += line.len();
    }
    if entries.is_empty() {
        return None;
    }
    for index in 0..entries.len() - 1 {
        if entries[index].original.1 > entries[index + 1].original.0 {
            continue;
        }
        let next = entries[index + 1].start;
        if entries[index].end > next && next > entries[index].start {
            entries[index].end = next;
        }
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut cursor = 0;
    for entry in &entries {
        out.push_str(&text[cursor..entry.start_range.0]);
        like(
            &mut out,
            entry.start,
            &text[entry.start_range.0..entry.start_range.1],
        );
        out.push_str(&text[entry.start_range.1..entry.end_range.0]);
        like(&mut out, entry.end, &text[entry.end_range.0..entry.end_range.1]);
        cursor = entry.end_range.1;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

/// ASS/SSA: the Start and End fields of each `Dialogue` line in `[Events]`.
fn ass(text: &str, mapper: &dyn SubtitleTimeMapping) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 64);
    let (mut in_events, mut fields, mut start_index, mut end_index) = (false, 10, 1, 2);
    let mut rewritten = 0;
    for (number, line) in text.split('\n').enumerate() {
        if number > 0 {
            out.push('\n');
        }
        let trimmed_line = line.trim();
        if trimmed_line.starts_with('[') && trimmed_line.ends_with(']') {
            in_events = trimmed_line.eq_ignore_ascii_case("[events]");
        } else if in_events && trimmed_line.len() >= 7 && trimmed_line[..7].eq_ignore_ascii_case("format:") {
            let names: Vec<&str> = trimmed_line[7..].split(',').map(str::trim).collect();
            fields = names.len();
            start_index = names
                .iter()
                .position(|it| it.eq_ignore_ascii_case("start"))
                .unwrap_or(1);
            end_index = names
                .iter()
                .position(|it| it.eq_ignore_ascii_case("end"))
                .unwrap_or(2);
        } else if in_events
            && trimmed_line.len() >= 9
            && trimmed_line[..9].eq_ignore_ascii_case("dialogue:")
            && let Some(colon) = line.find(':')
            && start_index != end_index
        {
            let mut parts = Vec::new();
            let mut from = colon + 1;
            for _ in 0..fields.saturating_sub(1) {
                let Some(comma) = line[from..].find(',') else {
                    break;
                };
                parts.push((from, from + comma));
                from += comma + 1;
            }
            parts.push((from, line.len()));
            if parts.len() > start_index.max(end_index) {
                let start_range = trimmed(line, parts[start_index].0, parts[start_index].1);
                let end_range = trimmed(line, parts[end_index].0, parts[end_index].1);
                if let (Some(start), Some(end)) = (
                    timestamp(&line[start_range.0..start_range.1]),
                    timestamp(&line[end_range.0..end_range.1]),
                ) {
                    let mapped_start = mapper.map_start_ms(start);
                    let mapped_end = mapper
                        .map_end_ms(end.max(start + 1))
                        .max(mapped_start + ASS_MIN_DURATION_MS);
                    let (first, first_time, second, second_time) = if start_index < end_index {
                        (start_range, mapped_start, end_range, mapped_end)
                    } else {
                        (end_range, mapped_end, start_range, mapped_start)
                    };
                    out.push_str(&line[..first.0]);
                    ass_time(&mut out, first_time);
                    out.push_str(&line[first.1..second.0]);
                    ass_time(&mut out, second_time);
                    out.push_str(&line[second.1..]);
                    rewritten += 1;
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    (rewritten > 0).then_some(out)
}

/// Port of `retime(body, mapper)`: `None` for TTML or text without timing to rewrite.
pub(super) fn retime(text: &str, mapper: &dyn SubtitleTimeMapping) -> Option<String> {
    if target::is_ttml(text) {
        return None;
    }
    if target::has_ass_events(text) {
        ass(text, mapper)
    } else {
        timing_lines(text, mapper)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shift(by: i64) -> Mapper {
        Mapper::new(&[], &[], 1.0, by as f64)
    }

    #[test]
    fn timing_lines_keep_style_and_settings() {
        let vtt = "WEBVTT\n\n01:02.500 --> 01:04.000 align:start\n<i>Hi</i>\n\n00:00:05,000 --> 00:00:06,000\nBye\n";
        let out = retime(vtt, &shift(-1_500)).unwrap();
        assert!(
            out.contains("01:01.000 --> 01:02.500 align:start\n<i>Hi</i>"),
            "{out}"
        );
        assert!(out.contains("00:00:03,500 --> 00:00:04,500\nBye"), "{out}");
        let late = retime(
            &vtt.replace("01:02.500 --> 01:04.000", "59:59.500 --> 59:59.900"),
            &shift(3_000),
        )
        .unwrap();
        assert_eq!(
            late.lines().nth(2),
            Some("01:00:02.500 --> 01:00:02.900 align:start")
        );
    }

    #[test]
    fn ass_rewrites_only_dialogue_times() {
        let ass = "[V4+ Styles]\nStyle: Default,Arial\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nComment: 0,0:00:01.00,0:00:02.00,Default,x\nDialogue: 0,0:00:01.00,0:00:02.00,Default,{\\i1}One, two\n";
        let out = retime(ass, &shift(2_345)).unwrap();
        assert!(
            out.ends_with("Dialogue: 0,0:00:03.35,0:00:04.35,Default,{\\i1}One, two\n"),
            "{out}"
        );
        assert!(out.contains("Comment: 0,0:00:01.00,0:00:02.00"));
        assert!(retime("<tt xmlns=\"x\"><p begin=\"1s\"/></tt>", &shift(1)).is_none());
    }

    #[test]
    fn mapper_snaps_to_boundaries_and_keeps_relative_offsets() {
        let mapper = Mapper::new(&[(10_000, 12_000)], &[(11_000, 13_400)], 1.0, 900.0);
        assert_eq!(mapper.start(10_010), 11_000);
        assert_eq!(mapper.start(10_300), 11_300);
        assert_eq!(mapper.end(12_000), 13_400);
        assert_eq!(mapper.start(50_000), 50_900);
    }
}
