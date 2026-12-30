//! Port of `Mp4SubtitleSampleTables.kt` at `3bc13a527`: the subtitle sample tables of an MP4
//! `moov` box, following Media3's `BoxParser` (1.8.0) for text tracks (sample timing, `ctts`
//! offsets, sync samples, truncated chunk data, edit lists and the same rounding).

const HEADER_SIZE: usize = 8;
const FULL_HEADER_SIZE: usize = 12;
const INDEX_UNSET: i64 = -1;
const MICROS_PER_SECOND: i64 = 1_000_000;

const fn tag(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

const TYPE_MOOV: u32 = tag(b"moov");
const TYPE_MVHD: u32 = tag(b"mvhd");
const TYPE_MVEX: u32 = tag(b"mvex");
const TYPE_TRAK: u32 = tag(b"trak");
const TYPE_TKHD: u32 = tag(b"tkhd");
const TYPE_EDTS: u32 = tag(b"edts");
const TYPE_ELST: u32 = tag(b"elst");
const TYPE_MDIA: u32 = tag(b"mdia");
const TYPE_MDHD: u32 = tag(b"mdhd");
const TYPE_HDLR: u32 = tag(b"hdlr");
const TYPE_MINF: u32 = tag(b"minf");
const TYPE_STBL: u32 = tag(b"stbl");
const TYPE_STSD: u32 = tag(b"stsd");
const TYPE_STTS: u32 = tag(b"stts");
const TYPE_CTTS: u32 = tag(b"ctts");
const TYPE_STSS: u32 = tag(b"stss");
const TYPE_STSC: u32 = tag(b"stsc");
const TYPE_STSZ: u32 = tag(b"stsz");
const TYPE_STZ2: u32 = tag(b"stz2");
const TYPE_STCO: u32 = tag(b"stco");
const TYPE_CO64: u32 = tag(b"co64");

// Text sample entries Media3 recognises; only tx3g and wvtt can be indexed.
const TYPE_TTML: u32 = tag(b"TTML");
const TYPE_TX3G: u32 = tag(b"tx3g");
const TYPE_WVTT: u32 = tag(b"wvtt");
const TYPE_STPP: u32 = tag(b"stpp");
const TYPE_C608: u32 = tag(b"c608");
const TYPE_MP4S: u32 = tag(b"mp4s");

// Handler types of text tracks.
const TEXT_HANDLERS: [u32; 5] = [
    tag(b"text"),
    tag(b"sbtl"),
    tag(b"subt"),
    tag(b"clcp"),
    tag(b"subp"),
];

/// `Mp4SubtitleCodec`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mp4SubtitleCodec {
    /// 3GPP timed text; an empty cue sample is 2 bytes.
    Tx3g,
    /// WebVTT in MP4; an empty cue sample is an 8-byte `vtte` box.
    Wvtt,
}

/// `Mp4SubtitleSampleTable`: sample timing of one track after its edit list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mp4SubtitleSampleTable {
    pub track_id: i32,
    pub codec: Mp4SubtitleCodec,
    pub language: Option<String>,
    pub timestamps_us: Vec<i64>,
    pub sizes: Vec<i32>,
    pub duration_us: i64,
}

/// `Mp4SubtitleIndex`: `has_text_tracks` is true even when none of them can be indexed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mp4SubtitleIndex {
    pub has_text_tracks: bool,
    pub tables: Vec<Mp4SubtitleSampleTable>,
}

type ParseResult<T> = Result<T, ()>;

#[derive(Clone, Copy)]
struct BoxRange {
    kind: u32,
    start: usize,
    end: usize,
    header_size: usize,
}

impl BoxRange {
    fn data_start(self) -> usize {
        self.start + self.header_size
    }
}

/// `parse`: `None` when the box or one of its text tracks is malformed, or the file is
/// fragmented (`mvex`).
pub(super) fn parse(moov: &[u8]) -> Option<Mp4SubtitleIndex> {
    parse_or_fail(moov).ok()
}

fn parse_or_fail(bytes: &[u8]) -> ParseResult<Mp4SubtitleIndex> {
    let root = read_box_at(bytes, 0, bytes.len()).ok_or(())?;
    if root.kind != TYPE_MOOV || root.end != bytes.len() {
        return Err(());
    }
    let children = children(bytes, root)?;
    if children.iter().any(|child| child.kind == TYPE_MVEX) {
        return Err(());
    }
    let mvhd = children.iter().copied().find(|child| child.kind == TYPE_MVHD);
    let mut tables = Vec::new();
    let mut has_text_tracks = false;
    for trak in children.iter().copied().filter(|child| child.kind == TYPE_TRAK) {
        // Tracks whose handler cannot be read are not text tracks.
        let Some(mdia) = text_track_mdia(bytes, trak) else {
            continue;
        };
        has_text_tracks = true;
        let mvhd = mvhd.ok_or(())?;
        if let Some(table) = parse_text_track(bytes, trak, mdia, mvhd)? {
            tables.push(table);
        }
    }
    Ok(Mp4SubtitleIndex {
        has_text_tracks,
        tables,
    })
}

fn text_track_mdia(bytes: &[u8], trak: BoxRange) -> Option<BoxRange> {
    let mdia = child(bytes, trak, TYPE_MDIA).ok()??;
    let hdlr = child(bytes, mdia, TYPE_HDLR).ok()??;
    let mut reader = Reader::new(bytes, hdlr);
    reader.position = FULL_HEADER_SIZE + 4;
    let handler = reader.read_int().ok()? as u32;
    TEXT_HANDLERS.contains(&handler).then_some(mdia)
}

struct Mdhd {
    timescale: i64,
    language: Option<String>,
}

struct EditList {
    durations: Vec<i64>,
    media_times: Vec<i64>,
}

fn parse_text_track(
    bytes: &[u8],
    trak: BoxRange,
    mdia: BoxRange,
    mvhd: BoxRange,
) -> ParseResult<Option<Mp4SubtitleSampleTable>> {
    let track_id = parse_tkhd_track_id(&mut Reader::new(bytes, child(bytes, trak, TYPE_TKHD)?.ok_or(())?))?;
    let movie_timescale = parse_mvhd_timescale(&mut Reader::new(bytes, mvhd))?;
    let minf = child(bytes, mdia, TYPE_MINF)?.ok_or(())?;
    let stbl = child(bytes, minf, TYPE_STBL)?.ok_or(())?;
    let mdhd = parse_mdhd(&mut Reader::new(bytes, child(bytes, mdia, TYPE_MDHD)?.ok_or(())?))?;
    let stsd = child(bytes, stbl, TYPE_STSD)?.ok_or(())?;
    let codec = parse_stsd_codec(&mut Reader::new(bytes, stsd))?;
    let edits = match child(bytes, trak, TYPE_EDTS)? {
        Some(edts) => match child(bytes, edts, TYPE_ELST)? {
            Some(elst) => Some(parse_elst(&mut Reader::new(bytes, elst))?),
            None => None,
        },
        None => None,
    };
    // Media3 keeps the last recognised text entry; only tx3g and wvtt are indexed.
    let Some(codec) = codec else {
        return Ok(None);
    };
    parse_stbl(bytes, stbl, track_id, codec, mdhd, movie_timescale, edits).map(Some)
}

fn full_box_version(value: i32) -> i32 {
    ((value as u32) >> 24) as i32 & 0xFF
}

fn parse_tkhd_track_id(tkhd: &mut Reader<'_>) -> ParseResult<i32> {
    tkhd.position = HEADER_SIZE;
    let version = full_box_version(tkhd.read_int()?);
    tkhd.skip(if version == 0 { 8 } else { 16 })?;
    tkhd.read_int()
}

fn parse_mvhd_timescale(mvhd: &mut Reader<'_>) -> ParseResult<i64> {
    mvhd.position = HEADER_SIZE;
    let version = full_box_version(mvhd.read_int()?);
    mvhd.skip(if version == 0 { 8 } else { 16 })?;
    mvhd.read_unsigned_int()
}

fn parse_mdhd(mdhd: &mut Reader<'_>) -> ParseResult<Mdhd> {
    mdhd.position = HEADER_SIZE;
    let version = full_box_version(mdhd.read_int()?);
    mdhd.skip(if version == 0 { 8 } else { 16 })?;
    let timescale = mdhd.read_unsigned_int()?;
    mdhd.skip(if version == 0 { 4 } else { 8 })?;
    let code = mdhd.read_unsigned_short()?;
    let chars = [
        (((code >> 10) & 0x1F) + 0x60) as u8 as char,
        (((code >> 5) & 0x1F) + 0x60) as u8 as char,
        ((code & 0x1F) + 0x60) as u8 as char,
    ];
    let language = chars
        .iter()
        .all(char::is_ascii_lowercase)
        .then(|| chars.iter().collect());
    Ok(Mdhd { timescale, language })
}

/// The codec of the last text sample entry, `None` when it cannot be indexed.
fn parse_stsd_codec(stsd: &mut Reader<'_>) -> ParseResult<Option<Mp4SubtitleCodec>> {
    stsd.position = FULL_HEADER_SIZE;
    let entry_count = stsd.read_int()?;
    let mut last_text_type = 0;
    for _ in 0..entry_count.max(0) {
        let entry_start = stsd.position;
        let entry_size = stsd.read_int()?;
        if entry_size <= 0 {
            return Err(());
        }
        let entry_type = stsd.read_int()? as u32;
        if [TYPE_TTML, TYPE_TX3G, TYPE_WVTT, TYPE_STPP, TYPE_C608, TYPE_MP4S].contains(&entry_type) {
            last_text_type = entry_type;
        }
        stsd.position = entry_start + entry_size as usize;
    }
    Ok(match last_text_type {
        TYPE_TX3G => Some(Mp4SubtitleCodec::Tx3g),
        TYPE_WVTT => Some(Mp4SubtitleCodec::Wvtt),
        _ => None,
    })
}

fn parse_elst(elst: &mut Reader<'_>) -> ParseResult<EditList> {
    elst.position = HEADER_SIZE;
    let version = full_box_version(elst.read_int()?);
    let entry_count = elst.read_unsigned_int_to_int()? as usize;
    let mut durations = Vec::with_capacity(entry_count.min(4096));
    let mut media_times = Vec::with_capacity(entry_count.min(4096));
    for _ in 0..entry_count {
        durations.push(if version == 1 {
            elst.read_unsigned_long_to_long()?
        } else {
            elst.read_unsigned_int()?
        });
        media_times.push(if version == 1 {
            elst.read_long()?
        } else {
            i64::from(elst.read_int()?)
        });
        // Media3 does not handle dwell edits and rejects the whole file.
        if elst.read_short()? != 1 {
            return Err(());
        }
        elst.skip(2)?;
    }
    Ok(EditList {
        durations,
        media_times,
    })
}

enum SampleSizes<'a> {
    Stsz {
        data: Reader<'a>,
        fixed: i32,
        count: i32,
    },
    Stz2 {
        data: Reader<'a>,
        field_size: i32,
        count: i32,
        index: i32,
        current: i32,
    },
}

impl SampleSizes<'_> {
    fn count(&self) -> i32 {
        match self {
            Self::Stsz { count, .. } | Self::Stz2 { count, .. } => *count,
        }
    }

    fn next(&mut self) -> ParseResult<i32> {
        match self {
            Self::Stsz { data, fixed, .. } => {
                if *fixed == 0 {
                    data.read_unsigned_int_to_int()
                } else {
                    Ok(*fixed)
                }
            }
            Self::Stz2 {
                data,
                field_size,
                index,
                current,
                ..
            } => match *field_size {
                8 => data.read_unsigned_byte(),
                16 => data.read_unsigned_short(),
                _ => {
                    let even = *index % 2 == 0;
                    *index += 1;
                    if even {
                        *current = data.read_unsigned_byte()?;
                        Ok((*current & 0xF0) >> 4)
                    } else {
                        Ok(*current & 0x0F)
                    }
                }
            },
        }
    }
}

struct ChunkIterator<'a> {
    stsc: Reader<'a>,
    chunk_offsets: Reader<'a>,
    longs: bool,
    length: i32,
    index: i32,
    num_samples: i32,
    next_change_index: i64,
    remaining_changes: i32,
}

impl<'a> ChunkIterator<'a> {
    fn new(mut stsc: Reader<'a>, mut chunk_offsets: Reader<'a>, longs: bool) -> ParseResult<Self> {
        chunk_offsets.position = FULL_HEADER_SIZE;
        let length = chunk_offsets.read_unsigned_int_to_int()?;
        stsc.position = FULL_HEADER_SIZE;
        let remaining_changes = stsc.read_unsigned_int_to_int()?;
        if stsc.read_int()? != 1 {
            return Err(());
        }
        Ok(Self {
            stsc,
            chunk_offsets,
            longs,
            length,
            index: -1,
            num_samples: 0,
            next_change_index: 0,
            remaining_changes,
        })
    }

    fn move_next(&mut self) -> ParseResult<bool> {
        self.index += 1;
        if self.index == self.length {
            return Ok(false);
        }
        if self.longs {
            self.chunk_offsets.read_unsigned_long_to_long()?;
        } else {
            self.chunk_offsets.read_unsigned_int()?;
        }
        if i64::from(self.index) == self.next_change_index {
            self.num_samples = self.stsc.read_unsigned_int_to_int()?;
            self.stsc.skip(4)?;
            self.remaining_changes -= 1;
            self.next_change_index = if self.remaining_changes > 0 {
                i64::from(self.stsc.read_unsigned_int_to_int()?) - 1
            } else {
                INDEX_UNSET
            };
        }
        Ok(true)
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_stbl(
    bytes: &[u8],
    stbl: BoxRange,
    track_id: i32,
    codec: Mp4SubtitleCodec,
    mdhd: Mdhd,
    movie_timescale: i64,
    edits: Option<EditList>,
) -> ParseResult<Mp4SubtitleSampleTable> {
    let mut sample_sizes = if let Some(stsz) = child(bytes, stbl, TYPE_STSZ)? {
        let mut data = Reader::new(bytes, stsz);
        data.position = FULL_HEADER_SIZE;
        let fixed = data.read_unsigned_int_to_int()?;
        let count = data.read_unsigned_int_to_int()?;
        SampleSizes::Stsz { data, fixed, count }
    } else if let Some(stz2) = child(bytes, stbl, TYPE_STZ2)? {
        let mut data = Reader::new(bytes, stz2);
        data.position = FULL_HEADER_SIZE;
        let field_size = data.read_unsigned_int_to_int()? & 0xFF;
        let count = data.read_unsigned_int_to_int()?;
        SampleSizes::Stz2 {
            data,
            field_size,
            count,
            index: 0,
            current: 0,
        }
    } else {
        return Err(());
    };
    let mut sample_count = sample_sizes.count() as usize;
    let empty = |language: Option<String>| Mp4SubtitleSampleTable {
        track_id,
        codec,
        language,
        timestamps_us: Vec::new(),
        sizes: Vec::new(),
        duration_us: 0,
    };
    if sample_count == 0 {
        return Ok(empty(mdhd.language));
    }

    let stco = child(bytes, stbl, TYPE_STCO)?;
    let longs = stco.is_none();
    let chunk_offsets = Reader::new(
        bytes,
        match stco {
            Some(stco) => stco,
            None => child(bytes, stbl, TYPE_CO64)?.ok_or(())?,
        },
    );
    let stsc = Reader::new(bytes, child(bytes, stbl, TYPE_STSC)?.ok_or(())?);
    let mut stts = Reader::new(bytes, child(bytes, stbl, TYPE_STTS)?.ok_or(())?);
    let mut stss = child(bytes, stbl, TYPE_STSS)?.map(|stss| Reader::new(bytes, stss));
    let mut ctts = child(bytes, stbl, TYPE_CTTS)?.map(|ctts| Reader::new(bytes, ctts));
    let mut chunks = ChunkIterator::new(stsc, chunk_offsets, longs)?;

    stts.position = FULL_HEADER_SIZE;
    let mut remaining_delta_changes = stts.read_unsigned_int_to_int()? - 1;
    let mut remaining_at_delta = stts.read_unsigned_int_to_int()?;
    let mut delta = i64::from(stts.read_unsigned_int_to_int()?);

    let mut remaining_at_offset = 0;
    let mut remaining_offset_changes = 0;
    let mut timestamp_offset = 0i64;
    if let Some(ctts) = ctts.as_mut() {
        ctts.position = FULL_HEADER_SIZE;
        remaining_offset_changes = ctts.read_unsigned_int_to_int()?;
    }

    let mut next_sync_index = INDEX_UNSET;
    let mut remaining_sync = 0;
    if let Some(reader) = stss.as_mut() {
        reader.position = FULL_HEADER_SIZE;
        remaining_sync = reader.read_unsigned_int_to_int()?;
        if remaining_sync > 0 {
            next_sync_index = i64::from(reader.read_unsigned_int_to_int()?) - 1;
        } else {
            // An empty stss makes every sample a sync sample.
            stss = None;
        }
    }

    let mut sizes = vec![0i32; sample_count];
    let mut timestamps = vec![0i64; sample_count];
    let mut key_frames = vec![false; sample_count];
    let mut time_units = 0i64;
    let mut remaining_in_chunk = 0;

    let total_samples = sample_count;
    for i in 0..total_samples {
        let mut complete = true;
        while remaining_in_chunk == 0 {
            complete = chunks.move_next()?;
            if !complete {
                break;
            }
            remaining_in_chunk = chunks.num_samples;
        }
        if !complete {
            // Unexpected end of chunk data: keep the samples read so far.
            sample_count = i;
            sizes.truncate(i);
            timestamps.truncate(i);
            key_frames.truncate(i);
            break;
        }
        if let Some(ctts) = ctts.as_mut() {
            while remaining_at_offset == 0 && remaining_offset_changes > 0 {
                remaining_at_offset = ctts.read_unsigned_int_to_int()?;
                // Read as signed, like Media3.
                timestamp_offset = i64::from(ctts.read_int()?);
                remaining_offset_changes -= 1;
            }
            remaining_at_offset -= 1;
        }
        sizes[i] = sample_sizes.next()?;
        timestamps[i] = time_units + timestamp_offset;
        key_frames[i] = stss.is_none();
        if i as i64 == next_sync_index {
            key_frames[i] = true;
            remaining_sync -= 1;
            if remaining_sync > 0
                && let Some(reader) = stss.as_mut()
            {
                next_sync_index = i64::from(reader.read_unsigned_int_to_int()?) - 1;
            }
        }
        time_units += delta;
        remaining_at_delta -= 1;
        if remaining_at_delta == 0 && remaining_delta_changes > 0 {
            remaining_at_delta = stts.read_unsigned_int_to_int()?;
            // Read as signed, like Media3: some streams store negative deltas.
            delta = i64::from(stts.read_int()?);
            remaining_delta_changes -= 1;
        }
        remaining_in_chunk -= 1;
    }
    let _ = sample_count;
    let duration = time_units + timestamp_offset;
    let timescale = mdhd.timescale;
    let mut duration_us = scale_large_timestamp(duration, MICROS_PER_SECOND, timescale);

    let Some(edits) = edits else {
        for timestamp in &mut timestamps {
            *timestamp = scale_large_timestamp(*timestamp, MICROS_PER_SECOND, timescale);
        }
        return Ok(Mp4SubtitleSampleTable {
            track_id,
            codec,
            language: mdhd.language,
            timestamps_us: timestamps,
            sizes,
            duration_us,
        });
    };

    if edits.durations.len() == 1 && edits.durations[0] == 0 {
        // An edit with zero duration includes every sample, shifted by its media time.
        let start = edits.media_times[0];
        for timestamp in &mut timestamps {
            *timestamp = scale_large_timestamp(*timestamp - start, MICROS_PER_SECOND, timescale);
        }
        duration_us = scale_large_timestamp(duration - start, MICROS_PER_SECOND, timescale);
        return Ok(Mp4SubtitleSampleTable {
            track_id,
            codec,
            language: mdhd.language,
            timestamps_us: timestamps,
            sizes,
            duration_us,
        });
    }

    let edit_count = edits.durations.len();
    let mut edited_count = 0usize;
    let mut start_indices = vec![0i64; edit_count];
    let mut end_indices = vec![0i64; edit_count];
    for i in 0..edit_count {
        let media_time = edits.media_times[i];
        if media_time == -1 {
            continue;
        }
        let edit_duration = scale_large_timestamp(edits.durations[i], timescale, movie_timescale);
        start_indices[i] = binary_search_floor(&timestamps, media_time, true, true);
        // Text keeps a sample that starts exactly at the end of an edit.
        end_indices[i] = binary_search_ceil(&timestamps, media_time + edit_duration, false, false);
        let initial = start_indices[i];
        while start_indices[i] >= 0 && !key_frames[start_indices[i] as usize] {
            start_indices[i] -= 1;
        }
        if start_indices[i] < 0 {
            start_indices[i] = initial;
            while start_indices[i] < end_indices[i] && !key_frames[start_indices[i] as usize] {
                start_indices[i] += 1;
            }
        }
        edited_count += (end_indices[i] - start_indices[i]).max(0) as usize;
    }

    let mut edited_sizes = Vec::with_capacity(edited_count);
    let mut edited_timestamps = Vec::with_capacity(edited_count);
    let mut pts = 0i64;
    for i in 0..edit_count {
        let media_time = edits.media_times[i];
        // An empty edit (media time -1) keeps start = end = 0, so it only advances pts.
        for j in start_indices[i]..end_indices[i] {
            let j = j as usize;
            let pts_us = scale_large_timestamp(pts, MICROS_PER_SECOND, movie_timescale);
            let in_segment_us =
                scale_large_timestamp(timestamps[j] - media_time, MICROS_PER_SECOND, timescale);
            edited_timestamps.push(pts_us + in_segment_us);
            edited_sizes.push(sizes[j]);
        }
        pts += edits.durations[i];
    }
    Ok(Mp4SubtitleSampleTable {
        track_id,
        codec,
        language: mdhd.language,
        timestamps_us: edited_timestamps,
        sizes: edited_sizes,
        duration_us: scale_large_timestamp(pts, MICROS_PER_SECOND, movie_timescale),
    })
}

/// Big-endian reader over one box; `position` is relative to the box start.
struct Reader<'a> {
    bytes: &'a [u8],
    start: usize,
    end: usize,
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], range: BoxRange) -> Self {
        Self {
            bytes,
            start: range.start,
            end: range.end,
            position: 0,
        }
    }

    fn take(&mut self, count: usize) -> ParseResult<usize> {
        let at = self.start.checked_add(self.position).ok_or(())?;
        if at.checked_add(count).is_none_or(|stop| stop > self.end) {
            return Err(());
        }
        self.position += count;
        Ok(at)
    }

    fn skip(&mut self, count: usize) -> ParseResult<()> {
        self.take(count).map(|_| ())
    }

    fn read_unsigned_byte(&mut self) -> ParseResult<i32> {
        let at = self.take(1)?;
        Ok(i32::from(self.bytes[at]))
    }

    fn read_unsigned_short(&mut self) -> ParseResult<i32> {
        let at = self.take(2)?;
        Ok(i32::from(u16::from_be_bytes([
            self.bytes[at],
            self.bytes[at + 1],
        ])))
    }

    fn read_short(&mut self) -> ParseResult<i32> {
        Ok(i32::from(self.read_unsigned_short()? as u16 as i16))
    }

    fn read_int(&mut self) -> ParseResult<i32> {
        let at = self.take(4)?;
        Ok(i32::from_be_bytes(
            self.bytes[at..at + 4].try_into().map_err(|_| ())?,
        ))
    }

    fn read_unsigned_int(&mut self) -> ParseResult<i64> {
        Ok(i64::from(self.read_int()? as u32))
    }

    fn read_unsigned_int_to_int(&mut self) -> ParseResult<i32> {
        let value = self.read_int()?;
        if value < 0 { Err(()) } else { Ok(value) }
    }

    fn read_long(&mut self) -> ParseResult<i64> {
        Ok((self.read_unsigned_int()? << 32) | self.read_unsigned_int()?)
    }

    fn read_unsigned_long_to_long(&mut self) -> ParseResult<i64> {
        let value = self.read_long()?;
        if value < 0 { Err(()) } else { Ok(value) }
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> u64 {
    u64::from(u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]))
}

/// `readBoxAt`: the box header at `offset`, `None` when it does not fit before `limit`.
fn read_box_at(bytes: &[u8], offset: usize, limit: usize) -> Option<BoxRange> {
    if offset + HEADER_SIZE > limit {
        return None;
    }
    let size32 = read_u32(bytes, offset);
    let kind = read_u32(bytes, offset + 4) as u32;
    let (size, header_size) = match size32 {
        0 => ((limit - offset) as u64, HEADER_SIZE),
        1 => {
            if offset + 16 > limit {
                return None;
            }
            (
                (read_u32(bytes, offset + 8) << 32) | read_u32(bytes, offset + 12),
                16,
            )
        }
        _ => (size32, HEADER_SIZE),
    };
    if size < header_size as u64 || (offset as u64).checked_add(size)? > limit as u64 {
        return None;
    }
    Some(BoxRange {
        kind,
        start: offset,
        end: offset + size as usize,
        header_size,
    })
}

fn children(bytes: &[u8], parent: BoxRange) -> ParseResult<Vec<BoxRange>> {
    let mut result = Vec::new();
    let mut position = parent.data_start();
    while position < parent.end {
        let range = read_box_at(bytes, position, parent.end).ok_or(())?;
        result.push(range);
        position = range.end;
    }
    Ok(result)
}

fn child(bytes: &[u8], parent: BoxRange, kind: u32) -> ParseResult<Option<BoxRange>> {
    Ok(children(bytes, parent)?
        .into_iter()
        .find(|range| range.kind == kind))
}

/// Media3 `Util.scaleLargeTimestamp` (rounding toward zero).
pub(super) fn scale_large_timestamp(value: i64, multiplier: i64, divisor: i64) -> i64 {
    if value == 0 || multiplier == 0 {
        return 0;
    }
    if divisor == 0 {
        return 0;
    }
    if divisor >= multiplier && divisor % multiplier == 0 {
        value / (divisor / multiplier)
    } else if divisor < multiplier && multiplier % divisor == 0 {
        saturated_multiply(value, multiplier / divisor)
    } else if divisor >= value && value != 0 && divisor % value == 0 {
        multiplier / (divisor / value)
    } else if divisor < value && value % divisor == 0 {
        saturated_multiply(multiplier, value / divisor)
    } else {
        scale_fallback(value, multiplier, divisor)
    }
}

fn scale_fallback(value: i64, multiplier: i64, divisor: i64) -> i64 {
    let numerator = saturated_multiply(value, multiplier);
    if numerator != i64::MAX && numerator != i64::MIN {
        return numerator / divisor;
    }
    let gcd_md = gcd(multiplier.abs(), divisor.abs());
    let simplified_multiplier = multiplier / gcd_md;
    let mut simplified_divisor = divisor / gcd_md;
    let gcd_vd = gcd(value.abs(), simplified_divisor.abs());
    let simplified_value = value / gcd_vd;
    simplified_divisor /= gcd_vd;
    let simplified_numerator = saturated_multiply(simplified_value, simplified_multiplier);
    if simplified_numerator != i64::MAX && simplified_numerator != i64::MIN {
        return simplified_numerator / simplified_divisor;
    }
    let factor = simplified_multiplier as f64 / simplified_divisor as f64;
    (simplified_value as f64 * factor) as i64
}

fn gcd(a: i64, b: i64) -> i64 {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        let t = x % y;
        x = y;
        y = t;
    }
    if x == 0 { 1 } else { x }
}

fn saturated_multiply(a: i64, b: i64) -> i64 {
    a.checked_mul(b)
        .unwrap_or(if (a < 0) == (b < 0) { i64::MAX } else { i64::MIN })
}

/// `java.util.Arrays.binarySearch`: the index of `value`, or `-(insertion point) - 1`.
fn binary_search(array: &[i64], value: i64) -> i64 {
    let (mut low, mut high) = (0i64, array.len() as i64 - 1);
    while low <= high {
        let mid = (low + high) / 2;
        let mid_value = array[mid as usize];
        if mid_value < value {
            low = mid + 1;
        } else if mid_value > value {
            high = mid - 1;
        } else {
            return mid;
        }
    }
    -(low + 1)
}

/// Media3 `Util.binarySearchFloor`.
fn binary_search_floor(array: &[i64], value: i64, inclusive: bool, stay_in_bounds: bool) -> i64 {
    let mut index = binary_search(array, value);
    if index < 0 {
        index = -(index + 2);
    } else {
        loop {
            index -= 1;
            if !(index >= 0 && array[index as usize] == value) {
                break;
            }
        }
        if inclusive {
            index += 1;
        }
    }
    if stay_in_bounds { index.max(0) } else { index }
}

/// Media3 `Util.binarySearchCeil`.
fn binary_search_ceil(array: &[i64], value: i64, inclusive: bool, stay_in_bounds: bool) -> i64 {
    let mut index = binary_search(array, value);
    if index < 0 {
        index = !index;
    } else {
        loop {
            index += 1;
            if !(index < array.len() as i64 && array[index as usize] == value) {
                break;
            }
        }
        if inclusive {
            index -= 1;
        }
    }
    if stay_in_bounds {
        index.min(array.len() as i64 - 1)
    } else {
        index
    }
}

#[cfg(test)]
#[path = "mp4_tables/tests.rs"]
mod tests;
