use super::{Span, reference::Track, source::Input};
use std::collections::{BTreeMap, BTreeSet};

const INFO: u64 = 0x1549a966;
const TRACKS: u64 = 0x1654ae6b;
const CUES: u64 = 0x1c53bb6b;
const SEEK_HEAD: u64 = 0x114d9b74;
const CLUSTER: u64 = 0x1f43b675;
const CUES_ID: [u8; 4] = [0x1c, 0x53, 0xbb, 0x6b];
/// Upstream `INITIAL_PROBE_BYTES`, `TAIL_PROBE_BYTES` and `MAX_CUES_BYTES`.
const INITIAL_PROBE_BYTES: u64 = 512 * 1024;
const TAIL_PROBE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CUES_BYTES: u64 = 8 * 1024 * 1024;

fn uint(bytes: &[u8]) -> Option<u64> {
    (1..=8)
        .contains(&bytes.len())
        .then(|| bytes.iter().fold(0u64, |acc, byte| acc << 8 | u64::from(*byte)))
}

/// Port of `readUnsigned` / `readUnsignedInline` (`EmbeddedSubtitleTimelineLoader.kt:1433-1434,
/// 1767-1769`): an element value of zero length is 0, as the EBML spec defines for uints.
fn unsigned(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() { Some(0) } else { uint(bytes) }
}

fn header(bytes: &[u8]) -> Option<(u64, usize, u64)> {
    let width = bytes.first()?.leading_zeros() as usize + 1;
    if width > 4 {
        return None;
    }
    let id = uint(bytes.get(..width)?)?;
    let size_width = bytes.get(width)?.leading_zeros() as usize + 1;
    if size_width > 8 {
        return None;
    }
    let prefix = width + size_width;
    let mask = (1u64 << (7 * size_width)) - 1;
    let size = uint(bytes.get(width..prefix)?)? & mask;
    Some((id, prefix, if size == mask { u64::MAX } else { size }))
}

fn elements(mut bytes: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    std::iter::from_fn(move || {
        let (id, prefix, size) = header(bytes)?;
        let end = prefix.checked_add(usize::try_from(size).ok()?)?;
        let body = bytes.get(prefix..end)?;
        bytes = &bytes[end..];
        Some((id, body))
    })
}

fn field(bytes: &[u8], id: u64) -> Option<&[u8]> {
    elements(bytes).find(|entry| entry.0 == id).map(|entry| entry.1)
}

fn at(input: &mut Input<'_>, offset: u64) -> Option<(u64, u64, u64)> {
    let available = match input.length {
        Some(length) => length.checked_sub(offset)?.min(12) as usize,
        None => 12,
    };
    let bytes = input.read_up_to(offset, available)?;
    let (id, prefix, size) = header(&bytes)?;
    let start = offset + prefix as u64;
    let end = if size == u64::MAX && id == 0x18538067 {
        input.length.unwrap_or(u64::MAX)
    } else if size == u64::MAX {
        return None;
    } else {
        start.checked_add(size)?
    };
    if let Some(length) = input.length
        && end > length
    {
        return None;
    }
    Some((id, start, end))
}

/// Upstream `MAX_SEEK_HEAD_HOPS`, `LAST_MKV_CUE_ESTIMATED_DURATION_MS` and
/// `MAX_MKV_INTER_CUE_ESTIMATED_DURATION_MS`.
const MAX_SEEK_HEAD_HOPS: usize = 4;
const LAST_ESTIMATED_DURATION_MS: i64 = 2_000;
const MAX_INTER_CUE_ESTIMATED_DURATION_MS: i64 = 4_000;
const PGS: &[u8] = b"S_HDMV/PGS";

struct Subtitle {
    number: u64,
    name: Option<String>,
    language: Option<String>,
    codec: Vec<u8>,
    forced: bool,
    hearing_impaired: bool,
    describes_video: bool,
    commentary: bool,
}

fn text(bytes: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes)
        .ok()
        .map(|value| value.trim_end_matches('\0').trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn subtitles(tracks: &[u8]) -> Vec<Subtitle> {
    elements(tracks)
        .filter(|entry| entry.0 == 0xae)
        .filter_map(|(_, track)| {
            if unsigned(field(track, 0x83)?)? != 17 {
                return None;
            }
            let flag = |id| field(track, id).and_then(unsigned) == Some(1);
            Some(Subtitle {
                number: unsigned(field(track, 0xd7)?)?,
                name: field(track, 0x536e).and_then(text),
                language: field(track, 0x22b59d)
                    .and_then(text)
                    .or_else(|| field(track, 0x22b59c).and_then(text)),
                codec: field(track, 0x86).unwrap_or_default().to_vec(),
                forced: flag(0x55aa),
                hearing_impaired: flag(0x55ab),
                describes_video: flag(0x55ac) || flag(0x55ad),
                commentary: flag(0x55af),
            })
        })
        .collect()
}

/// Follows SeekHead chains breadth-first, at most `MAX_SEEK_HEAD_HOPS` heads per file.
fn seek_heads(
    input: &mut Input<'_>,
    base: u64,
    limit: u64,
    first: u64,
    positions: &mut BTreeMap<u64, u64>,
    visited: &mut Vec<u64>,
) {
    let mut queue = vec![first];
    while !queue.is_empty() && visited.len() < MAX_SEEK_HEAD_HOPS {
        let position = queue.remove(0);
        if visited.contains(&position) {
            continue;
        }
        visited.push(position);
        let Some((SEEK_HEAD, start, end)) = at(input, position) else {
            continue;
        };
        if end > limit || end - start > 2 * 1024 * 1024 {
            continue;
        }
        let Some(data) = input.read(start, (end - start) as usize) else {
            continue;
        };
        for (_, seek) in elements(&data).filter(|entry| entry.0 == 0x4dbb) {
            let (Some(target), Some(relative)) = (
                field(seek, 0x53ab).and_then(uint),
                field(seek, 0x53ac).and_then(unsigned),
            ) else {
                continue;
            };
            let Some(absolute) = base.checked_add(relative) else {
                continue;
            };
            if target == SEEK_HEAD {
                if !visited.contains(&absolute) {
                    queue.push(absolute);
                }
            } else if matches!(target, INFO | TRACKS | CUES) {
                positions.entry(target).or_insert(absolute);
            }
        }
    }
}

/// `findAndParseCuesNearFileEnd`: without a SeekHead entry for Cues, probes the last 4 MiB for
/// a top-level `Cues` element (common when the index sits after the clusters).
fn cues_near_end(
    input: &mut Input<'_>,
    subtitles: &[Subtitle],
    scale: u64,
) -> Option<BTreeMap<u64, Timeline>> {
    let length = input.length?;
    if length <= INITIAL_PROBE_BYTES {
        return None;
    }
    let start = INITIAL_PROBE_BYTES.max(length.saturating_sub(TAIL_PROBE_BYTES));
    let tail_length = (length - start).min(TAIL_PROBE_BYTES) as usize;
    let tail = input.read(start, tail_length)?;
    let mut candidates: Vec<usize> = tail
        .windows(CUES_ID.len())
        .enumerate()
        .filter_map(|(index, window)| {
            if window != CUES_ID {
                return None;
            }
            let (_, _, size) = header(&tail[index..])?;
            (size != u64::MAX).then_some(index)
        })
        .collect();
    candidates.reverse();
    for relative in candidates {
        let (_, prefix, size) = header(&tail[relative..])?;
        if size > MAX_CUES_BYTES {
            continue;
        }
        let data_len = size as usize;
        let data_start = start + relative as u64 + prefix as u64;
        let header_end = relative + prefix;
        let available = tail.len() - header_end;
        let bytes = if data_len <= available {
            tail[header_end..header_end + data_len].to_vec()
        } else {
            match input.read(data_start, data_len) {
                Some(bytes) => bytes,
                None => continue,
            }
        };
        if let Some(parsed) = timeline(&bytes, subtitles, scale)
            && parsed.values().any(|(cues, _)| cues.len() >= 8)
        {
            return Some(parsed);
        }
    }
    None
}

pub(super) fn reference(input: &mut Input<'_>) -> Option<Vec<Track>> {
    let (_, _, ebml_end) = at(input, 0)?;
    let (id, base, limit) = at(input, ebml_end)?;
    if id != 0x18538067 {
        return None;
    }
    let mut offset = base;
    let mut positions = BTreeMap::new();
    let mut visited = Vec::new();
    for _ in 0..64 {
        if offset >= limit {
            break;
        }
        // `findInitialTopLevelPositions`: a malformed or unknown-size element (a streaming
        // Cluster) ends the scan instead of failing the whole index; Clusters stop it too.
        let Some((kind, _, end)) = at(input, offset) else {
            break;
        };
        if end > limit || end <= offset {
            break;
        }
        if kind == CLUSTER {
            break;
        }
        if kind == SEEK_HEAD {
            seek_heads(input, base, limit, offset, &mut positions, &mut visited);
        } else if matches!(kind, INFO | TRACKS | CUES) {
            positions.entry(kind).or_insert(offset);
        }
        if positions.len() == 3 {
            break;
        }
        offset = end;
    }
    let mut load = |kind, maximum| {
        let (actual, start, end) = at(input, *positions.get(&kind)?)?;
        if actual != kind || end > limit || end - start > maximum {
            return None;
        }
        input.read(start, (end - start) as usize)
    };
    let scale = load(INFO, 512 * 1024)
        .and_then(|info| field(&info, 0x2ad7b1).and_then(unsigned))
        .filter(|scale| *scale > 0)
        .unwrap_or(1_000_000);
    let subtitles = subtitles(&load(TRACKS, 4 * 1024 * 1024)?);
    if subtitles.is_empty() {
        // `matroska-no-subtitle-tracks`: nothing embedded to reference (`NoReference`).
        return Some(Vec::new());
    }
    let mut timelines = load(CUES, MAX_CUES_BYTES)
        .and_then(|cues| timeline(&cues, &subtitles, scale))
        .or_else(|| cues_near_end(input, &subtitles, scale))?;
    // `matroska-cues-no-subtitle-entries`: when no subtitle track has any cue entry the file has
    // nothing embedded to reference, so this is an empty reference (`NoReference`), not a failure.
    if subtitles.iter().all(|subtitle| {
        timelines
            .get(&subtitle.number)
            .is_none_or(|(cues, _)| cues.is_empty())
    }) {
        return Some(Vec::new());
    }
    let tracks: Vec<Track> = subtitles
        .into_iter()
        .filter_map(|subtitle| {
            let (cues, estimated) = timelines.remove(&subtitle.number)?;
            let cues = if is_ass(&subtitle.codec) {
                ass_dialogue(cues, &estimated)
            } else {
                cues
            };
            if cues.len() < 8 || cues.last()?.0 - cues.first()?.0 < 30_000 {
                return None;
            }
            let language = subtitle.language.clone().unwrap_or_else(|| "Subtitle".into());
            let suffix = if subtitle.commentary {
                " [Commentary]"
            } else if subtitle.forced {
                " [Forced]"
            } else if subtitle.hearing_impaired {
                " [SDH]"
            } else {
                " [Full]"
            };
            let mut role_flags = 0u32;
            if subtitle.commentary {
                role_flags |= 8;
            }
            if subtitle.hearing_impaired {
                role_flags |= 1024;
            }
            if subtitle.describes_video {
                role_flags |= 512;
            }
            Some(Track {
                key: format!("mkv-cues:{}", subtitle.number),
                label: subtitle.name.clone().unwrap_or(language + suffix),
                forced: subtitle.forced,
                commentary: subtitle.commentary,
                hearing_impaired: subtitle.hearing_impaired,
                describes_video: subtitle.describes_video,
                role_flags,
                sampled: false,
                cues,
                estimated,
            })
        })
        .collect();
    // Cues that exist for a subtitle track but never meet the 8-cue / 30 s thresholds leave no
    // reference track, so `loadMatroskaCueIndex` returns `null` here (`NO_USABLE_REFERENCE`).
    (!tracks.is_empty()).then_some(tracks)
}

type Timeline = (Vec<Span>, BTreeSet<i64>);

const PGS_SILENCE_BOUNDARY_MS: i64 = 10_000;
const PGS_MIN_DISPLAY_DURATION_MS: i64 = 150;
const PGS_MAX_DISPLAY_DURATION_MS: i64 = 10_000;
const PGS_MIN_EXPLICIT_DIALOGUE_DURATION_MS: i64 = 400;
const ASS_CODECS: [&[u8]; 4] = [b"S_TEXT/ASS", b"S_TEXT/SSA", b"S_ASS", b"S_SSA"];

fn is_ass(codec: &[u8]) -> bool {
    ASS_CODECS.iter().any(|ass| codec.eq_ignore_ascii_case(ass))
}

/// Port of `parseSubtitleCueTimelines`: (start, explicit duration or 0) per subtitle track.
fn timeline(bytes: &[u8], subtitles: &[Subtitle], scale: u64) -> Option<BTreeMap<u64, Timeline>> {
    let millis = |ticks: u64| i64::try_from(u128::from(ticks) * u128::from(scale) / 1_000_000).ok();
    let mut raw: BTreeMap<u64, Vec<(i64, i64)>> = subtitles
        .iter()
        .map(|subtitle| (subtitle.number, Vec::new()))
        .collect();
    let mut total = 0usize;
    for (_, point) in elements(bytes).filter(|entry| entry.0 == 0xbb) {
        let Some(start) = field(point, 0xb3).and_then(unsigned).and_then(millis) else {
            continue;
        };
        for (_, position) in elements(point).filter(|entry| entry.0 == 0xb7) {
            let Some(entries) = field(position, 0xf7)
                .and_then(unsigned)
                .and_then(|track| raw.get_mut(&track))
            else {
                continue;
            };
            let duration = field(position, 0xb2)
                .and_then(unsigned)
                .filter(|ticks| *ticks > 0)
                .and_then(millis)
                .filter(|millis| *millis > 0)
                .unwrap_or(0);
            total += 1;
            if total > 1_000_000 {
                return None;
            }
            entries.push((start, duration));
        }
    }
    let mut peers: Vec<usize> = subtitles
        .iter()
        .filter(|it| !it.codec.eq_ignore_ascii_case(PGS) && !it.forced && !it.commentary)
        .filter_map(|it| raw.get(&it.number).map(Vec::len).filter(|count| *count >= 8))
        .collect();
    peers.sort_unstable();
    let peer = peers.get(peers.len() / 2).copied();
    Some(
        raw.into_iter()
            .map(|(number, mut entries)| {
                entries.sort_by_key(|entry| entry.0);
                entries.dedup_by_key(|entry| entry.0);
                let subtitle = subtitles.iter().find(|it| it.number == number);
                let built = match subtitle {
                    Some(it) if it.codec.eq_ignore_ascii_case(PGS) => {
                        pgs_timeline(&entries, if it.forced { None } else { peer })
                    }
                    _ => default_timeline(&entries),
                };
                (number, built)
            })
            .collect(),
    )
}

/// Port of `buildDefaultIndexedTimelinePrimitive`.
fn default_timeline(entries: &[(i64, i64)]) -> Timeline {
    let mut estimated = BTreeSet::new();
    let cues = entries
        .iter()
        .enumerate()
        .map(|(index, &(start, explicit))| {
            let duration = if explicit > 0 {
                explicit
            } else {
                estimated.insert(start);
                match entries.get(index + 1) {
                    Some(&(next, _)) if next > start => {
                        (next - start).clamp(1, MAX_INTER_CUE_ESTIMATED_DURATION_MS)
                    }
                    _ => LAST_ESTIMATED_DURATION_MS,
                }
            };
            (start, start + duration)
        })
        .collect();
    (cues, estimated)
}

/// Port of `buildPgsIndexedTimelinePrimitive`: pairs display and clear display sets per run of
/// starts separated by more than 10 s of silence.
fn pgs_timeline(entries: &[(i64, i64)], peer: Option<usize>) -> Timeline {
    let count = entries.len();
    if count < 2 {
        return Timeline::default();
    }
    let plausible = entries
        .iter()
        .filter(|entry| entry.1 >= PGS_MIN_EXPLICIT_DIALOGUE_DURATION_MS)
        .count();
    let explicit = plausible * 4 >= count * 3;
    let pair = match peer {
        Some(peer) if !explicit => (count / 2).abs_diff(peer) * 3 <= count.abs_diff(peer) * 2,
        _ => !explicit,
    };
    if !pair {
        return default_timeline(entries);
    }
    let mut cues = Vec::with_capacity(count / 2 + 16);
    let mut estimated = BTreeSet::new();
    let mut run_start = 0;
    while run_start < count {
        let mut run_end = run_start;
        while run_end + 1 < count && entries[run_end + 1].0 - entries[run_end].0 <= PGS_SILENCE_BOUNDARY_MS {
            run_end += 1;
        }
        pgs_run(&entries[run_start..=run_end], &mut cues, &mut estimated);
        run_start = run_end + 1;
    }
    (cues, estimated)
}

fn pgs_penalty(duration: i64) -> f64 {
    if duration < 150 {
        2.5
    } else if duration < 350 {
        0.5
    } else if duration <= 6_500 {
        0.0
    } else if duration <= 8_500 {
        0.35
    } else {
        1.0
    }
}

/// Port of `emitPgsRunCues`.
fn pgs_run(run: &[(i64, i64)], cues: &mut Vec<Span>, estimated: &mut BTreeSet<i64>) {
    let len = run.len();
    let display = PGS_MIN_DISPLAY_DURATION_MS..=PGS_MAX_DISPLAY_DURATION_MS;
    if len == 1 {
        let (start, explicit) = run[0];
        let duration = if explicit >= PGS_MIN_EXPLICIT_DIALOGUE_DURATION_MS {
            explicit
        } else {
            estimated.insert(start);
            LAST_ESTIMATED_DURATION_MS
        };
        cues.push((start, start + duration));
        return;
    }
    if len.is_multiple_of(2)
        && run
            .chunks(2)
            .all(|pair| display.contains(&(pair[1].0 - pair[0].0)))
    {
        for pair in run.chunks(2) {
            let ((start, explicit), clear) = (pair[0], pair[1].0);
            let end = if explicit >= PGS_MIN_EXPLICIT_DIALOGUE_DURATION_MS {
                start.saturating_add(explicit).min(clear)
            } else {
                clear
            };
            if end > start {
                cues.push((start, end));
            }
        }
        return;
    }
    let mut cost_off = vec![f64::INFINITY; len];
    let mut cost_on = vec![f64::INFINITY; len];
    let mut off_from_on = vec![usize::MAX; len];
    let mut on_replace = vec![false; len];
    cost_on[0] = 0.0;
    for k in 1..len {
        let dt = run[k].0 - run[k - 1].0;
        let penalty = pgs_penalty(dt);
        if cost_on[k - 1].is_finite() && dt <= PGS_MAX_DISPLAY_DURATION_MS {
            let cost = cost_on[k - 1] + penalty;
            if cost < cost_off[k] {
                cost_off[k] = cost;
                off_from_on[k] = k - 1;
            }
        }
        if k >= 2 && cost_on[k - 2].is_finite() {
            let update = run[k - 1].0 - run[k - 2].0;
            let total = run[k].0 - run[k - 2].0;
            if update < 300 && display.contains(&total) {
                let cost = cost_on[k - 2] + 0.6 + pgs_penalty(total);
                if cost < cost_off[k] {
                    cost_off[k] = cost;
                    off_from_on[k] = k - 2;
                }
            }
        }
        if k < len - 1 {
            if cost_off[k - 1].is_finite() {
                let cost = cost_off[k - 1] + if dt < 40 { 0.4 } else { 0.0 };
                if cost < cost_on[k] {
                    cost_on[k] = cost;
                    on_replace[k] = false;
                }
            }
            if cost_on[k - 1].is_finite() && dt <= PGS_MAX_DISPLAY_DURATION_MS {
                let cost = cost_on[k - 1] + 1.15 + penalty;
                if cost < cost_on[k] {
                    cost_on[k] = cost;
                    on_replace[k] = true;
                }
            }
        }
    }
    if !cost_off[len - 1].is_finite() {
        for k in 0..len - 1 {
            let start = run[k].0;
            let end = run[k + 1].0.min(start + MAX_INTER_CUE_ESTIMATED_DURATION_MS);
            if end > start {
                cues.push((start, end));
            }
        }
        return;
    }
    let mut out = Vec::with_capacity(len / 2 + 2);
    let mut k = len - 1;
    let mut off = true;
    while k > 0 {
        if off {
            let shown = off_from_on[k];
            if shown == usize::MAX {
                break;
            }
            if run[k].0 > run[shown].0 {
                out.push((run[shown].0, run[k].0));
            }
            k = shown;
            off = false;
        } else if on_replace[k] {
            if run[k].0 > run[k - 1].0 {
                out.push((run[k - 1].0, run[k].0));
            }
            k -= 1;
        } else {
            k -= 1;
            off = true;
        }
    }
    out.reverse();
    cues.extend(out);
}

/// Port of `AutoSyncAssDialogueFilter.indexedDialogueCues`: drops karaoke bursts and events
/// held too short or too long, falling back to every cue when fewer than 20 remain.
fn ass_dialogue(cues: Vec<Span>, estimated: &BTreeSet<i64>) -> Vec<Span> {
    const MIN_DIALOGUE_EVENTS: usize = 20;
    if cues.len() < MIN_DIALOGUE_EVENTS {
        return cues;
    }
    let count = cues.len();
    let (mut left, mut right) = (0, 0);
    let mut dialogue = Vec::with_capacity(count);
    for index in 0..count {
        let (center, end) = cues[index];
        while left < index && center - cues[left].0 > 1_000 {
            left += 1;
        }
        while right + 1 < count && cues[right + 1].0 - center <= 1_000 {
            right += 1;
        }
        if !estimated.contains(&center) && !(300..=12_000).contains(&(end - center)) {
            continue;
        }
        if right - left + 1 < 5 {
            dialogue.push(cues[index]);
        }
    }
    if dialogue.len() < MIN_DIALOGUE_EVENTS {
        cues
    } else {
        dialogue
    }
}

#[cfg(test)]
mod tests;
