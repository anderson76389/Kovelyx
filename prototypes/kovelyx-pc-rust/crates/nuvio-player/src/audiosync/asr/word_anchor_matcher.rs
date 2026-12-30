//! Recognised words against a same-language subtitle (`WordAnchorMatcher.kt`).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use regex::Regex;

pub const MAX_SHIFT_SEC: f64 = 60.0;
const WINDOW_SEC: f64 = 0.7;
const MAX_OCCURRENCES: usize = 6;
const MIN_RATE_SPAN_SEC: f64 = 180.0;
const MIN_RATE_SEGMENTS: usize = 5;
const LOCAL_WINDOW_SEC: f64 = 120.0;
const RATE_MARGIN: f64 = 1.3;
const WEIGHT_UNITS: i32 = 60;
const PLACE_CAP_UNITS: i32 = 90;
const NO_CAP: i32 = i32::MAX;
const RATE_CANDIDATES: [f64; 6] = [
    24_000.0 / 23_976.0,
    23_976.0 / 24_000.0,
    25.0 / 23.976,
    23.976 / 25.0,
    25.0 / 24.0,
    24.0 / 25.0,
];

fn stop_words() -> &'static HashSet<&'static str> {
    static STOP: OnceLock<HashSet<&'static str>> = OnceLock::new();
    STOP.get_or_init(|| {
        "the a an and or but to of in on at for is it i you he she we they me my your our his her its \
         be are was were am do did not no yes so that this with as what who how why oh uh um"
            .split_whitespace()
            .collect()
    })
}
fn tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>|\{[^}]*\}").expect("tag regex"))
}
fn non_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^\p{L}\p{Nd}']").expect("non word regex"))
}
fn ascii_space_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[ \t\n\x0B\x0C\r]+").expect("ascii space regex"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeardWord {
    pub time_sec: f64,
    pub text: String,
    pub segment: i32,
    pub key: String,
}
impl HeardWord {
    pub fn new(time_sec: f64, text: impl Into<String>, segment: i32) -> Self {
        let text = text.into();
        let key = WordAnchorMatcher::normalize(&text);
        Self {
            time_sec,
            text,
            segment,
            key,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnchorFit {
    pub scale: f64,
    pub shift_sec: f64,
    pub score: f64,
    pub segments: usize,
    pub runner_up: f64,
    pub span_sec: f64,
    pub anchor_sec: f64,
    pub first_sec: f64,
    pub last_sec: f64,
}
impl AnchorFit {
    pub fn is_confident(&self) -> bool {
        self.segments >= 3 && self.score >= 3.0 && self.score >= 2.5 * self.runner_up.max(0.5)
    }
}

struct SubWord {
    time_sec: f64,
    word: String,
    first_in_cue: bool,
}

pub struct WordAnchorMatcher {
    id: u64,
    words: Vec<SubWord>,
    index: HashMap<String, Vec<usize>>,
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

impl WordAnchorMatcher {
    pub fn new(cues: &[(i64, i64, String)]) -> Self {
        let mut sorted: Vec<&(i64, i64, String)> = cues.iter().collect();
        sorted.sort_by_key(|(start, _, _)| *start);
        let mut words = Vec::new();
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        for (start_ms, end_ms, text) in sorted {
            let tokens = Self::tokenize(text);
            if tokens.is_empty() {
                continue;
            }
            let duration_ms = (*end_ms - *start_ms).max(1);
            for (k, word) in tokens.iter().enumerate() {
                let time_sec =
                    (*start_ms as f64 + duration_ms as f64 * k as f64 / tokens.len() as f64) / 1_000.0;
                index.entry(word.clone()).or_default().push(words.len());
                words.push(SubWord {
                    time_sec,
                    word: word.clone(),
                    first_in_cue: k == 0,
                });
            }
        }
        Self {
            id: NEXT_ID.fetch_add(1, AtomicOrdering::Relaxed),
            words,
            index,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
    pub fn normalize(word: &str) -> String {
        let lower = word.to_lowercase();
        non_word_re()
            .replace_all(&lower, "")
            .trim_matches('\'')
            .to_string()
    }
    pub fn tokenize(text: &str) -> Vec<String> {
        let replaced = tag_re().replace_all(text, " ");
        ascii_space_re()
            .split(&replaced)
            .map(Self::normalize)
            .filter(|word| !word.is_empty())
            .collect()
    }
    pub fn votes(&self, heard: &[HeardWord]) -> Votes {
        Votes::new(self, heard)
    }
    pub fn fit(&self, heard: &[HeardWord], max_shift_sec: f64) -> Option<AnchorFit> {
        self.fit_votes(&self.votes(heard), max_shift_sec)
    }
    pub fn fit_default(&self, heard: &[HeardWord]) -> Option<AnchorFit> {
        self.fit(heard, MAX_SHIFT_SEC)
    }
    pub fn fit_votes(&self, votes: &Votes, max_shift_sec: f64) -> Option<AnchorFit> {
        assert_eq!(votes.owner, self.id, "votes belong to another matcher");
        if votes.size == 0 {
            return None;
        }
        let anchors: Vec<usize> = (0..votes.size).collect();
        let unit = self.cluster(votes, &anchors, 1.0, max_shift_sec, NO_CAP);
        let mut min_media = f64::INFINITY;
        let mut max_media = f64::NEG_INFINITY;
        for &anchor in &anchors {
            min_media = min_media.min(votes.media_sec[anchor]);
            max_media = max_media.max(votes.media_sec[anchor]);
        }
        if max_media - min_media < MIN_RATE_SPAN_SEC {
            return unit;
        }
        let unit_score = unit.as_ref().map_or(0.0, |f| f.score);
        let mut best = unit.clone();
        for scale in RATE_CANDIDATES {
            let Some(fit) = self.cluster(votes, &anchors, scale, max_shift_sec, NO_CAP) else {
                continue;
            };
            if fit.segments < MIN_RATE_SEGMENTS {
                continue;
            }
            if fit.score > best.as_ref().map_or(0.0, |v| v.score) * RATE_MARGIN
                && fit.score > unit_score * RATE_MARGIN
            {
                best = Some(fit);
            }
        }
        if best != unit {
            return best;
        }
        let unit_by_place = self.cluster(votes, &anchors, 1.0, max_shift_sec, PLACE_CAP_UNITS);
        let mut by_place: Option<AnchorFit> = None;
        for scale in RATE_CANDIDATES {
            let Some(fit) = self.cluster(votes, &anchors, scale, max_shift_sec, PLACE_CAP_UNITS) else {
                continue;
            };
            if fit.segments < MIN_RATE_SEGMENTS || fit.span_sec < MIN_RATE_SPAN_SEC || !fit.is_confident() {
                continue;
            }
            if fit.score > by_place.as_ref().map_or(0.0, |v| v.score) * RATE_MARGIN
                && fit.score > unit_by_place.as_ref().map_or(0.0, |v| v.score) * RATE_MARGIN
            {
                by_place = Some(fit);
            }
        }
        by_place.or(unit)
    }
    pub fn fit_votes_default(&self, votes: &Votes) -> Option<AnchorFit> {
        self.fit_votes(votes, MAX_SHIFT_SEC)
    }
    pub fn local_fits(&self, heard: &[HeardWord], scale: f64, window_sec: f64) -> Vec<AnchorFit> {
        self.local_fits_votes(&self.votes(heard), scale, window_sec)
    }
    pub fn local_fits_default(&self, votes: &Votes, scale: f64) -> Vec<AnchorFit> {
        self.local_fits_votes(votes, scale, LOCAL_WINDOW_SEC)
    }
    pub fn local_fits_votes(&self, votes: &Votes, scale: f64, window_sec: f64) -> Vec<AnchorFit> {
        assert_eq!(votes.owner, self.id, "votes belong to another matcher");
        if votes.size == 0 {
            return Vec::new();
        }
        let mut order: HashMap<i64, usize> = HashMap::new();
        let mut regions: Vec<Vec<usize>> = Vec::new();
        for anchor in 0..votes.size {
            let key = (votes.media_sec[anchor] / window_sec) as i64;
            let index = *order.entry(key).or_insert_with(|| {
                regions.push(Vec::new());
                regions.len() - 1
            });
            regions[index].push(anchor);
        }
        let mut fits: Vec<AnchorFit> = regions
            .iter()
            .filter_map(|region| {
                self.cluster(votes, region, scale, MAX_SHIFT_SEC, NO_CAP)
                    .filter(AnchorFit::is_confident)
            })
            .collect();
        fits.sort_by(|a, b| a.anchor_sec.total_cmp(&b.anchor_sec));
        fits
    }
    pub fn fit_by_place(&self, heard: &[HeardWord], scale: f64) -> Option<AnchorFit> {
        self.fit_by_place_votes(&self.votes(heard), scale)
    }
    pub fn fit_by_place_votes(&self, votes: &Votes, scale: f64) -> Option<AnchorFit> {
        assert_eq!(votes.owner, self.id, "votes belong to another matcher");
        if votes.size == 0 {
            return None;
        }
        let anchors: Vec<usize> = (0..votes.size).collect();
        self.cluster(votes, &anchors, scale, MAX_SHIFT_SEC, PLACE_CAP_UNITS)
            .filter(AnchorFit::is_confident)
    }
    fn cluster(
        &self,
        votes: &Votes,
        anchors: &[usize],
        scale: f64,
        max_shift_sec: f64,
        place_cap_units: i32,
    ) -> Option<AnchorFit> {
        let mut kept: Vec<(f64, usize)> = Vec::new();
        for &anchor in anchors {
            let shift = votes.media_sec[anchor] - scale * votes.sub_sec[anchor];
            if shift.abs() <= max_shift_sec {
                kept.push((shift, anchor));
            }
        }
        if kept.is_empty() {
            return None;
        }
        kept.sort_by(|a, b| a.0.total_cmp(&b.0));
        let entries: Vec<usize> = kept.iter().map(|(_, a)| *a).collect();
        let shifts: Vec<f64> = kept.iter().map(|(s, _)| *s).collect();
        let mut best_score: i64 = -1;
        let mut best_from = 0;
        let mut best_to = 0;
        let mut best_segments = 0;
        let mut from = 0;
        let mut window = Tally::new(votes, place_cap_units);
        for to in 0..entries.len() {
            window.add(entries[to] as i32);
            while shifts[to] - shifts[from] > WINDOW_SEC {
                window.remove(entries[from] as i32);
                from += 1;
            }
            let segments = window.segments;
            let score = window.units * segments.min(6) as i64;
            if score > best_score {
                best_score = score;
                best_from = from;
                best_to = to;
                best_segments = segments;
            }
        }
        let mut firsts = Vec::new();
        let mut in_cluster = Vec::new();
        let mut times = Vec::new();
        for k in best_from..=best_to {
            in_cluster.push(shifts[k]);
            let entry = entries[k];
            times.push(votes.media_sec[entry]);
            if votes.first[entry] {
                firsts.push(shifts[k]);
            }
        }
        let center = if firsts.len() >= 2 {
            median(firsts)
        } else {
            median(in_cluster)
        };
        let far: Vec<usize> = (0..entries.len())
            .filter(|index| (shifts[*index] - center).abs() > 2.0)
            .collect();
        let mut runner_up = 0i64;
        let mut f = 0;
        let mut far_window = Tally::new(votes, place_cap_units);
        for t in 0..far.len() {
            far_window.add(entries[far[t]] as i32);
            while shifts[far[t]] - shifts[far[f]] > WINDOW_SEC {
                far_window.remove(entries[far[f]] as i32);
                f += 1;
            }
            runner_up = runner_up.max(far_window.units);
        }
        let min_time = times.iter().copied().fold(f64::INFINITY, f64::min);
        let max_time = times.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        Some(AnchorFit {
            scale,
            shift_sec: center,
            score: best_score as f64 / (WEIGHT_UNITS as f64 * 6.0),
            segments: best_segments,
            runner_up: runner_up as f64 / WEIGHT_UNITS as f64,
            span_sec: max_time - min_time,
            anchor_sec: median(times),
            first_sec: min_time,
            last_sec: max_time,
        })
    }
}

pub struct Votes {
    owner: u64,
    pub(crate) size: usize,
    pub(crate) media_sec: Vec<f64>,
    pub(crate) sub_sec: Vec<f64>,
    pub(crate) units: Vec<i32>,
    pub(crate) segment: Vec<i32>,
    pub(crate) place: Vec<i32>,
    pub(crate) first: Vec<bool>,
    pub(crate) segment_count: usize,
    pub(crate) place_count: usize,
}
impl Votes {
    fn new(matcher: &WordAnchorMatcher, heard: &[HeardWord]) -> Self {
        let mut votes = Self {
            owner: matcher.id,
            size: 0,
            media_sec: Vec::new(),
            sub_sec: Vec::new(),
            units: Vec::new(),
            segment: Vec::new(),
            place: Vec::new(),
            first: Vec::new(),
            segment_count: 0,
            place_count: 0,
        };
        let mut segments: HashMap<i32, i32> = HashMap::new();
        let mut places: HashMap<i64, i32> = HashMap::new();
        for (i, h) in heard.iter().enumerate() {
            if h.key.encode_utf16().count() < 3 || stop_words().contains(h.key.as_str()) {
                continue;
            }
            let Some(occurrences) = matcher.index.get(&h.key) else {
                continue;
            };
            if occurrences.len() > MAX_OCCURRENCES {
                continue;
            }
            let next = heard.get(i + 1);
            let previous = if i > 0 { heard.get(i - 1) } else { None };
            let next_segment = segments.len() as i32;
            let segment_index = *segments.entry(h.segment).or_insert(next_segment);
            let place_key = (h.time_sec / LOCAL_WINDOW_SEC) as i64;
            let next_place = places.len() as i32;
            let place_index = *places.entry(place_key).or_insert(next_place);
            for &j in occurrences {
                let mut weight = WEIGHT_UNITS / occurrences.len() as i32;
                if let Some(next) = next
                    && next.segment == h.segment
                    && matcher.words.get(j + 1).is_some_and(|w| w.word == next.key)
                {
                    weight += WEIGHT_UNITS;
                }
                if let Some(previous) = previous
                    && previous.segment == h.segment
                    && j > 0
                    && matcher.words.get(j - 1).is_some_and(|w| w.word == previous.key)
                {
                    weight += WEIGHT_UNITS;
                }
                votes.media_sec.push(h.time_sec);
                votes.sub_sec.push(matcher.words[j].time_sec);
                votes.units.push(weight);
                votes.segment.push(segment_index);
                votes.place.push(place_index);
                votes.first.push(matcher.words[j].first_in_cue);
                votes.size += 1;
            }
        }
        votes.segment_count = segments.len();
        votes.place_count = places.len();
        votes
    }
}

struct Tally<'a> {
    votes: &'a Votes,
    cap_units: i32,
    per_segment: Vec<i32>,
    per_place: Vec<i32>,
    segments: usize,
    units: i64,
}
impl<'a> Tally<'a> {
    fn new(votes: &'a Votes, cap_units: i32) -> Self {
        Self {
            votes,
            cap_units,
            per_segment: vec![0; votes.segment_count],
            per_place: if cap_units == NO_CAP {
                Vec::new()
            } else {
                vec![0; votes.place_count]
            },
            segments: 0,
            units: 0,
        }
    }
    fn add(&mut self, a: i32) {
        let index = a as usize;
        let segment = self.votes.segment[index] as usize;
        if self.per_segment[segment] == 0 {
            self.segments += 1;
        }
        self.per_segment[segment] += 1;
        if self.cap_units == NO_CAP {
            self.units += i64::from(self.votes.units[index]);
            return;
        }
        let place = self.votes.place[index] as usize;
        let old = self.per_place[place];
        let new = old + self.votes.units[index];
        self.per_place[place] = new;
        self.units += i64::from(new.min(self.cap_units) - old.min(self.cap_units));
    }
    fn remove(&mut self, a: i32) {
        let index = a as usize;
        let segment = self.votes.segment[index] as usize;
        self.per_segment[segment] -= 1;
        if self.per_segment[segment] == 0 {
            self.segments -= 1;
        }
        if self.cap_units == NO_CAP {
            self.units -= i64::from(self.votes.units[index]);
            return;
        }
        let place = self.votes.place[index] as usize;
        let old = self.per_place[place];
        let new = old - self.votes.units[index];
        self.per_place[place] = new;
        self.units += i64::from(new.min(self.cap_units) - old.min(self.cap_units));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiosync::test_support::{KotlinRandom, asr_hear, asr_script};

    #[test]
    fn locks_within_a_few_lines() {
        let mut random = KotlinRandom::new(1);
        let cues = asr_script(&mut random, 60);
        let matcher = WordAnchorMatcher::new(&cues);
        let heard = asr_hear(&cues, 7.3, &mut random, 6);
        let fit = matcher.fit_default(&heard).expect("fit");
        assert!(fit.is_confident(), "fit {fit:?}");
        assert!((fit.shift_sec - 7.3).abs() < 0.3, "shift {}", fit.shift_sec);
    }
    #[test]
    fn tokenize_splits_only_ascii_whitespace() {
        assert_eq!(WordAnchorMatcher::tokenize("bon\u{a0}jour"), vec!["bonjour"]);
        assert_eq!(WordAnchorMatcher::tokenize("bon\u{b}jour"), vec!["bon", "jour"]);
        assert_eq!(
            WordAnchorMatcher::tokenize("a\tb\nc\u{c}d\re"),
            vec!["a", "b", "c", "d", "e"]
        );
    }

    #[test]
    fn unrelated_words_do_not_lock() {
        let mut random = KotlinRandom::new(2);
        let matcher = WordAnchorMatcher::new(&asr_script(&mut random, 60));
        let heard: Vec<HeardWord> = (0..80)
            .map(|it| HeardWord::new(30.0 + it as f64 * 2.5, format!("unrelated{}", it % 7), it / 3))
            .collect();
        if let Some(fit) = matcher.fit_default(&heard) {
            assert!(!fit.is_confident(), "fit {fit:?}");
        }
    }

    #[test]
    fn votes_built_once_give_the_same_fits_as_the_words() {
        let mut random = KotlinRandom::new(5);
        let cues = asr_script(&mut random, 400);
        let matcher = WordAnchorMatcher::new(&cues);
        let heard = asr_hear(&cues, -4.1, &mut random, 400);
        let votes = matcher.votes(&heard);
        let fit = matcher.fit_votes_default(&votes).expect("fit");
        assert!(
            fit.is_confident() && (fit.shift_sec + 4.1).abs() < 0.3,
            "fit {fit:?}"
        );
        assert_eq!(matcher.fit_default(&heard), Some(fit.clone()));
        assert_eq!(
            matcher.local_fits(&heard, fit.scale, LOCAL_WINDOW_SEC),
            matcher.local_fits_votes(&votes, fit.scale, LOCAL_WINDOW_SEC)
        );
        assert_eq!(
            matcher.fit_by_place(&heard, fit.scale),
            matcher.fit_by_place_votes(&votes, fit.scale)
        );
        let other = WordAnchorMatcher::new(&cues);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| other.fit_votes_default(&votes)))
                .is_err()
        );
    }
    #[test]
    fn frame_rate_is_found_from_words_heard_late_in_the_film() {
        let mut random = KotlinRandom::new(11);
        let cues: Vec<(i64, i64, String)> = (0..900)
            .map(|line| {
                let start = 20_000 + line * 5_000;
                (
                    start,
                    start + 3_000,
                    format!("word{line}a word{line}b word{line}c word{line}d"),
                )
            })
            .collect();
        let scale = 23.976 / 25.0;
        let mut heard = Vec::new();
        for (line, (start, end, text)) in cues.iter().enumerate() {
            if *start < 1_800_000 || *start > 2_400_000 {
                continue;
            }
            let words: Vec<&str> = text.split(' ').collect();
            for (k, word) in words.iter().enumerate() {
                if random.next_float() < 0.3 {
                    continue;
                }
                let sub_sec =
                    (*start as f64 + (*end - *start) as f64 * k as f64 / words.len() as f64) / 1_000.0;
                heard.push(HeardWord::new(
                    sub_sec * scale + random.next_double_range(-0.15, 0.15),
                    *word,
                    line as i32,
                ));
            }
        }
        let fit = WordAnchorMatcher::new(&cues).fit_default(&heard).expect("fit");
        assert!((fit.scale - scale).abs() < 1e-9, "fit {fit:?}");
        assert!(fit.is_confident(), "fit {fit:?}");
        assert!(fit.shift_sec.abs() < 0.3, "shift {}", fit.shift_sec);
    }
}
