//! `PartySync` (`PartySync.kt`): expected timeline, drift correction, coordinator and
//! behind/waiting rules.

use std::collections::BTreeSet;

use crate::models::{ActiveParty, PartyAction, PartyMemberStatus, PartyPlayback};

#[derive(Debug, Clone, PartialEq)]
pub enum PartyCorrection {
    InSync,
    Seek { position_ms: i64 },
    Nudge { rate: f32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnSeek {
    Behind { position_ms: i64 },
    CatchUp,
    Blocked,
}

pub struct PartySync;

impl PartySync {
    pub const NUDGE_START_MS: i64 = 250;
    pub const NUDGE_STOP_MS: i64 = 80;
    pub const SEEK_THRESHOLD_MS: i64 = 1_500;
    pub const PAUSED_TOLERANCE_MS: i64 = 500;
    pub const NUDGE_FACTOR: f32 = 0.05;
    pub const SEEK_NOTICE_MS: i64 = 2_000;
    pub const REJOIN_GAP_MS: i64 = 2_000;
    pub const BEHIND_STEP_MS: i64 = 5_000;

    pub fn expected_position_ms(playback: &PartyPlayback, now_ms: i64, duration_ms: i64) -> i64 {
        let position = if playback.paused {
            playback.position_ms
        } else {
            let elapsed = (now_ms - playback.at).max(0);
            // `PartySync.kt:31-32`: Kotlin `Long * Float` computes in Float (f32) before
            // `.toLong()`; keep f32 rounding for long elapsed spans.
            playback.position_ms + ((elapsed as f32) * playback.rate) as i64
        };
        let clamped = position.max(0);
        if duration_ms > 0 {
            clamped.min(duration_ms)
        } else {
            clamped
        }
    }

    /// `isNewer`: higher sequence wins; equal sequence breaks on member id lexicographically.
    pub fn is_newer(candidate: &PartyPlayback, current: Option<&PartyPlayback>) -> bool {
        let Some(current) = current else {
            return true;
        };
        if candidate.seq != current.seq {
            return candidate.seq > current.seq;
        }
        candidate.member_id.as_deref().unwrap_or("") > current.member_id.as_deref().unwrap_or("")
    }

    pub fn correction(
        local_position_ms: i64,
        expected_position_ms: i64,
        playback: &PartyPlayback,
        nudging: bool,
    ) -> PartyCorrection {
        let drift = local_position_ms - expected_position_ms;
        let distance = drift.abs();
        if playback.paused {
            return if distance > Self::PAUSED_TOLERANCE_MS {
                PartyCorrection::Seek {
                    position_ms: expected_position_ms,
                }
            } else {
                PartyCorrection::InSync
            };
        }
        let threshold = if nudging {
            Self::NUDGE_STOP_MS
        } else {
            Self::NUDGE_START_MS
        };
        if distance > Self::SEEK_THRESHOLD_MS {
            PartyCorrection::Seek {
                position_ms: expected_position_ms,
            }
        } else if distance > threshold {
            let factor = if drift > 0 {
                1.0 - Self::NUDGE_FACTOR
            } else {
                1.0 + Self::NUDGE_FACTOR
            };
            PartyCorrection::Nudge {
                rate: playback.rate * factor,
            }
        } else {
            PartyCorrection::InSync
        }
    }

    pub fn coordinator_id(party: &ActiveParty) -> Option<String> {
        let mut online: BTreeSet<&str> = party.presence.keys().map(String::as_str).collect();
        online.insert(party.member_id.as_str());
        let host = party.host_member_id.as_deref();
        if let Some(host) = host
            && online.contains(host)
        {
            return Some(host.to_owned());
        }
        if party.host_only {
            return host.map(str::to_owned);
        }
        party
            .members
            .iter()
            .find(|member| online.contains(member.id.as_str()))
            .map(|member| member.id.clone())
            .or_else(|| Some(party.member_id.clone()))
    }

    pub fn action_of(previous: Option<&PartyPlayback>, next: &PartyPlayback) -> Option<PartyAction> {
        let previous = previous?;
        if previous.waiting || next.waiting {
            return None;
        }
        if previous.media_key != next.media_key {
            return None;
        }
        if previous.paused != next.paused {
            return Some(if next.paused {
                PartyAction::Paused
            } else {
                PartyAction::Resumed
            });
        }
        if (previous.rate - next.rate).abs() > 0.01 {
            return Some(PartyAction::Speed);
        }
        let expected = Self::expected_position_ms(previous, next.at, 0);
        if (next.position_ms - expected).abs() > Self::SEEK_NOTICE_MS {
            return Some(PartyAction::Seeked);
        }
        None
    }

    pub fn own_seek(target_ms: i64, party_position_ms: i64, behind: bool) -> OwnSeek {
        if target_ms < party_position_ms - Self::REJOIN_GAP_MS {
            OwnSeek::Behind {
                position_ms: target_ms,
            }
        } else if behind {
            OwnSeek::CatchUp
        } else {
            OwnSeek::Blocked
        }
    }

    pub fn should_rejoin(gap_ms: i64, playing: bool) -> bool {
        playing && gap_ms <= Self::REJOIN_GAP_MS
    }

    pub fn reported_gap_ms(gap_ms: i64) -> i64 {
        (((gap_ms.max(0) + Self::BEHIND_STEP_MS / 2) / Self::BEHIND_STEP_MS) * Self::BEHIND_STEP_MS)
            .max(Self::BEHIND_STEP_MS)
    }

    pub fn waiting_member_ids(party: &ActiveParty, ignored: &BTreeSet<String>) -> Vec<String> {
        let media_key = party.media.key();
        party
            .presence
            .values()
            .filter(|presence| presence.media_key.as_deref() == Some(media_key.as_str()))
            .filter(|presence| {
                matches!(
                    presence.status,
                    PartyMemberStatus::Loading | PartyMemberStatus::Buffering
                )
            })
            .map(|presence| presence.member_id.clone())
            .filter(|id| !ignored.contains(id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;
    use crate::clock::PartyClock;
    use crate::code::{format_party_code, is_valid_party_code, normalize_party_code};
    use crate::models::{
        ActiveParty, PartyError, PartyMedia, PartyMember, PartyPlayback, PartyPresence, PartyPreview,
        PartySource, party_error_of,
    };

    fn playback(
        seq: u64,
        paused: bool,
        position_ms: i64,
        rate: f32,
        at: i64,
        member_id: &str,
        waiting: bool,
    ) -> PartyPlayback {
        PartyPlayback {
            seq,
            member_id: Some(member_id.into()),
            paused,
            position_ms,
            rate,
            at,
            media_key: None,
            waiting,
        }
    }

    fn base_playback() -> PartyPlayback {
        playback(1, false, 10_000, 1.0, 1_000_000, "a", false)
    }

    fn base_party(member_id: &str, host_member_id: &str, online: &[&str]) -> ActiveParty {
        let members = ["a", "b", "c"]
            .into_iter()
            .map(|id| PartyMember {
                id: id.into(),
                display_name: id.to_uppercase(),
                ..Default::default()
            })
            .collect();
        let presence = online
            .iter()
            .map(|id| {
                (
                    (*id).to_owned(),
                    PartyPresence {
                        member_id: (*id).to_owned(),
                        status: PartyMemberStatus::Ready,
                        media_key: None,
                        behind_ms: None,
                    },
                )
            })
            .collect();
        ActiveParty {
            id: "p".into(),
            code: "ABC234".into(),
            member_id: member_id.into(),
            host_member_id: Some(host_member_id.into()),
            members,
            presence,
            media: PartyMedia {
                kind: "movie".into(),
                meta_id: "tt1".into(),
                meta_type: "movie".into(),
                ..Default::default()
            },
            max_members: 3,
            connected: true,
            host_only: false,
            sharing: false,
        }
    }

    #[test]
    fn playing_timeline_advances_with_rate() {
        let state = playback(1, false, 10_000, 1.5, 1_000_000, "a", false);
        assert_eq!(PartySync::expected_position_ms(&state, 1_002_000, 0), 13_000);
    }

    #[test]
    fn paused_timeline_stays_put() {
        let state = playback(1, true, 10_000, 1.0, 1_000_000, "a", false);
        assert_eq!(PartySync::expected_position_ms(&state, 1_500_000, 0), 10_000);
    }

    #[test]
    fn expected_position_is_clamped_to_duration() {
        let state = playback(1, false, 99_000, 1.0, 1_000_000, "a", false);
        assert_eq!(
            PartySync::expected_position_ms(&state, 1_010_000, 100_000),
            100_000
        );
    }

    #[test]
    fn clock_skew_before_anchor_does_not_rewind() {
        let state = base_playback();
        assert_eq!(PartySync::expected_position_ms(&state, 999_000, 0), 10_000);
    }

    #[test]
    fn elapsed_times_rate_uses_f32_like_kotlin() {
        let state = PartyPlayback {
            seq: 1,
            member_id: Some("a".into()),
            paused: false,
            position_ms: 0,
            rate: 1.5,
            at: 0,
            media_key: None,
            waiting: false,
        };
        // > 2^24 ms: f32 rounds 16_777_217 to 16_777_216 before multiplying.
        assert_eq!(PartySync::expected_position_ms(&state, 16_777_217, 0), 25_165_824);
    }

    #[test]
    fn higher_sequence_wins() {
        assert!(PartySync::is_newer(
            &playback(3, false, 10_000, 1.0, 1_000_000, "a", false),
            Some(&playback(2, false, 10_000, 1.0, 1_000_000, "a", false))
        ));
        assert!(!PartySync::is_newer(
            &playback(2, false, 10_000, 1.0, 1_000_000, "a", false),
            Some(&playback(3, false, 10_000, 1.0, 1_000_000, "a", false))
        ));
        assert!(PartySync::is_newer(&base_playback(), None));
    }

    #[test]
    fn same_sequence_tie_breaks_on_member_so_everyone_agrees() {
        let first = playback(4, false, 10_000, 1.0, 1_000_000, "aaa", false);
        let second = playback(4, false, 10_000, 1.0, 1_000_000, "bbb", false);
        assert!(PartySync::is_newer(&second, Some(&first)));
        assert!(!PartySync::is_newer(&first, Some(&second)));
        assert!(!PartySync::is_newer(&first, Some(&first)));
    }

    #[test]
    fn small_drift_is_left_alone() {
        assert_eq!(
            PartySync::correction(10_200, 10_000, &base_playback(), false),
            PartyCorrection::InSync
        );
    }

    #[test]
    fn ahead_of_the_room_slows_down() {
        let PartyCorrection::Nudge { rate } = PartySync::correction(10_600, 10_000, &base_playback(), false)
        else {
            panic!("expected nudge");
        };
        assert!(rate < 1.0);
    }

    #[test]
    fn behind_the_room_speeds_up() {
        let PartyCorrection::Nudge { rate } = PartySync::correction(9_400, 10_000, &base_playback(), false)
        else {
            panic!("expected nudge");
        };
        assert!(rate > 1.0);
    }

    #[test]
    fn nudging_keeps_going_until_close_enough() {
        assert!(matches!(
            PartySync::correction(10_150, 10_000, &base_playback(), true),
            PartyCorrection::Nudge { .. }
        ));
        assert_eq!(
            PartySync::correction(10_050, 10_000, &base_playback(), true),
            PartyCorrection::InSync
        );
    }

    #[test]
    fn large_drift_seeks() {
        assert_eq!(
            PartySync::correction(4_000, 10_000, &base_playback(), false),
            PartyCorrection::Seek { position_ms: 10_000 }
        );
    }

    #[test]
    fn paused_room_only_seeks_when_noticeably_off() {
        let paused = playback(1, true, 10_000, 1.0, 1_000_000, "a", false);
        assert_eq!(
            PartySync::correction(10_300, 10_000, &paused, false),
            PartyCorrection::InSync
        );
        assert_eq!(
            PartySync::correction(12_000, 10_000, &paused, false),
            PartyCorrection::Seek { position_ms: 10_000 }
        );
    }

    #[test]
    fn host_coordinates_when_online() {
        let party = base_party("b", "a", &["a", "b"]);
        assert_eq!(PartySync::coordinator_id(&party), Some("a".into()));
    }

    #[test]
    fn oldest_online_member_coordinates_when_host_is_away() {
        let party = base_party("c", "a", &["b", "c"]);
        assert_eq!(PartySync::coordinator_id(&party), Some("b".into()));
    }

    #[test]
    fn host_only_keeps_coordination_with_host_when_host_is_away() {
        let mut party = base_party("c", "a", &["b", "c"]);
        party.host_only = true;
        assert_eq!(PartySync::coordinator_id(&party), Some("a".into()));
    }

    #[test]
    fn only_host_controls_in_host_only_party() {
        let party = base_party("b", "a", &["a", "b"]);
        assert!(party.can_control());
        let mut locked = party.clone();
        locked.host_only = true;
        assert!(!locked.can_control());
        locked.member_id = "a".into();
        assert!(locked.can_control());
    }

    #[test]
    fn action_detects_pause_and_resume() {
        let playing = playback(1, false, 10_000, 1.0, 1_000_000, "a", false);
        let paused = playback(2, true, 12_000, 1.0, 1_002_000, "a", false);
        assert_eq!(
            PartySync::action_of(Some(&playing), &paused),
            Some(PartyAction::Paused)
        );
        let resumed = playback(3, false, 12_000, 1.0, 1_002_000, "a", false);
        assert_eq!(
            PartySync::action_of(Some(&paused), &resumed),
            Some(PartyAction::Resumed)
        );
    }

    #[test]
    fn action_detects_seek_but_not_small_drift() {
        let playing = playback(1, false, 10_000, 1.0, 1_000_000, "a", false);
        let drifted = playback(2, false, 12_400, 1.0, 1_002_000, "a", false);
        let skipped = playback(2, false, 22_000, 1.0, 1_002_000, "a", false);
        assert_eq!(PartySync::action_of(Some(&playing), &drifted), None);
        assert_eq!(
            PartySync::action_of(Some(&playing), &skipped),
            Some(PartyAction::Seeked)
        );
    }

    #[test]
    fn action_detects_speed_change() {
        let playing = base_playback();
        let changed = playback(2, false, 10_000, 1.5, 1_000_500, "a", false);
        assert_eq!(
            PartySync::action_of(Some(&playing), &changed),
            Some(PartyAction::Speed)
        );
    }

    #[test]
    fn action_ignores_waiting_and_first_state() {
        let playing = base_playback();
        let waiting = playback(2, true, 10_000, 1.0, 1_000_500, "a", true);
        assert_eq!(PartySync::action_of(None, &playing), None);
        assert_eq!(PartySync::action_of(Some(&playing), &waiting), None);
        let resumed = playback(3, false, 10_000, 1.0, 1_001_000, "a", false);
        assert_eq!(PartySync::action_of(Some(&waiting), &resumed), None);
    }

    #[test]
    fn waiting_ignores_other_titles_and_skipped_members() {
        let media = PartyMedia {
            kind: "movie".into(),
            meta_id: "tt1".into(),
            meta_type: "movie".into(),
            ..Default::default()
        };
        let mut party = base_party("a", "a", &[]);
        party.media = media.clone();
        party.presence = [
            (
                "a".to_owned(),
                PartyPresence {
                    member_id: "a".into(),
                    status: PartyMemberStatus::Ready,
                    media_key: Some(media.key()),
                    behind_ms: None,
                },
            ),
            (
                "b".to_owned(),
                PartyPresence {
                    member_id: "b".into(),
                    status: PartyMemberStatus::Buffering,
                    media_key: Some(media.key()),
                    behind_ms: None,
                },
            ),
            (
                "c".to_owned(),
                PartyPresence {
                    member_id: "c".into(),
                    status: PartyMemberStatus::Loading,
                    media_key: Some("movie|tt2||".into()),
                    behind_ms: None,
                },
            ),
            (
                "d".to_owned(),
                PartyPresence {
                    member_id: "d".into(),
                    status: PartyMemberStatus::Loading,
                    media_key: Some(media.key()),
                    behind_ms: None,
                },
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            PartySync::waiting_member_ids(&party, &BTreeSet::new()),
            vec!["b".to_owned(), "d".to_owned()]
        );
        let ignored = BTreeSet::from(["d".to_owned()]);
        assert_eq!(
            PartySync::waiting_member_ids(&party, &ignored),
            vec!["b".to_owned()]
        );
    }

    #[test]
    fn clock_uses_the_fastest_sample() {
        let time = Arc::new(AtomicI64::new(0));
        let clock_time = Arc::clone(&time);
        let mut clock = PartyClock::new(move || clock_time.load(Ordering::SeqCst), || 0);
        let slow = clock.mark();
        time.fetch_add(400, Ordering::SeqCst);
        clock.add_sample(5_000_000, slow);
        assert_eq!(clock.now_ms(), 5_000_200);

        let fast = clock.mark();
        time.fetch_add(40, Ordering::SeqCst);
        clock.add_sample(5_000_500, fast);
        assert_eq!(clock.now_ms(), 5_000_520);

        let slower = clock.mark();
        time.fetch_add(900, Ordering::SeqCst);
        clock.add_sample(9_999_999, slower);
        assert_eq!(clock.now_ms(), 5_001_420);
    }

    #[test]
    fn clock_falls_back_to_wall_time_until_synced() {
        let clock = PartyClock::new(|| 0, || 42);
        assert!(!clock.is_synced());
        assert_eq!(clock.now_ms(), 42);
    }

    #[test]
    fn codes_are_normalized_and_formatted() {
        assert_eq!(normalize_party_code(" abc-234 "), "ABC234");
        assert!(is_valid_party_code("abc 234"));
        assert!(!is_valid_party_code("ABC10"));
        assert_eq!(format_party_code("abc234"), "ABC 234");
    }

    #[test]
    fn media_key_ignores_source_details() {
        let first = PartyMedia {
            kind: "series".into(),
            meta_id: "tt9".into(),
            meta_type: "series".into(),
            season: Some(1),
            episode: Some(2),
            source: Some(PartySource {
                info_hash: Some("x".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut second = first.clone();
        second.source = Some(PartySource {
            info_hash: Some("y".into()),
            ..Default::default()
        });
        second.title = "Other".into();
        assert_eq!(first.key(), second.key());
        let mut third = first.clone();
        third.episode = Some(3);
        assert_ne!(first.key(), third.key());
    }

    #[test]
    fn rewinding_falls_behind_the_party() {
        assert_eq!(
            PartySync::own_seek(50_000, 60_000, false),
            OwnSeek::Behind { position_ms: 50_000 }
        );
        assert_eq!(
            PartySync::own_seek(55_000, 60_000, true),
            OwnSeek::Behind { position_ms: 55_000 }
        );
    }

    #[test]
    fn reaching_the_party_catches_up() {
        assert_eq!(PartySync::own_seek(59_000, 60_000, true), OwnSeek::CatchUp);
        assert_eq!(PartySync::own_seek(90_000, 60_000, true), OwnSeek::CatchUp);
    }

    #[test]
    fn skipping_ahead_while_in_sync_is_blocked() {
        assert_eq!(PartySync::own_seek(70_000, 60_000, false), OwnSeek::Blocked);
    }

    #[test]
    fn rejoins_only_while_playing_and_close() {
        assert!(PartySync::should_rejoin(1_500, true));
        assert!(PartySync::should_rejoin(-4_000, true));
        assert!(!PartySync::should_rejoin(1_500, false));
        assert!(!PartySync::should_rejoin(10_000, true));
    }

    #[test]
    fn reported_gap_rounds_to_steps() {
        assert_eq!(PartySync::reported_gap_ms(1_200), 5_000);
        assert_eq!(PartySync::reported_gap_ms(8_000), 10_000);
        assert_eq!(PartySync::reported_gap_ms(81_900), 80_000);
    }

    #[test]
    fn members_behind_never_hold_up_the_party() {
        let media = PartyMedia {
            kind: "movie".into(),
            meta_id: "tt1".into(),
            meta_type: "movie".into(),
            ..Default::default()
        };
        let mut party = base_party("a", "a", &[]);
        party.media = media.clone();
        party.presence = [
            (
                "b".to_owned(),
                PartyPresence {
                    member_id: "b".into(),
                    status: PartyMemberStatus::Behind,
                    media_key: Some(media.key()),
                    behind_ms: Some(30_000),
                },
            ),
            (
                "c".to_owned(),
                PartyPresence {
                    member_id: "c".into(),
                    status: PartyMemberStatus::Buffering,
                    media_key: Some(media.key()),
                    behind_ms: None,
                },
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            PartySync::waiting_member_ids(&party, &BTreeSet::new()),
            vec!["c".to_owned()]
        );
    }

    #[test]
    fn behind_presence_survives_the_wire() {
        let presence = PartyPresence {
            member_id: "b".into(),
            status: PartyMemberStatus::Behind,
            media_key: Some("movie|tt1||".into()),
            behind_ms: Some(15_000),
        };
        let encoded = serde_json::to_string(&presence).unwrap();
        let decoded: PartyPresence = serde_json::from_str(&encoded).unwrap();
        assert_eq!(presence, decoded);
    }

    #[test]
    fn previews_read_the_server_reply() {
        let raw = concat!(
            r##"{"host":{"id":"h","avatar_url":null,"avatar_color":"#48B461","display_name":"Aju"},"##,
            r##""media":{"type":"series","title":"Ted Lasso","season":1,"episode":6,"##,
            r##""description":"Richmond plays Everton.","meta_id":"tt10986410","##,
            r##""video_id":"tt10986410:1:6","meta_type":"series"},"members":1,"max_members":3}"##
        );
        let preview: PartyPreview = serde_json::from_str(raw).unwrap();
        let media = preview.media.as_ref().unwrap();
        assert_eq!(media.title, "Ted Lasso");
        assert_eq!(media.episode, Some(6));
        assert_eq!(media.description.as_deref(), Some("Richmond plays Everton."));
        assert_eq!(media.source, None);
        assert_eq!(
            preview.host,
            Some(PartyMember {
                id: "h".into(),
                display_name: "Aju".into(),
                avatar_url: None,
                avatar_color: Some("#48B461".into()),
            })
        );
        assert!(!preview.is_full());
        let mut full = preview.clone();
        full.members = 3;
        assert!(full.is_full());

        let missing: PartyPreview = serde_json::from_str(r#"{"error":"party_not_found"}"#).unwrap();
        assert_eq!(
            party_error_of(missing.error.as_deref()),
            Some(PartyError::NotFound)
        );
        assert_eq!(missing.media, None);
    }
}
