//! Lock decisions measured on real releases: dense and sparse dialogue, silent openings and locks
//! made from far-away spots (`AudioSyncLockReliabilityTest.kt`, and the joint-search, scoring and
//! candidate cases of `AudioSubtitleSyncTest.kt`, `SpeechStartsTest.kt` and
//! `SubtitleCandidatePoolTest.kt`).

use super::aligner::{Estimate, JointMatch, JointStarts, SubtitleAudioAligner};
use super::pool::SubtitleCandidatePool;
use super::test_support::{KotlinRandom, speech_for, synthetic_cues};
use super::timeline::{DEFAULT_JOIN_GAP_FRAMES, FRAME_DURATION_MS, SpeechSegment, SpeechTimeline};
use super::track::SubtitleSpeechTrack;
use super::tracker::{
    ACCEPT_SEPARATION, AudioSyncTracker, MAX_ANALYSIS_FRAMES, Outcome, SubtitleSyncModel, SubtitleSyncSegment,
};

type Cues = Vec<(i64, i64, String)>;

/// Back-to-back dialogue: 4-7 s lines with short pauses, as in a busy scene.
fn dense_cues(random: &mut KotlinRandom, duration_ms: i64) -> Cues {
    let mut cues = Vec::new();
    let mut t = 5_000;
    while t < duration_ms {
        let length = 4_000 + random.next_long_bound(3_000);
        cues.push((t, t + length, format!("line {}", cues.len())));
        let gap = if random.next_int_bound(8) == 0 {
            random.next_long_bound(3_000)
        } else {
            random.next_long_bound(300)
        };
        t += length + 100 + gap;
    }
    cues
}

/// The same dialogue as a real file has it: 45 % of the lines missing, each moved by up to 120 ms.
fn thinned(cues: &Cues, random: &mut KotlinRandom) -> Cues {
    let kept: Cues = cues
        .iter()
        .filter(|_| random.next_float() >= 0.45)
        .cloned()
        .collect();
    kept.into_iter()
        .map(|(start, end, text)| {
            let jitter = random.next_long_bound(241) - 120;
            ((start + jitter).max(0), (end + jitter).max(1), text)
        })
        .collect()
}

fn all_segments(timeline: &SpeechTimeline) -> Vec<SpeechSegment> {
    timeline.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, None)
}

fn known_frames(segments: &[SpeechSegment]) -> usize {
    segments.iter().map(SpeechSegment::known_frames).sum()
}

fn prepare(segments: &[SpeechSegment], shift_ms: f64) -> super::aligner::PreparedSpeech {
    SubtitleAudioAligner::prepare(
        segments,
        -shift_ms,
        shift_ms,
        SubtitleAudioAligner::DETECTOR_BIAS_MS,
    )
    .expect("prepared")
}

fn estimate_all(timeline: &SpeechTimeline, cues: &Cues) -> Option<Estimate> {
    let (first, last) = timeline.known_range()?;
    SubtitleAudioAligner::estimate_probabilities(
        &timeline.snapshot(first, last + 1),
        first as i64,
        &SubtitleSpeechTrack::from_cues(cues),
        &SubtitleAudioAligner::CANDIDATE_SCALES,
        -60_000.0,
        60_000.0,
        SubtitleAudioAligner::DETECTOR_BIAS_MS,
    )
}

/// Records `audio[first..end]` into `heard`.
fn hear(heard: &SpeechTimeline, audio: &SpeechTimeline, first: usize, end: usize) {
    for (index, p) in audio.snapshot(first, end).into_iter().enumerate() {
        if !p.is_nan() {
            heard.record((first + index) as i64, p);
        }
    }
}

fn frames(ms: f64) -> usize {
    (ms / FRAME_DURATION_MS) as usize
}

fn single_segment(model: &SubtitleSyncModel) -> &SubtitleSyncSegment {
    assert_eq!(model.segments.len(), 1, "segments {:?}", model.segments);
    &model.segments[0]
}

#[test]
fn separation_ignores_the_matchs_own_slope() {
    // Long lines with short pauses: shifting the subtitle by 2.5 s still overlaps most speech,
    // so the curve falls off slowly around the true offset.
    let cues = dense_cues(&mut KotlinRandom::new(51), 4 * 60_000);
    let shift = -1_000.0;
    let timeline = speech_for(&cues, 1.0, shift, &mut KotlinRandom::new(52));
    let estimate = estimate_all(&timeline, &cues).expect("estimate");
    assert!(
        (estimate.shift_ms - shift).abs() < 80.0,
        "shift {}",
        estimate.shift_ms
    );
    assert!(
        estimate.separation > estimate.prominence,
        "separation {} prominence {}",
        estimate.separation,
        estimate.prominence
    );
    assert!(
        estimate.separation >= ACCEPT_SEPARATION,
        "separation {}",
        estimate.separation
    );
}

#[test]
fn lock_from_far_spots_is_replaced_when_playback_hears_another_offset() {
    let cues = synthetic_cues(&mut KotlinRandom::new(61), 30 * 60_000);
    let spotted = -20_000.0;
    let played = 1_200.0;
    let spot_speech = speech_for(&cues, 1.0, spotted, &mut KotlinRandom::new(62));
    let play_speech = speech_for(&cues, 1.0, played, &mut KotlinRandom::new(63));
    let mut tracker = AudioSyncTracker::new(SubtitleSpeechTrack::from_cues(&cues));
    let live = SpeechTimeline::new();

    // Look-ahead spots far from the playhead that support the wrong offset.
    let spot_frames = frames(60_000.0);
    for start in [12 * 60_000, 18 * 60_000, 24 * 60_000] {
        let first = frames(start as f64);
        hear(&live, &spot_speech, first, first + spot_frames);
    }
    tracker.update(&live, 0);
    let early = tracker.model.clone().expect("spots should lock");
    assert!(
        (single_segment(&early).shift_ms - spotted).abs() < 100.0,
        "spot lock {:?}",
        early.segments
    );

    // Playback from the start hears the other offset, which never agreed with the lock.
    let heard = play_speech.snapshot(0, play_speech.known_range().unwrap().1 + 1);
    let mut copied = 0;
    let mut position_ms = 0i64;
    while position_ms <= 10 * 60_000 {
        let horizon = heard.len().min(frames((position_ms + 60_000) as f64));
        while copied < horizon {
            if !heard[copied].is_nan() {
                live.record(copied as i64, heard[copied]);
            }
            copied += 1;
        }
        tracker.update(&live, position_ms);
        position_ms += 8_000;
    }
    let model = tracker.model.expect("model");
    // Replaced, not split: the wrong offset must not survive for the start of the film.
    single_segment(&model);
    let delay_ms = model.delay_us_at(5 * 60_000_000) as f64 / 1_000.0;
    assert!((delay_ms - played).abs() < 100.0, "delay {delay_ms}");
}

#[test]
fn rate_of_another_family_scoring_alike_waits_unless_line_starts_settle_it() {
    let cues = synthetic_cues(&mut KotlinRandom::new(71), 30 * 60_000);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let timeline = speech_for(&cues, 1.0, 1_200.0, &mut KotlinRandom::new(72));
    let segments = timeline.segments(0, Some(frames(4.0 * 60_000.0)), DEFAULT_JOIN_GAP_FRAMES, None);
    let known = known_frames(&segments);
    let speech = prepare(&segments, 60_000.0);
    let unit = speech.estimate(&track, &[1.0], None, None).expect("unit");

    // The PAL rates score far lower here: no change to the lock.
    let rival = AudioSyncTracker::rival_rate(&speech, &track, &unit, &SubtitleAudioAligner::CANDIDATE_SCALES)
        .expect("rival");
    assert!(rival.scale > 1.02 || rival.scale < 0.98, "rival {rival:?}");
    assert!(
        AudioSyncTracker::is_lockable(&unit, &segments, known, &track, Some(&rival)),
        "unit {unit:?} rival {rival:?}"
    );
    // Another rate scoring as well on overlap, line starts clearly preferring this one: locks.
    let tied_pal = Estimate {
        peak: unit.peak,
        ..rival
    };
    assert!(AudioSyncTracker::is_lockable(
        &unit,
        &segments,
        known,
        &track,
        Some(&tied_pal)
    ));
    // A tie that line starts can't settle either (they score the same at both rates): waits.
    let tied_alike = Estimate {
        peak: unit.peak + 0.01,
        ..unit.clone()
    };
    assert!(!AudioSyncTracker::is_lockable(
        &unit,
        &segments,
        known,
        &track,
        Some(&tied_alike)
    ));
}

/// Dense dialogue scores alike at offsets a few seconds apart; where the lines start settles it.
/// Fix review REV-03: the line starts, not the coverage of the whole lines, are matched.
#[test]
fn line_starts_settle_an_ambiguous_offset() {
    let spoken = dense_cues(&mut KotlinRandom::new(10_001), 6 * 60_000);
    let shift = -2_000.0;
    let audio = speech_for(&spoken, 1.0, shift, &mut KotlinRandom::new(20_001));
    let heard = SpeechTimeline::new();
    hear(&heard, &audio, 0, frames(180_000.0));
    // The playhead in the middle: the local window covers everything heard, and one stretch of
    // audio has no joint search, so only the whole-file checks can lock.
    let file = thinned(&spoken, &mut KotlinRandom::new(30_001));
    let mut tracker = AudioSyncTracker::new(SubtitleSpeechTrack::from_cues(&file));
    let outcome = tracker.update(&heard, 120_000);
    let Outcome::Locked(model, estimate) = outcome else {
        panic!(
            "line starts should settle it: {outcome:?} ({})",
            tracker.waiting_reason
        );
    };
    assert!(
        estimate.separation < ACCEPT_SEPARATION,
        "the overlap alone is ambiguous here: {estimate:?}"
    );
    assert!(
        (single_segment(&model).shift_ms - shift).abs() < 400.0,
        "{estimate:?}"
    );

    // Another film's dialogue stays unlocked.
    let other = thinned(
        &dense_cues(&mut KotlinRandom::new(40_001), 6 * 60_000),
        &mut KotlinRandom::new(50_001),
    );
    let mut tracker = AudioSyncTracker::new(SubtitleSpeechTrack::from_cues(&other));
    tracker.update(&heard, 120_000);
    assert_eq!(tracker.model, None);
}

/// Another frame rate overlapping as well as the right one: the line starts tell them apart.
#[test]
fn line_starts_settle_a_tie_between_frame_rates() {
    let spoken = dense_cues(&mut KotlinRandom::new(10_161), 6 * 60_000);
    let audio = speech_for(&spoken, 1.0, 1_800.0, &mut KotlinRandom::new(20_161));
    let track = SubtitleSpeechTrack::from_cues(&thinned(&spoken, &mut KotlinRandom::new(30_161)));
    let segments = audio.segments(0, Some(frames(240_000.0)), DEFAULT_JOIN_GAP_FRAMES, None);
    let known = known_frames(&segments);
    let speech = prepare(&segments, 60_000.0);
    let scales = SubtitleAudioAligner::CANDIDATE_SCALES;
    let estimate = speech.estimate(&track, &scales, None, None).expect("estimate");
    assert!(
        estimate.scale == 1.0 && estimate.separation >= ACCEPT_SEPARATION,
        "the offset is not in doubt here: {estimate:?}"
    );
    let rival = AudioSyncTracker::rival_rate(&speech, &track, &estimate, &scales).expect("rival");
    let tied = Estimate {
        peak: estimate.peak,
        ..rival
    };
    assert!(
        AudioSyncTracker::is_lockable(&estimate, &segments, known, &track, Some(&tied)),
        "{:?}",
        AudioSyncTracker::lock_blocker(&estimate, &segments, known, &track, Some(&tied))
    );
}

#[test]
fn sparse_dialogue_needs_consistent_starts_before_confirming_a_pal_conversion() {
    let scale = 25.0 / 23.976;
    let shift = 1_600.0;
    let scenes = [60_000i64, 590_000, 1_410_000];
    let mut random = KotlinRandom::new(5231);
    let mut cues = Vec::new();
    for scene in scenes {
        for i in 0..4 {
            let start = scene + i * 10_000 + random.next_long_bound(5_000);
            cues.push((
                start,
                start + 1_500 + random.next_long_bound(1_500),
                "line".to_string(),
            ));
        }
    }
    let speech = speech_for(&cues, scale, shift, &mut KotlinRandom::new(5232));
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let mut tracker = AudioSyncTracker::new(track);
    let heard = SpeechTimeline::new();
    for scene in scenes {
        let first = ((scene as f64 * scale - 5_000.0) / FRAME_DURATION_MS) as usize;
        hear(&heard, &speech, first, first + frames(60_000.0));
        tracker.update(&heard, 0);
        if scene != scenes[2] {
            assert!(tracker.model.is_none());
        }
    }
    let model = tracker.model.expect("model");
    let segment = single_segment(&model);
    assert_eq!(segment.scale, scale);
    assert!((segment.shift_ms - shift).abs() < 150.0);
}

#[test]
fn silent_opening_with_spotted_dialogue_restores_separation_and_locks() {
    // 90 s silent opening plus three dense dialogue spots: global centering turns the
    // silent/speech contrast into a wide plateau across lags, while per-window centering removes
    // the between-segment mean difference and restores peak separation.
    let shift = 8_500.0;
    let spot_starts = [15 * 60_000i64, 40 * 60_000, 65 * 60_000];
    let cues: Cues = dense_cues(&mut KotlinRandom::new(801), 75 * 60_000)
        .into_iter()
        .filter(|(start, _, _)| *start >= 5 * 60_000)
        .collect();
    let speech = speech_for(&cues, 1.0, shift, &mut KotlinRandom::new(802));
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let heard = SpeechTimeline::new();
    for frame in 0..frames(90_000.0) {
        heard.record(frame as i64, 0.02);
    }
    let spot_frames = frames(30_000.0);
    for start in spot_starts {
        let first = frames(start as f64);
        hear(&heard, &speech, first, first + spot_frames);
    }
    let segments = heard.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, Some(MAX_ANALYSIS_FRAMES));
    let scales = SubtitleAudioAligner::CANDIDATE_SCALES;
    let global = prepare(&segments, 60_000.0)
        .estimate(&track, &scales, None, None)
        .expect("global");
    let within = SubtitleAudioAligner::prepare_centered(
        &segments,
        -60_000.0,
        60_000.0,
        SubtitleAudioAligner::DETECTOR_BIAS_MS,
        true,
    )
    .expect("within")
    .estimate(&track, &scales, None, None)
    .expect("within estimate");
    assert!(
        within.separation > global.separation,
        "within separation {} should exceed global {}",
        within.separation,
        global.separation
    );
    let mut tracker = AudioSyncTracker::new(track);
    tracker.update(&heard, 90_000);
    let locked = tracker
        .model
        .expect("within-window + speech-balanced halves should lock");
    let segment = single_segment(&locked);
    assert_eq!(segment.scale, 1.0);
    assert!(
        (segment.shift_ms - shift).abs() < 150.0,
        "shift {}",
        segment.shift_ms
    );
}

#[test]
fn single_speech_rich_segment_cannot_self_confirm_via_speech_balanced_halves() {
    // Only one 30 s spot contains speech while the other three stretches are silent. Splitting
    // inside that single scene would let one coincidence confirm itself.
    let shift = 3_200.0;
    let cues: Cues = synthetic_cues(&mut KotlinRandom::new(901), 30 * 60_000)
        .into_iter()
        .filter(|(start, _, _)| (10 * 60_000..=25 * 60_000).contains(start))
        .collect();
    let speech = speech_for(&cues, 1.0, shift, &mut KotlinRandom::new(902));
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let heard = SpeechTimeline::new();
    for frame in 0..frames(90_000.0) {
        heard.record(frame as i64, 0.01);
    }
    let spot_frames = frames(30_000.0);
    for silent_start in [5 * 60_000, 25 * 60_000] {
        let first = frames(f64::from(silent_start));
        for i in 0..spot_frames {
            heard.record((first + i) as i64, 0.01);
        }
    }
    let active_first = frames(15.0 * 60_000.0);
    hear(&heard, &speech, active_first, active_first + spot_frames);
    let segments = heard.segments(0, None, DEFAULT_JOIN_GAP_FRAMES, Some(MAX_ANALYSIS_FRAMES));
    let known = known_frames(&segments);
    let estimate = prepare(&segments, 60_000.0)
        .estimate(&track, &[1.0], None, None)
        .expect("estimate");
    assert!(
        !AudioSyncTracker::is_lockable(&estimate, &segments, known, &track, None),
        "single active segment must not lock"
    );
}

#[test]
fn refine_does_not_jump_more_than_one_second_onto_adjacent_line() {
    let cues = synthetic_cues(&mut KotlinRandom::new(951), 10 * 60_000);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let initial_shift = 0.0;
    let moved_shift = 1_250.0;
    let initial = speech_for(&cues, 1.0, initial_shift, &mut KotlinRandom::new(952));
    let moved = speech_for(&cues, 1.0, moved_shift, &mut KotlinRandom::new(953));
    let live = SpeechTimeline::new();
    let lock_frames = frames(3.0 * 60_000.0);
    hear(&live, &initial, 0, lock_frames);
    let mut tracker = AudioSyncTracker::new(track);
    tracker.update(&live, 3 * 60_000);
    let locked = tracker.model.clone().expect("initial audio should lock");
    assert!((single_segment(&locked).shift_ms - initial_shift).abs() < 120.0);

    // Replace with audio shifted by 1.25 s (inside REFINE_RANGE_MS=1.5 s but beyond 1 s).
    let shifted = SpeechTimeline::new();
    hear(&shifted, &moved, 0, lock_frames);
    let outcome = tracker.update(&shifted, 3 * 60_000);
    assert!(
        !matches!(outcome, Outcome::Refined(..)),
        "refine must not jump > 1 s (outcome={outcome:?})"
    );
}

#[test]
fn weak_distant_overlap_needs_actual_speech_starts_even_when_the_halves_agree() {
    let cues = synthetic_cues(&mut KotlinRandom::new(188), 8 * 60_000);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let full = speech_for(&cues, 1.0, 40_000.0, &mut KotlinRandom::new(189));
    let heard = all_segments(&full);
    let estimate = Estimate {
        peak: 0.50,
        ..estimate_all(&full, &cues).expect("estimate")
    };
    let known = known_frames(&heard);
    assert!(AudioSyncTracker::is_lockable(
        &estimate, &heard, known, &track, None
    ));

    // Affine rescaling preserves normalized overlap and both offsets, but removes the distinct
    // speech attacks needed to justify a large delay.
    let flat: Vec<SpeechSegment> = heard
        .iter()
        .map(|part| SpeechSegment {
            from_frame: part.from_frame,
            probabilities: part.probabilities.iter().map(|p| 0.4 + 0.05 * p).collect(),
        })
        .collect();
    assert!(!AudioSyncTracker::is_lockable(
        &estimate, &flat, known, &track, None
    ));
}

#[test]
fn sparse_dialogue_can_confirm_the_chosen_file_or_an_alternative_after_more_scenes_arrive() {
    // Each sampled scene contains five lines, below the ordinary twenty-line minimum even after
    // all three scenes. The fourth scene stays unheard.
    let starts = [0usize, 40_000, 95_000, 130_000];
    let mut random = KotlinRandom::new(185);
    let mut cues = Vec::new();
    for frame in starts {
        for line in 0..5i64 {
            let t = frame as i64 * 32 + 3_000 + line * 10_000 + random.next_long_bound(4_000);
            cues.push((t, t + 2_500, format!("line {line}")));
        }
    }
    let full = speech_for(&cues, 1.0, 2_000.0, &mut KotlinRandom::new(186));
    let heard = SpeechTimeline::new();
    let mut tracker = AudioSyncTracker::new(SubtitleSpeechTrack::from_cues(&cues));
    let pool = SubtitleCandidatePool::new(SubtitleSpeechTrack::from_cues(&synthetic_cues(
        &mut KotlinRandom::new(187),
        90 * 60_000,
    )));
    assert!(pool.add_candidate("matching", &cues));
    for &frame in &starts[..3] {
        hear(&heard, &full, frame, frame + 1_875);
    }
    let result = tracker.update(&heard, 0);
    let Outcome::Locked(model, estimate) = result else {
        panic!("sparse match: {result:?}");
    };
    assert_eq!(Some(&estimate), tracker.last_estimate.as_ref());
    assert_eq!(estimate.scale, 1.0);
    assert!((estimate.shift_ms - 2_000.0).abs() < 150.0);
    let winner = pool.update(&heard, None, 0).expect("winner");
    assert_eq!(winner.key, "matching");
    assert_eq!(model.segments, winner.model.segments);
}

fn distant_scenes(audio: &SpeechTimeline) -> Vec<SpeechSegment> {
    [2_000usize, 63_000, 140_000]
        .iter()
        .map(|&first| SpeechSegment {
            from_frame: first,
            probabilities: audio.snapshot(first, first + 1_875),
        })
        .collect()
}

#[test]
fn speech_and_line_starts_recover_rate_and_delay_across_distant_scenes() {
    let cues = synthetic_cues(&mut KotlinRandom::new(180), 90 * 60_000);
    let scale = 25.0 / 23.976;
    let shift = -14_200.0;
    let audio = speech_for(&cues, scale, shift, &mut KotlinRandom::new(181));
    let segments = distant_scenes(&audio);
    let speech = prepare(&segments, 60_000.0);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let fit = AudioSyncTracker::joint_lock(&speech, &segments, &track).expect("fit");
    assert_eq!(fit.scale, scale);
    assert!(
        (fit.shift_ms - shift).abs() < 120.0,
        "unexpected shift {}",
        fit.shift_ms
    );

    let other = SubtitleSpeechTrack::from_cues(&synthetic_cues(&mut KotlinRandom::new(182), 90 * 60_000));
    let shared = AudioSyncTracker::prepare_joint_starts(&segments).expect("shared");
    assert_eq!(
        Some(fit),
        AudioSyncTracker::joint_lock_prepared(&speech, &shared, &track)
    );
    assert_eq!(
        None,
        AudioSyncTracker::joint_lock_prepared(&speech, &shared, &other)
    );
    assert_eq!(
        Some(fit),
        AudioSyncTracker::joint_lock_prepared(&speech, &shared, &track)
    );
    let early = &segments[..2];
    let partial = prepare(early, 60_000.0);
    assert_eq!(None, AudioSyncTracker::joint_lock(&partial, early, &track));
}

#[test]
fn joint_search_leaves_small_rate_drift_with_large_offsets_to_the_ordinary_tracker() {
    let cues = synthetic_cues(&mut KotlinRandom::new(180), 90 * 60_000);
    let scale = 23.976 / 24.0;
    let audio = speech_for(&cues, scale, 20_000.0, &mut KotlinRandom::new(181));
    let segments = distant_scenes(&audio);
    let speech = prepare(&segments, 60_000.0);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let starts = AudioSyncTracker::prepare_joint_starts(&segments).expect("starts");
    assert_eq!(
        speech.joint_match(&track, &starts, false).expect("match").scale,
        scale
    );
    assert_eq!(
        None,
        AudioSyncTracker::joint_lock_prepared(&speech, &starts, &track)
    );
}

#[test]
fn a_strong_match_confined_to_one_scene_cannot_confirm_the_whole_file() {
    let cues = synthetic_cues(&mut KotlinRandom::new(183), 30 * 60_000);
    let audio = speech_for(&cues, 1.0, 4_000.0, &mut KotlinRandom::new(184));
    let segments = [
        SpeechSegment {
            from_frame: 0,
            probabilities: audio.snapshot(0, 4_000),
        },
        SpeechSegment {
            from_frame: 40_000,
            probabilities: vec![0.0; 1_000],
        },
    ];
    let speech = prepare(&segments, 60_000.0);
    assert_eq!(
        None,
        AudioSyncTracker::joint_lock(&speech, &segments, &SubtitleSpeechTrack::from_cues(&cues))
    );
}

#[test]
fn repeated_dialogue_with_several_equally_good_offsets_does_not_confirm() {
    let cues: Cues = (0..1_000)
        .map(|i| (i * 4_000, i * 4_000 + 1_600, "repeat".to_string()))
        .collect();
    let segments: Vec<SpeechSegment> = [5_000usize, 41_000, 85_000]
        .iter()
        .map(|&first| SpeechSegment {
            from_frame: first,
            probabilities: (0..1_875)
                .map(|i| if (6..=55).contains(&(i % 125)) { 1.0 } else { 0.0 })
                .collect(),
        })
        .collect();
    let speech = prepare(&segments, 60_000.0);
    assert_eq!(
        None,
        AudioSyncTracker::joint_lock(&speech, &segments, &SubtitleSpeechTrack::from_cues(&cues))
    );
}

#[test]
fn batched_scales_match_direct_scoring_across_sparse_and_fragmented_gaps() {
    let cues = synthetic_cues(&mut KotlinRandom::new(91), 5 * 60_000);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let audio = speech_for(&cues, 1.0, 700.0, &mut KotlinRandom::new(92));
    let scales = SubtitleAudioAligner::CANDIDATE_SCALES;
    for gap_count in [0, 1, 7, 8, 15] {
        let mut p = audio.snapshot(0, 6_000);
        for i in 0..gap_count {
            p[100 + i * 350..130 + i * 350].fill(f32::NAN);
        }
        let segments = [SpeechSegment {
            from_frame: 0,
            probabilities: p,
        }];
        let wide = prepare(&segments, 60_000.0);
        let narrow = prepare(&segments, 2_000.0);
        let expected = narrow.estimate(&track, &scales, None, None).expect("expected");
        let actual = wide
            .estimate(&track, &scales, Some(-2_000.0), Some(2_000.0))
            .expect("actual");
        assert_eq!(expected.scale, actual.scale, "{gap_count} gaps");
        assert!(
            (expected.shift_ms - actual.shift_ms).abs() < 1e-6,
            "{gap_count} gaps"
        );
        assert!((expected.peak - actual.peak).abs() < 1e-9, "{gap_count} gaps");
        assert!(
            (expected.separation - actual.separation).abs() < 1e-9,
            "{gap_count} gaps"
        );
    }
}

#[test]
fn short_spot_edges_match_direct_scoring_across_all_rates_and_both_ends_of_the_search() {
    let cues = synthetic_cues(&mut KotlinRandom::new(55), 12 * 60_000);
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let mut random = KotlinRandom::new(56);
    let segments: Vec<SpeechSegment> = [938usize, 2_048, 2_049]
        .iter()
        .enumerate()
        .map(|(index, &length)| {
            let mut audio: Vec<f32> = (0..length).map(|_| random.next_float()).collect();
            if index == 1 {
                audio[..7].fill(f32::NAN);
                audio[35..40].fill(f32::NAN);
                audio[length - 13..].fill(f32::NAN);
            }
            SpeechSegment {
                from_frame: 3_000 + 5_000 * index,
                probabilities: audio,
            }
        })
        .collect();
    // Mix direct edge sums and FFTs, then compare against the independent interval path.
    let wide = prepare(&segments, 60_000.0);
    for start in [-60_000.0, -2_000.0, 56_000.0] {
        let end = start + 4_000.0;
        let narrow =
            SubtitleAudioAligner::prepare(&segments, start, end, SubtitleAudioAligner::DETECTOR_BIAS_MS)
                .expect("narrow");
        for scale in SubtitleAudioAligner::CANDIDATE_SCALES {
            let expected = narrow.estimate(&track, &[scale], None, None).expect("expected");
            let actual = wide
                .estimate(&track, &[scale], Some(start), Some(end))
                .expect("actual");
            assert!(
                (expected.shift_ms - actual.shift_ms).abs() < 1e-6,
                "{start} {scale}"
            );
            assert!((expected.peak - actual.peak).abs() < 1e-9, "{start} {scale}");
            assert!(
                (expected.separation - actual.separation).abs() < 1e-9,
                "{start} {scale}"
            );
            assert_eq!(expected.at_search_edge, actual.at_search_edge);
        }
    }
}

#[test]
fn fallback_keeps_raw_scores_and_uses_the_current_files_line_starts() {
    let mut random = KotlinRandom::new(523);
    let cues: Cues = (0..80)
        .map(|i| {
            let start = i * 2_500 + random.next_long_bound(800);
            (
                start,
                start + 600 + random.next_long_bound(900),
                "dialogue".to_string(),
            )
        })
        .collect();
    let track = SubtitleSpeechTrack::from_cues(&cues);
    let other = SubtitleSpeechTrack::from_cues(
        &cues
            .iter()
            .map(|(a, b, text)| (a + 10_000, b + 10_000, text.clone()))
            .collect::<Vec<_>>(),
    );
    let frame = FRAME_DURATION_MS;
    let shift = 1_500.0;
    let mut samples = vec![0.02f32; (205_000.0 / frame) as usize];
    for (&start, &end) in track.starts_ms.iter().zip(&track.ends_ms) {
        let from = ((start as f64 + shift + SubtitleAudioAligner::DETECTOR_BIAS_MS) / frame) as usize;
        let until = from + ((end - start) as f64 / frame) as usize;
        samples[from..until].fill(0.9);
    }
    let segments = [SpeechSegment {
        from_frame: 0,
        probabilities: samples,
    }];
    let speech = prepare(&segments, 60_000.0);
    let rises = SubtitleAudioAligner::smooth_starts(&segments);
    let prepared = prepare(&rises, 60_000.0);
    let starts = JointStarts { rises, prepared };
    let raw = speech.joint_match(&track, &starts, false).expect("raw");
    let first = speech.joint_match(&track, &starts, true).expect("first");
    let second = speech.joint_match(&other, &starts, true).expect("second");
    assert!((first.shift_ms - shift).abs() < 150.0);
    assert!((second.shift_ms - (shift - 10_000.0)).abs() < 150.0);
    assert_eq!(Some(raw), speech.joint_match(&track, &starts, false));
}

#[test]
fn projected_coverage_merges_overlapping_lines_and_accounts_for_rate_and_offset() {
    let lines = [
        (0i64, 3_000i64, "a"),
        (2_000, 4_000, "b"),
        (40_000, 43_000, "c"),
        (90_000, 91_000, "d"),
    ];
    let owned = |map: fn(i64) -> i64| -> Cues {
        lines
            .iter()
            .map(|(a, b, text)| (map(*a), map(*b), (*text).to_string()))
            .collect()
    };
    let target = SubtitleSpeechTrack::from_cues(&owned(|t| t));
    let translated = SubtitleSpeechTrack::from_cues(&owned(|t| (t + 5_000) * 24 / 25));
    let original = JointMatch {
        scale: 1.0,
        shift_ms: 0.0,
        overlap: 0.0,
        onset: 0.0,
        margin: 0.0,
        family_margin: 0.0,
        overlap_loss: 0.0,
        onset_loss: 0.0,
    };
    let corrected = JointMatch {
        scale: 25.0 / 24.0,
        shift_ms: -5_000.0,
        ..original
    };
    let agreement = SubtitleCandidatePool::agreement;
    assert!((agreement(&target, &original, &translated, &corrected) - 1.0).abs() < 1e-8);
    assert!(agreement(&target, &original, &translated, &original) < 0.2);
    let continuous = SubtitleSpeechTrack::from_cues(&[(0, 100_000, "a".to_string())]);
    assert_eq!(agreement(&target, &original, &continuous, &original), 0.0);
    let empty = SubtitleSpeechTrack::from_cues(&[]);
    assert_eq!(agreement(&target, &original, &empty, &original), 0.0);
}
