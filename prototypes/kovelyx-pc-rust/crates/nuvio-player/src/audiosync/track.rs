//! Dialogue intervals of a subtitle file (`SubtitleSpeechTrack.kt`).

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_CUE_DURATION_MS: i64 = 20_000;
const START_HALF_WIDTH_MS: i64 = 80;

use super::timeline::FRAME_DURATION_MS;

pub struct SubtitleSpeechTrack {
    pub starts_ms: Vec<i64>,
    pub ends_ms: Vec<i64>,
    id: u64,
    starts_track: OnceLock<Arc<SubtitleSpeechTrack>>,
}

impl Clone for SubtitleSpeechTrack {
    fn clone(&self) -> Self {
        let starts = OnceLock::new();
        if let Some(track) = self.starts_track.get() {
            let _ = starts.set(track.clone());
        }
        Self {
            starts_ms: self.starts_ms.clone(),
            ends_ms: self.ends_ms.clone(),
            id: self.id,
            starts_track: starts,
        }
    }
}

static NEXT_TRACK_ID: AtomicU64 = AtomicU64::new(1);

impl SubtitleSpeechTrack {
    pub fn new(starts_ms: Vec<i64>, ends_ms: Vec<i64>) -> Self {
        Self {
            starts_ms,
            ends_ms,
            id: NEXT_TRACK_ID.fetch_add(1, Ordering::Relaxed),
            starts_track: OnceLock::new(),
        }
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub fn size(&self) -> usize {
        self.starts_ms.len()
    }

    /// Short intervals around each line start (see `SubtitleAudioAligner.speechStarts`).
    pub fn starts(&self) -> &SubtitleSpeechTrack {
        self.starts_track
            .get_or_init(|| {
                Arc::new(Self::new(
                    self.starts_ms
                        .iter()
                        .map(|start| start - START_HALF_WIDTH_MS)
                        .collect(),
                    self.starts_ms
                        .iter()
                        .map(|start| start + START_HALF_WIDTH_MS)
                        .collect(),
                ))
            })
            .as_ref()
    }

    pub fn render(&self, from_frame: i64, to_frame: i64, scale: f64) -> Vec<f64> {
        let mut out = vec![0.0; (to_frame - from_frame).max(0) as usize];
        self.render_into(&mut out, from_frame, scale);
        out
    }

    pub fn render_into(&self, out: &mut [f64], from_frame: i64, scale: f64) {
        out.fill(0.0);
        if out.is_empty() {
            return;
        }
        for index in 0..self.starts_ms.len() {
            let a = self.starts_ms[index] as f64 * scale / FRAME_DURATION_MS - from_frame as f64;
            let b = self.ends_ms[index] as f64 * scale / FRAME_DURATION_MS - from_frame as f64;
            if b <= 0.0 || a >= out.len() as f64 {
                continue;
            }
            let start = a.max(0.0);
            let end = b.min(out.len() as f64);
            let first = start as usize;
            let last = end as usize;
            if first == last {
                out[first] += end - start;
            } else {
                out[first] += first as f64 + 1.0 - start;
                for value in &mut out[first + 1..last] {
                    *value += 1.0;
                }
                if last < out.len() {
                    out[last] += end - last as f64;
                }
            }
        }
        for value in out {
            if *value > 1.0 {
                *value = 1.0;
            }
        }
    }

    /// Number of cues whose mapped interval overlaps media time `[from_ms, to_ms)`.
    pub fn count_cues_in(&self, from_ms: f64, to_ms: f64, scale: f64, shift_ms: f64) -> usize {
        self.starts_ms
            .iter()
            .zip(self.ends_ms.iter())
            .filter(|(start, end)| {
                let a = **start as f64 * scale + shift_ms;
                let b = **end as f64 * scale + shift_ms;
                b > from_ms && a < to_ms
            })
            .count()
    }

    /// Builds the track from `(startMs, endMs, text)` cues, dropping sound-effect and lyric-only cues.
    pub fn from_cues(cues: &[(i64, i64, String)]) -> Self {
        let mut kept: Vec<(i64, i64)> = cues
            .iter()
            .filter(|(start, end, _)| *start >= 0 && *end > *start && *end - *start < MAX_CUE_DURATION_MS)
            .filter(|(_, _, text)| Self::is_dialogue(text))
            .map(|(start, end, _)| (*start, *end))
            .collect();
        kept.sort_by_key(|(start, _)| *start);
        Self::new(
            kept.iter().map(|(start, _)| *start).collect(),
            kept.iter().map(|(_, end)| *end).collect(),
        )
    }

    pub(crate) fn is_dialogue(text: &str) -> bool {
        if text.trim().is_empty() {
            return true;
        }
        let tag = html_tag();
        let plain = tag.replace_all(text, "");
        let Some(filtered) = super::sdh::filter(&plain) else {
            return false;
        };
        let non_blank: Vec<&str> = filtered.lines().filter(|line| !line.trim().is_empty()).collect();
        if non_blank.is_empty() {
            return false;
        }
        let first = non_blank[0].trim();
        let last = non_blank[non_blank.len() - 1].trim();
        if (first.starts_with('♪') || first.starts_with('♫')) && (last.ends_with('♪') || last.ends_with('♫'))
        {
            return false;
        }
        non_blank
            .iter()
            .filter(|line| !music_only(line) && !music_line(line))
            .any(|line| line.chars().any(is_letter_or_digit))
    }
}

fn html_tag() -> &'static regex::Regex {
    static TAG: OnceLock<regex::Regex> = OnceLock::new();
    TAG.get_or_init(|| regex::Regex::new(r"</?[a-zA-Z][^>]*>").expect("html tag regex"))
}

fn music_only(line: &str) -> bool {
    super::sdh::music_only_regex().is_match(line)
}

fn music_line(line: &str) -> bool {
    super::sdh::music_line_regex().is_match(line)
}

/// Kotlin `Char.isLetterOrDigit`: Unicode letters + decimal digits (`Nd`).
fn is_letter_or_digit(ch: char) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^[\p{L}\p{Nd}]$").expect("letter or digit"));
    let mut buffer = [0u8; 4];
    re.is_match(ch.encode_utf8(&mut buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_cues_and_renders_frames() {
        let cues = vec![
            (0, 1000, "John: Hello".to_string()),
            (500, 1500, "[music]".to_string()),
            (2000, 3000, "♪ la la ♪".to_string()),
            (3000, 3100, "<i>Hi</i>".to_string()),
            (-1, 100, "bad".to_string()),
        ];
        let track = SubtitleSpeechTrack::from_cues(&cues);
        assert_eq!(track.size(), 2);
        assert_eq!(track.starts_ms, vec![0, 3000]);
        let rendered = track.render(0, 100, 1.0);
        let frame = FRAME_DURATION_MS;
        assert_eq!(rendered[0], 1.0);
        assert_eq!(rendered[30], 1.0);
        assert!((rendered[31] - 0.25).abs() < 1e-9);
        assert_eq!(rendered[32], 0.0);
        assert!((rendered[93] - 0.25).abs() < 1e-9);
        assert_eq!(rendered[94], 1.0);
        assert!((rendered[96] - 0.875).abs() < 1e-9);
        assert_eq!(rendered[97], 0.0);
        assert_eq!(track.render(1, 4, 1.0)[0], 1.0);
        assert_eq!(track.count_cues_in(0.0, frame, 1.0, 0.0), 1);
        let starts = track.starts();
        assert_eq!(starts.starts_ms[0], -START_HALF_WIDTH_MS);
        assert_eq!(starts.ends_ms[0], START_HALF_WIDTH_MS);
    }

    #[test]
    fn sound_effect_and_lyric_cues_are_ignored() {
        assert!(SubtitleSpeechTrack::is_dialogue("Where were you?"));
        assert!(SubtitleSpeechTrack::is_dialogue("JOHN: Where were you?"));
        assert!(SubtitleSpeechTrack::is_dialogue("<i>JOHN:</i> Where were you?"));
        assert!(SubtitleSpeechTrack::is_dialogue("Hello!\n♪ la la la ♪"));
        assert!(SubtitleSpeechTrack::is_dialogue("Hello!\nla la la ♪"));
        assert!(!SubtitleSpeechTrack::is_dialogue("[door slams]"));
        assert!(!SubtitleSpeechTrack::is_dialogue("(thunder rumbling)"));
        assert!(!SubtitleSpeechTrack::is_dialogue("♪ la la la ♪"));
        assert!(!SubtitleSpeechTrack::is_dialogue("<i>[door slams]</i>"));
        assert!(!SubtitleSpeechTrack::is_dialogue("<i> ♪ Vampirina ♪</i>"));
        assert!(!SubtitleSpeechTrack::is_dialogue(
            "<i> ♪ We were normal vampires</i>\n<i> in Transylvania ♪</i>"
        ));
        assert!(!SubtitleSpeechTrack::is_dialogue("♪ Line 1\nLine 2\nLine 3 ♪"));
    }

    #[test]
    fn line_starts_are_short_intervals_around_each_start() {
        let track = SubtitleSpeechTrack::from_cues(&[
            (1_000, 3_000, "Hello".to_string()),
            (5_000, 6_500, "There".to_string()),
        ]);
        let starts = track.starts();
        assert_eq!(starts.size(), 2);
        assert_eq!(starts.starts_ms, vec![920, 4_920]);
        assert_eq!(starts.ends_ms, vec![1_080, 5_080]);
    }
}
