//! The MP4 half of `EmbeddedSubtitleTimelineLoader.kt` at `3bc13a527`
//! (`loadMp4SampleTableIndex`, `findMp4Moov`, `buildMp4ReferenceTrack`): the `moov` box is found
//! by jumping over top-level boxes, its text tracks are read by [`super::mp4_tables`] and each
//! indexable track becomes a reference timeline.

use super::mp4_tables::{self, Mp4SubtitleCodec, Mp4SubtitleSampleTable};
use super::reference::Track;
use super::source::Input;

const MAX_MP4_MOOV_BYTES: u64 = 24 * 1024 * 1024;
const MAX_MP4_TOP_LEVEL_BOXES: usize = 64;
const MP4_BOX_HEADER_BYTES: u64 = 16;
const DEFAULT_CUE_DURATION_MS: i64 = 5_000;
const MIN_INDEXED_CUES: usize = 8;
const MIN_INDEXED_SPAN_MS: i64 = 30_000;

/// `isPlausibleMp4TopLevelType`.
fn is_plausible_top_level_type(kind: &[u8]) -> bool {
    matches!(
        kind,
        b"ftyp"
            | b"moov"
            | b"mdat"
            | b"free"
            | b"skip"
            | b"wide"
            | b"pnot"
            | b"uuid"
            | b"pdin"
            | b"moof"
            | b"sidx"
            | b"styp"
    )
}

/// `readMp4BoxHeader`: `(type, size, header size)`; a size of 0 extends to the end of the file
/// and a 64-bit size with its top bit set is rejected.
fn box_header(bytes: &[u8], extends_to_end: u64) -> Option<([u8; 4], u64, u64)> {
    let size32 = u64::from(u32::from_be_bytes(bytes.get(0..4)?.try_into().ok()?));
    let kind: [u8; 4] = bytes.get(4..8)?.try_into().ok()?;
    let (size, header_size) = match size32 {
        0 => (extends_to_end, 8),
        1 => {
            let large = u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?);
            if large & (1 << 63) != 0 {
                return None;
            }
            (large, 16)
        }
        _ => (size32, 8),
    };
    (size >= header_size).then_some((kind, size, header_size))
}

/// `findMp4Moov`: jumps over top-level boxes by their declared size (a huge `mdat` costs only its
/// header); the first box must look like MP4. Returns the `moov` position and size.
fn find_moov(file: &mut Input<'_>) -> Option<(u64, u64)> {
    let length = file.length;
    let mut position = 0u64;
    for index in 0..MAX_MP4_TOP_LEVEL_BOXES {
        if let Some(length) = length
            && position >= length
        {
            return None;
        }
        let available = match length {
            Some(length) => (length - position).min(MP4_BOX_HEADER_BYTES) as usize,
            None => MP4_BOX_HEADER_BYTES as usize,
        };
        if available < 8 {
            return None;
        }
        let header = file.read_up_to(position, available)?;
        if header.len() < 8 {
            return None;
        }
        // `readMp4BoxHeader(extendsToEndSize = totalLength - position ?: Long.MAX_VALUE)`.
        let extends_to_end = length.map_or(u64::MAX, |length| length - position);
        let (kind, size, _) = box_header(&header, extends_to_end)?;
        if index == 0 && !is_plausible_top_level_type(&kind) {
            return None;
        }
        if &kind == b"moov" {
            return Some((position, size));
        }
        position = position.checked_add(size)?;
    }
    None
}

/// `isEmptyMp4SubtitleSample`: gap samples stay as timing boundaries, not dialogue cues.
fn is_empty_sample(codec: Mp4SubtitleCodec, size: i32) -> bool {
    match codec {
        Mp4SubtitleCodec::Tx3g => size <= 2,
        Mp4SubtitleCodec::Wvtt => size <= 8,
    }
}

/// `buildMp4ReferenceTrack`: one cue per non-empty sample, ending at the next sample (or after
/// 5 s when the next one does not come later); at least 8 cues over 30 s.
fn reference_track(table: &Mp4SubtitleSampleTable) -> Option<Track> {
    let count = table.timestamps_us.len();
    let mut cues: Vec<(i64, i64)> = Vec::with_capacity(count);
    for index in 0..count {
        if is_empty_sample(table.codec, table.sizes[index]) {
            continue;
        }
        let start_us = table.timestamps_us[index];
        if start_us < 0 {
            continue;
        }
        let next_us = table
            .timestamps_us
            .get(index + 1)
            .copied()
            .unwrap_or(table.duration_us);
        let end_us = if next_us <= start_us {
            start_us + DEFAULT_CUE_DURATION_MS * 1_000
        } else {
            next_us
        };
        let start_ms = start_us / 1_000;
        cues.push((start_ms, (start_ms + 1).max(end_us / 1_000)));
    }
    // `sortedBy { start }.distinctBy { start }`: the first cue of each start stays.
    cues.sort_by_key(|cue| cue.0);
    cues.dedup_by_key(|cue| cue.0);
    if cues.len() < MIN_INDEXED_CUES || cues.last()?.0 - cues.first()?.0 < MIN_INDEXED_SPAN_MS {
        return None;
    }
    let language = table
        .language
        .clone()
        .filter(|language| !language.trim().is_empty());
    // MP4 sample entries carry no label or selection/role flags.
    Some(Track {
        key: format!("mp4-samples:{}", table.track_id),
        label: format!("{} [Full]", language.as_deref().unwrap_or("Subtitle")),
        cues,
        ..Track::default()
    })
}

/// `loadMp4SampleTableIndex`: `Some(vec![])` for a file without text tracks (nothing to
/// reference), `None` when the index cannot be read or no track is usable.
pub(super) fn reference(file: &mut Input<'_>) -> Option<Vec<Track>> {
    let (position, size) = find_moov(file)?;
    if size == 0 || size > MAX_MP4_MOOV_BYTES {
        return None;
    }
    if let Some(length) = file.length
        && position.checked_add(size)? > length
    {
        return None;
    }
    let moov = file.read(position, size as usize)?;
    let index = mp4_tables::parse(&moov)?;
    if !index.has_text_tracks {
        return Some(Vec::new());
    }
    let tracks: Vec<Track> = index.tables.iter().filter_map(reference_track).collect();
    Some(tracks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(
        codec: Mp4SubtitleCodec,
        timestamps_ms: &[i64],
        sizes: &[i32],
        duration_ms: i64,
    ) -> Mp4SubtitleSampleTable {
        Mp4SubtitleSampleTable {
            track_id: 7,
            codec,
            language: Some("eng".into()),
            timestamps_us: timestamps_ms.iter().map(|ms| ms * 1_000).collect(),
            sizes: sizes.to_vec(),
            duration_us: duration_ms * 1_000,
        }
    }

    #[test]
    fn reference_track_skips_gap_samples_and_needs_eight_cues_over_thirty_seconds() {
        let starts: Vec<i64> = (0..18).map(|i| i * 4_000).collect();
        let sizes: Vec<i32> = (0..18).map(|i| if i % 2 == 1 { 2 } else { 20 }).collect();
        let track = reference_track(&table(Mp4SubtitleCodec::Tx3g, &starts, &sizes, 72_000)).unwrap();
        assert_eq!(track.key, "mp4-samples:7");
        assert_eq!(track.label, "eng [Full]");
        assert_eq!(track.cues.len(), 9);
        assert_eq!(track.cues[0], (0, 4_000));
        let short = reference_track(&table(Mp4SubtitleCodec::Tx3g, &starts[..6], &sizes[..6], 24_000));
        assert_eq!(short, None);
    }

    #[test]
    fn wvtt_gap_samples_are_eight_bytes_and_late_samples_get_five_seconds() {
        let starts: Vec<i64> = (0..10).map(|i| i * 5_000).collect();
        let mut sizes = vec![30; 10];
        sizes[1] = 8;
        let track = reference_track(&table(Mp4SubtitleCodec::Wvtt, &starts, &sizes, 0)).unwrap();
        assert_eq!(track.cues.len(), 9);
        assert_eq!(*track.cues.last().unwrap(), (45_000, 50_000));
    }

    #[test]
    fn box_headers_and_first_box_types() {
        let mut header = vec![0, 0, 0, 0];
        header.extend_from_slice(b"mdat");
        assert_eq!(box_header(&header, 500), Some((*b"mdat", 500, 8)));
        let mut large = vec![0, 0, 0, 1];
        large.extend_from_slice(b"mdat");
        large.extend_from_slice(&40u64.to_be_bytes());
        assert_eq!(box_header(&large, 0), Some((*b"mdat", 40, 16)));
        large[8] = 0x80;
        assert_eq!(box_header(&large, 0), None);
        assert!(is_plausible_top_level_type(b"ftyp"));
        assert!(!is_plausible_top_level_type(b"EBML"));
    }
}
