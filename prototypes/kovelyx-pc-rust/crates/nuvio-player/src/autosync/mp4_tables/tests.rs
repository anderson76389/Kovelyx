//! `Mp4SubtitleSampleTablesTest` at `3bc13a527`. The upstream compares every case with Media3's
//! `BoxParser`; here the Media3 results are written out (computed with its rules by hand) for
//! the same hand-built `moov` boxes, and the real files keep their upstream assertions.

use super::*;

struct Edit {
    duration: i64,
    media_time: i64,
    rate: i16,
}

fn edit(duration: i64, media_time: i64) -> Edit {
    Edit {
        duration,
        media_time,
        rate: 1,
    }
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn int(&mut self, value: i64) {
        self.0.extend_from_slice(&(value as i32).to_be_bytes());
    }
    fn long(&mut self, value: i64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }
    fn short(&mut self, value: i64) {
        self.0.extend_from_slice(&(value as i16).to_be_bytes());
    }
    fn bytes(&mut self, value: &[u8]) {
        self.0.extend_from_slice(value);
    }
}

fn four_cc(kind: &str) -> i64 {
    i64::from(u32::from_be_bytes(kind.as_bytes().try_into().unwrap()))
}

fn make_box(kind: &str, payload: &[u8]) -> Vec<u8> {
    let mut writer = Writer::default();
    writer.int(payload.len() as i64 + 8);
    writer.int(four_cc(kind));
    writer.bytes(payload);
    writer.0
}

fn full_box(kind: &str, version: i64, body: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut writer = Writer::default();
    writer.int(version << 24);
    body(&mut writer);
    make_box(kind, &writer.0)
}

fn sizes_for(count: usize) -> Vec<i64> {
    (0..count)
        .map(|index| if index % 4 == 3 { 2 } else { 10 + index as i64 * 3 })
        .collect()
}

#[derive(Default)]
struct Trak {
    id: i64,
    sample_entry: &'static str,
    handler: Option<&'static str>,
    timescale: Option<i64>,
    stts: Vec<(i64, i64)>,
    sizes: Vec<i64>,
    ctts: Option<Vec<(i64, i64)>>,
    stss: Option<Vec<i64>>,
    stz2_field_size: Option<i64>,
    co64: bool,
    edits: Option<Vec<Edit>>,
    version: i64,
    chunks: Option<i64>,
    samples_per_chunk: Option<i64>,
}

fn trak(spec: Trak) -> Vec<u8> {
    let version = spec.version;
    let tkhd = full_box("tkhd", version, |w| {
        if version == 0 {
            w.int(0);
            w.int(0);
        } else {
            w.long(0);
            w.long(0);
        }
        w.int(spec.id);
        w.int(0);
        if version == 0 {
            w.int(1_000);
        } else {
            w.long(1_000);
        }
        w.bytes(&[0; 60]);
    });
    let edts = spec.edits.as_ref().map(|list| {
        make_box(
            "edts",
            &full_box("elst", version, |w| {
                w.int(list.len() as i64);
                for edit in list {
                    if version == 1 {
                        w.long(edit.duration);
                        w.long(edit.media_time);
                    } else {
                        w.int(edit.duration);
                        w.int(edit.media_time);
                    }
                    w.short(i64::from(edit.rate));
                    w.short(0);
                }
            }),
        )
    });
    let packed = "eng"
        .bytes()
        .fold(0i64, |acc, c| (acc << 5) | (i64::from(c) - 0x60));
    let mdhd = full_box("mdhd", version, |w| {
        if version == 0 {
            w.int(0);
            w.int(0);
        } else {
            w.long(0);
            w.long(0);
        }
        w.int(spec.timescale.unwrap_or(1_000));
        if version == 0 {
            w.int(0);
        } else {
            w.long(0);
        }
        w.short(packed);
        w.short(0);
    });
    let hdlr = full_box("hdlr", 0, |w| {
        w.int(0);
        w.int(four_cc(spec.handler.unwrap_or("text")));
        w.bytes(&[0; 12]);
        w.bytes(&[0]);
    });
    let stsd = full_box("stsd", 0, |w| {
        w.int(1);
        w.bytes(&make_box(spec.sample_entry, &[0; 16]));
    });
    let stts = full_box("stts", 0, |w| {
        w.int(spec.stts.len() as i64);
        for (delta, count) in &spec.stts {
            w.int(*count);
            w.int(*delta);
        }
    });
    let ctts = spec.ctts.as_ref().map(|list| {
        full_box("ctts", 0, |w| {
            w.int(list.len() as i64);
            for (count, offset) in list {
                w.int(*count);
                w.int(*offset);
            }
        })
    });
    let stss = spec.stss.as_ref().map(|list| {
        full_box("stss", 0, |w| {
            w.int(list.len() as i64);
            for sample in list {
                w.int(*sample);
            }
        })
    });
    let samples_per_chunk = spec.samples_per_chunk.unwrap_or(spec.sizes.len() as i64);
    let chunks = spec.chunks.unwrap_or(1);
    let stsc = full_box("stsc", 0, |w| {
        w.int(1);
        w.int(1);
        w.int(samples_per_chunk);
        w.int(1);
    });
    let sizes = match spec.stz2_field_size {
        None => full_box("stsz", 0, |w| {
            w.int(0);
            w.int(spec.sizes.len() as i64);
            for size in &spec.sizes {
                w.int(*size);
            }
        }),
        Some(field_size) => full_box("stz2", 0, |w| {
            w.int(field_size);
            w.int(spec.sizes.len() as i64);
            match field_size {
                16 => spec.sizes.iter().for_each(|size| w.short(*size)),
                8 => spec.sizes.iter().for_each(|size| w.bytes(&[*size as u8])),
                _ => spec.sizes.chunks(2).for_each(|pair| {
                    w.bytes(&[((pair[0] << 4) | pair.get(1).copied().unwrap_or(0)) as u8]);
                }),
            }
        }),
    };
    let offsets = if spec.co64 {
        full_box("co64", 0, |w| {
            w.int(chunks);
            for chunk in 0..chunks {
                w.long(1_000 * (chunk + 1));
            }
        })
    } else {
        full_box("stco", 0, |w| {
            w.int(chunks);
            for chunk in 0..chunks {
                w.int(1_000 * (chunk + 1));
            }
        })
    };
    let stbl_parts: Vec<Vec<u8>> = [
        Some(stsd),
        Some(stts),
        ctts,
        stss,
        Some(stsc),
        Some(sizes),
        Some(offsets),
    ]
    .into_iter()
    .flatten()
    .collect();
    let stbl = make_box("stbl", &stbl_parts.concat());
    let minf = make_box("minf", &stbl);
    let mdia = make_box("mdia", &[mdhd, hdlr, minf].concat());
    let parts: Vec<Vec<u8>> = [Some(tkhd), edts, Some(mdia)].into_iter().flatten().collect();
    make_box("trak", &parts.concat())
}

fn movie(traks: &[Vec<u8>], movie_timescale: i64, extra: &[Vec<u8>]) -> Vec<u8> {
    let mvhd = full_box("mvhd", 0, |w| {
        w.int(0);
        w.int(0);
        w.int(movie_timescale);
        w.int(0);
        w.bytes(&[0; 80]);
    });
    let mut parts = vec![mvhd];
    parts.extend(extra.iter().cloned());
    parts.extend(traks.iter().cloned());
    make_box("moov", &parts.concat())
}

fn extract_moov(file: &[u8]) -> Vec<u8> {
    let mut position = 0;
    while position + 8 <= file.len() {
        let size = u32::from_be_bytes(file[position..position + 4].try_into().unwrap()) as usize;
        if &file[position + 4..position + 8] == b"moov" {
            return file[position..position + size].to_vec();
        }
        position += size;
    }
    panic!("no moov");
}

fn ms(values: &[i64]) -> Vec<i64> {
    values.iter().map(|value| value * 1_000).collect()
}

fn sizes32(values: &[i64]) -> Vec<i32> {
    values.iter().map(|value| *value as i32).collect()
}

#[test]
fn real_ffmpeg_files() {
    let tx3g = parse(&extract_moov(include_bytes!("tx3g.mp4"))).unwrap();
    assert_eq!(tx3g.tables.len(), 1);
    assert_eq!(tx3g.tables[0].language.as_deref(), Some("pol"));
    assert!(tx3g.tables[0].timestamps_us.len() >= 40);
    assert_eq!(tx3g.tables[0].codec, Mp4SubtitleCodec::Tx3g);
}

#[test]
fn quicktime_text_entry_is_a_text_track_that_cannot_be_indexed() {
    let index = parse(&extract_moov(include_bytes!("video_tx3g.mov"))).unwrap();
    assert!(index.has_text_tracks);
    assert!(index.tables.is_empty());
}

#[test]
fn plain_sample_tables() {
    let moov = movie(
        &[
            trak(Trak {
                id: 3,
                sample_entry: "tx3g",
                stts: vec![(1_000, 3), (2_500, 4), (700, 5)],
                sizes: sizes_for(12),
                ..Trak::default()
            }),
            trak(Trak {
                id: 4,
                sample_entry: "wvtt",
                timescale: Some(90_000),
                stts: vec![(4_500, 12)],
                sizes: sizes_for(12),
                ..Trak::default()
            }),
        ],
        1_000,
        &[],
    );
    let index = parse(&moov).unwrap();
    assert_eq!(index.tables.len(), 2);
    let first = &index.tables[0];
    assert_eq!((first.track_id, first.codec), (3, Mp4SubtitleCodec::Tx3g));
    assert_eq!(first.language.as_deref(), Some("eng"));
    assert_eq!(
        first.timestamps_us,
        ms(&[
            0, 1_000, 2_000, 3_000, 5_500, 8_000, 10_500, 13_000, 13_700, 14_400, 15_100, 15_800
        ])
    );
    assert_eq!(first.sizes, sizes32(&sizes_for(12)));
    assert_eq!(first.duration_us, 16_500_000);
    let second = &index.tables[1];
    assert_eq!((second.track_id, second.codec), (4, Mp4SubtitleCodec::Wvtt));
    assert_eq!(
        second.timestamps_us,
        (0..12).map(|i| i * 50_000).collect::<Vec<_>>()
    );
    assert_eq!(second.duration_us, 600_000);
}

#[test]
fn ctts_stss_stz2_co64_and_version_1_boxes() {
    let sizes: Vec<i64> = sizes_for(10).into_iter().map(|size| size % 15).collect();
    for field_size in [4, 8, 16] {
        let moov = movie(
            &[trak(Trak {
                id: 1,
                sample_entry: "tx3g",
                stts: vec![(1_000, 10)],
                ctts: Some(vec![(5, 200), (5, -100)]),
                stss: Some(vec![1, 4, 7]),
                sizes: sizes.clone(),
                stz2_field_size: Some(field_size),
                co64: true,
                version: 1,
                edits: Some(vec![edit(9_000, 2_000)]),
                ..Trak::default()
            })],
            1_000,
            &[],
        );
        let table = &parse(&moov).unwrap().tables[0];
        assert_eq!(
            table.timestamps_us,
            ms(&[-1_800, -800, 200, 1_200, 2_200, 2_900, 3_900, 4_900, 5_900, 6_900]),
            "field size {field_size}"
        );
        assert_eq!(table.sizes, sizes32(&sizes), "field size {field_size}");
        assert_eq!(table.duration_us, 9_000_000);
    }
}

#[test]
fn edit_lists() {
    let raw = [
        0, 1_000, 2_000, 3_000, 4_000, 5_000, 6_000, 7_500, 9_000, 10_500, 12_000, 13_500,
    ];
    let all_sizes = sizes32(&sizes_for(12));
    type EditCase = (Vec<Edit>, Vec<i64>, std::ops::Range<usize>, i64);
    let cases: Vec<EditCase> = vec![
        (
            vec![edit(3_000, 1_500)],
            ms(&[-500, 500, 1_500, 2_500, 3_500, 4_500]),
            1..7,
            5_000_000,
        ),
        (
            vec![edit(1_200, -1), edit(6_000, 0)],
            ms(&[2_000, 3_000, 4_000, 5_000, 6_000, 7_000, 8_000, 9_500, 11_000]),
            0..9,
            12_000_000,
        ),
        (
            vec![edit(0, 2_000)],
            raw.iter().map(|time| (time - 2_000) * 1_000).collect(),
            0..12,
            13_000_000,
        ),
    ];
    for (index, (edits, expected, range, duration)) in cases.into_iter().enumerate() {
        for version in 0..=1 {
            let moov = movie(
                &[trak(Trak {
                    id: 2,
                    sample_entry: "tx3g",
                    stts: vec![(1_000, 6), (1_500, 6)],
                    sizes: sizes_for(12),
                    edits: Some(
                        edits
                            .iter()
                            .map(|e| Edit {
                                duration: e.duration,
                                media_time: e.media_time,
                                rate: e.rate,
                            })
                            .collect(),
                    ),
                    version,
                    ..Trak::default()
                })],
                600,
                &[],
            );
            let table = &parse(&moov).unwrap().tables[0];
            assert_eq!(table.timestamps_us, expected, "edits {index} v{version}");
            assert_eq!(
                table.sizes,
                all_sizes[range.clone()].to_vec(),
                "edits {index} v{version}"
            );
            assert_eq!(table.duration_us, duration, "edits {index} v{version}");
        }
    }
}

#[test]
fn truncated_chunk_data_keeps_the_samples_read_so_far() {
    let moov = movie(
        &[trak(Trak {
            id: 1,
            sample_entry: "tx3g",
            stts: vec![(1_000, 12)],
            sizes: sizes_for(12),
            chunks: Some(3),
            samples_per_chunk: Some(2),
            ..Trak::default()
        })],
        1_000,
        &[],
    );
    let table = &parse(&moov).unwrap().tables[0];
    assert_eq!(table.timestamps_us, ms(&[0, 1_000, 2_000, 3_000, 4_000, 5_000]));
    assert_eq!(table.duration_us, 6_000_000);
}

#[test]
fn unsupported_text_entries_and_other_tracks_are_skipped() {
    let moov = movie(
        &[
            trak(Trak {
                id: 1,
                sample_entry: "avc1",
                handler: Some("vide"),
                stts: vec![(40, 5)],
                sizes: sizes_for(5),
                ..Trak::default()
            }),
            trak(Trak {
                id: 2,
                sample_entry: "stpp",
                stts: vec![(1_000, 5)],
                sizes: sizes_for(5),
                ..Trak::default()
            }),
            trak(Trak {
                id: 3,
                sample_entry: "wvtt",
                handler: Some("subt"),
                stts: vec![(1_000, 9)],
                sizes: sizes_for(9),
                ..Trak::default()
            }),
        ],
        1_000,
        &[],
    );
    let index = parse(&moov).unwrap();
    assert!(index.has_text_tracks);
    assert_eq!(
        index.tables.iter().map(|t| t.track_id).collect::<Vec<_>>(),
        vec![3]
    );
}

#[test]
fn no_text_track_and_fragmented_files() {
    let video = trak(Trak {
        id: 1,
        sample_entry: "avc1",
        handler: Some("vide"),
        stts: vec![(40, 5)],
        sizes: sizes_for(5),
        ..Trak::default()
    });
    let no_text = parse(&movie(&[video], 1_000, &[])).unwrap();
    assert!(!no_text.has_text_tracks);
    let text = trak(Trak {
        id: 1,
        sample_entry: "tx3g",
        stts: vec![(1_000, 5)],
        sizes: sizes_for(5),
        ..Trak::default()
    });
    assert_eq!(parse(&movie(&[text], 1_000, &[make_box("mvex", &[])])), None);
}

#[test]
fn dwell_edits_are_rejected() {
    let moov = movie(
        &[trak(Trak {
            id: 1,
            sample_entry: "tx3g",
            stts: vec![(1_000, 5)],
            sizes: sizes_for(5),
            edits: Some(vec![Edit {
                duration: 1_000,
                media_time: 0,
                rate: 0,
            }]),
            ..Trak::default()
        })],
        1_000,
        &[],
    );
    assert_eq!(parse(&moov), None);
}

#[test]
fn scaling_matches_media3_rounding() {
    assert_eq!(scale_large_timestamp(0, 1_000_000, 1_000), 0);
    assert_eq!(scale_large_timestamp(1_500, 1_000_000, 600), 2_500_000);
    assert_eq!(scale_large_timestamp(7, 1_000_000, 90_000), 77);
    assert_eq!(scale_large_timestamp(-1_500, 1_000_000, 1_000), -1_500_000);
    assert_eq!(scale_large_timestamp(999, 1_000_000, 48_000), 20_812);
    assert_eq!(scale_large_timestamp(1_001, 600, 1_000), 600);
    assert_eq!(scale_large_timestamp(123_456_789, 7, 3), 288_065_841);
    assert_eq!(scale_large_timestamp(i64::MAX / 3, 1_000_000, 1_000), i64::MAX);
}
