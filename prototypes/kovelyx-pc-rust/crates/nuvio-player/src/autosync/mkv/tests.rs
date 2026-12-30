use super::*;

#[test]
fn pgs_pairs_display_and_clear_sets_unless_durations_are_explicit() {
    let entries = [
        (1000, 41),
        (3000, 41),
        (5000, 41),
        (6500, 41),
        (30_000, 41),
        (31_000, 41),
    ];
    assert_eq!(
        pgs_timeline(&entries, None).0,
        [(1000, 3000), (5000, 6500), (30_000, 31_000)]
    );
    let explicit = [(1000, 1800), (3000, 900), (5000, 1200), (6500, 700)];
    let (cues, estimated) = pgs_timeline(&explicit, None);
    assert_eq!(cues, [(1000, 2800), (3000, 3900), (5000, 6200), (6500, 7200)]);
    assert!(estimated.is_empty());
}

#[test]
fn pgs_back_to_back_displays_do_not_invert_the_phase() {
    let run = [(0, 0), (2000, 0), (4000, 0), (20_000, 0), (22_000, 0)];
    assert_eq!(
        pgs_timeline(&run, None).0,
        [(0, 2000), (2000, 4000), (20_000, 22_000)]
    );
}

#[test]
fn pgs_peer_count_decides_whether_to_pair() {
    let entries: Vec<(i64, i64)> = (0..20).map(|index| (index * 3000, 0)).collect();
    assert_eq!(pgs_timeline(&entries, Some(20)).0.len(), 20);
    assert_eq!(pgs_timeline(&entries, Some(10)).0.len(), 10);
}

#[test]
fn ass_index_drops_karaoke_bursts_and_held_signs() {
    let mut cues: Vec<Span> = (0..25).map(|index| (index * 5000, index * 5000 + 2000)).collect();
    cues.extend((0..6).map(|index| (200_000 + index * 150, 200_000 + index * 150 + 140)));
    cues.push((240_000, 270_000));
    let filtered = ass_dialogue(cues.clone(), &BTreeSet::new());
    assert_eq!(filtered, cues[..25]);
    assert_eq!(ass_dialogue(cues[..19].to_vec(), &BTreeSet::new()), cues[..19]);
    let estimated = BTreeSet::from([240_000]);
    assert_eq!(
        ass_dialogue(cues.clone(), &estimated).last(),
        Some(&(240_000, 270_000))
    );
}

/// Port of `AutoSyncHttpIndexTest` "zero byte EBML CueTime is decoded as 0ms": upstream
/// `readUnsignedInline` reads a zero-length uint as 0, so the 0 ms cue is kept.
#[test]
fn zero_length_cue_time_is_zero_ms() {
    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        [id, &[0x80 | body.len() as u8][..], body].concat()
    }
    let point = |time: &[u8]| {
        el(
            &[0xbb],
            &[
                el(&[0xb3], time),
                el(&[0xb7], &[el(&[0xf7], &[3]), el(&[0xf1], &[0])].concat()),
            ]
            .concat(),
        )
    };
    let mut cues = point(&[]);
    for index in 1..15u32 {
        cues.extend(point(&(index * 5_000).to_be_bytes()));
    }
    let subtitle = Subtitle {
        number: 3,
        name: None,
        language: Some("eng".into()),
        codec: b"S_TEXT/UTF8".to_vec(),
        forced: false,
        hearing_impaired: false,
        describes_video: false,
        commentary: false,
    };
    let timelines = timeline(&cues, &[subtitle], 1_000_000).expect("timeline");
    let (starts, _) = &timelines[&3];
    assert_eq!(starts.len(), 15, "the 0 ms cue is kept: {starts:?}");
    assert_eq!(starts[0].0, 0);
}
