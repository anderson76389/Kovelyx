//! Player-side Watch Party sync loop (`PlayerScreenRuntimeParty.kt:355-523`).
//!
//! Keeps the player's playback aligned with the party timeline using the upstream timers and
//! `PartySync` tolerances. All time is injected (`now_ms` for the party clock, `mono_ms` for
//! monotonic delays) so the loop is fully testable and reusable by the desktop shell.

use crate::models::{ActiveParty, PartyMemberStatus, PartyPlayback};
use crate::sync::{PartyCorrection, PartySync};

pub const PARTY_TICK_MS: u64 = 250;
pub const PARTY_NOTICE_DURATION_MS: u64 = 3_000;
pub const PARTY_BUFFERING_REPORT_DELAY_MS: i64 = 1_000;
pub const PARTY_OUTSIDE_TOGGLE_DELAY_MS: i64 = 1_200;
pub const PARTY_SEEK_SETTLE_MS: i64 = 2_500;
pub const PARTY_CORRECTION_INTERVAL_MS: i64 = 500;
pub const PARTY_MAX_SEEK_LEAD_MS: i64 = 3_000;
pub const PARTY_BEHIND_DISPLAY_STEP_MS: i64 = 1_000;
pub const PARTY_DESCRIPTION_LIMIT: usize = 600;

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSyncSnapshot {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub paused: bool,
    pub loading: bool,
    pub ended: bool,
    pub speed: f32,
}

impl PlayerSyncSnapshot {
    pub fn is_playing(&self) -> bool {
        !self.paused && !self.loading && !self.ended
    }
}

#[derive(Debug, Clone)]
pub struct PlayerSyncInput<'a> {
    pub party: &'a ActiveParty,
    pub playback: Option<&'a PartyPlayback>,
    pub snapshot: PlayerSyncSnapshot,
    pub now_ms: i64,
    pub mono_ms: i64,
    pub away_from_playback: bool,
    pub error: bool,
    pub is_scrubbing: bool,
    pub initial_load_completed: bool,
    pub party_key: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayerSyncMessage {
    CaughtUp,
    HostOnlyLocked,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayerSyncAction {
    SetPaused(bool),
    SeekTo(i64),
    SetSpeed(f32),
    PublishPlayback {
        paused: bool,
        position_ms: i64,
        rate: f32,
    },
    SetLocalStatus {
        status: PartyMemberStatus,
        media_key: String,
        behind_ms: Option<i64>,
    },
    Message(PlayerSyncMessage),
}

pub struct PlayerSyncLoop {
    pub party_key: String,
    pub should_play: bool,
    pub party_behind: bool,
    pub party_behind_ms: Option<i64>,
    pub party_rate_nudge: Option<f32>,
    buffering_since: Option<i64>,
    mismatch_since: Option<i64>,
    last_seek: Option<i64>,
    last_correction: Option<i64>,
    last_seq: Option<(u64, Option<String>)>,
    last_status: Option<(PartyMemberStatus, String, Option<i64>)>,
    was_in_background: bool,
    published_initial: bool,
    seek_lead_ms: i64,
    measure_seek_lead: bool,
    was_behind: bool,
}

impl PlayerSyncLoop {
    pub fn new(party_key: impl Into<String>, should_play: bool) -> Self {
        Self {
            party_key: party_key.into(),
            should_play,
            party_behind: false,
            party_behind_ms: None,
            party_rate_nudge: None,
            buffering_since: None,
            mismatch_since: None,
            last_seek: None,
            last_correction: None,
            last_seq: None,
            last_status: None,
            was_in_background: false,
            published_initial: false,
            seek_lead_ms: 0,
            measure_seek_lead: false,
            was_behind: false,
        }
    }

    /// Restarts the timer/tracking state for a new party session (keeping local flags reset).
    pub fn reset(&mut self, party_key: impl Into<String>, should_play: bool) {
        *self = Self::new(party_key, should_play);
    }

    pub fn catch_up(&mut self) {
        self.party_behind = false;
        self.party_behind_ms = None;
    }

    /// User paused locally while party-synced (upstream `toggleOwnPlayback`).
    pub fn pause_for_behind(&mut self) -> Vec<PlayerSyncAction> {
        self.party_behind = true;
        self.should_play = false;
        vec![PlayerSyncAction::SetPaused(true)]
    }

    fn clear_nudge(&mut self, base_rate: f32) -> Vec<PlayerSyncAction> {
        if self.party_rate_nudge.take().is_some() {
            vec![PlayerSyncAction::SetSpeed(base_rate)]
        } else {
            Vec::new()
        }
    }

    fn apply_party_paused(&mut self, paused: bool, force: bool, actions: &mut Vec<PlayerSyncAction>) {
        if !force && self.should_play == !paused {
            return;
        }
        self.should_play = !paused;
        actions.push(PlayerSyncAction::SetPaused(paused));
    }

    pub fn tick(&mut self, input: &PlayerSyncInput<'_>) -> Vec<PlayerSyncAction> {
        let mut actions = Vec::new();
        let party = input.party;
        let snapshot = &input.snapshot;
        let mono = input.mono_ms;
        let resumed_from_background = self.was_in_background && !input.away_from_playback;
        self.was_in_background = input.away_from_playback;
        if resumed_from_background {
            self.last_seq = None;
        }
        let behind_gap = input
            .playback
            .filter(|_| self.party_behind && party.media.key() == self.party_key)
            .map(|playback| {
                PartySync::expected_position_ms(playback, input.now_ms, snapshot.duration_ms)
                    - snapshot.position_ms
            });
        let status = if input.error || input.away_from_playback {
            PartyMemberStatus::Browsing
        } else if behind_gap.is_some() {
            PartyMemberStatus::Behind
        } else if !input.initial_load_completed {
            PartyMemberStatus::Loading
        } else if snapshot.loading && !snapshot.ended {
            let since = *self.buffering_since.get_or_insert(mono);
            if mono - since > PARTY_BUFFERING_REPORT_DELAY_MS {
                PartyMemberStatus::Buffering
            } else {
                PartyMemberStatus::Ready
            }
        } else {
            self.buffering_since = None;
            PartyMemberStatus::Ready
        };
        let reported_gap = behind_gap
            .filter(|_| status == PartyMemberStatus::Behind)
            .map(PartySync::reported_gap_ms);
        let reported_status = (status, self.party_key.clone(), reported_gap);
        if self.last_status.as_ref() != Some(&reported_status) {
            self.last_status = Some(reported_status.clone());
            actions.push(PlayerSyncAction::SetLocalStatus {
                status,
                media_key: reported_status.1.clone(),
                behind_ms: reported_status.2,
            });
        }

        if party.media.key() != self.party_key || input.error || input.away_from_playback {
            let base = input.playback.map(|playback| playback.rate).unwrap_or(1.0);
            actions.extend(self.clear_nudge(base));
            return actions;
        }

        let Some(playback) = input.playback else {
            if input.initial_load_completed && !self.published_initial && party.is_host() {
                self.published_initial = true;
                actions.push(PlayerSyncAction::PublishPlayback {
                    paused: !self.should_play,
                    position_ms: snapshot.position_ms,
                    rate: snapshot.speed,
                });
            }
            return actions;
        };
        self.published_initial = true;
        if !input.initial_load_completed {
            return actions;
        }
        if self.party_behind && party.can_control() {
            self.party_behind = false;
        }
        if self.party_behind {
            actions.extend(self.clear_nudge(playback.rate));
            self.mismatch_since = None;
            let gap = PartySync::expected_position_ms(playback, input.now_ms, snapshot.duration_ms)
                - snapshot.position_ms;
            if PartySync::should_rejoin(gap, self.should_play && !snapshot.loading) {
                self.party_behind = false;
            } else {
                if self
                    .party_behind_ms
                    .is_none_or(|shown| (gap - shown).abs() >= PARTY_BEHIND_DISPLAY_STEP_MS)
                {
                    self.party_behind_ms = Some(gap.max(0));
                }
                self.was_behind = true;
                return actions;
            }
        }
        if self.was_behind {
            self.was_behind = false;
            self.last_seq = None;
            self.party_behind_ms = None;
            if !party.can_control() {
                actions.push(PlayerSyncAction::Message(PlayerSyncMessage::CaughtUp));
            }
        }

        let expected = PartySync::expected_position_ms(playback, input.now_ms, snapshot.duration_ms);
        let identity = (playback.seq, playback.member_id.clone());
        if self.last_seq.as_ref() != Some(&identity) {
            let forced = self.last_seq.is_none();
            self.last_seq = Some(identity);
            self.apply_party_paused(playback.paused, forced, &mut actions);
            let own = playback.member_id.as_deref() == Some(party.member_id.as_str()) && !forced;
            if (!own || playback.paused)
                && (snapshot.position_ms - expected).abs() > PartySync::PAUSED_TOLERANCE_MS
            {
                let target = if playback.paused {
                    expected
                } else {
                    expected + self.seek_lead_ms
                };
                actions.push(PlayerSyncAction::SeekTo(target));
                self.measure_seek_lead = !playback.paused;
            }
            self.last_seek = Some(mono);
            if self.party_rate_nudge.is_none() && (snapshot.speed - playback.rate).abs() > 0.01 {
                actions.push(PlayerSyncAction::SetSpeed(playback.rate));
            }
            self.mismatch_since = None;
            return actions;
        }

        if snapshot.loading || input.is_scrubbing || snapshot.ended {
            self.mismatch_since = None;
            return actions;
        }

        if snapshot.is_playing() != self.should_play {
            let since = *self.mismatch_since.get_or_insert(mono);
            if mono - since > PARTY_OUTSIDE_TOGGLE_DELAY_MS {
                self.mismatch_since = None;
                if party.can_control() {
                    self.should_play = snapshot.is_playing();
                    actions.push(PlayerSyncAction::PublishPlayback {
                        paused: !snapshot.is_playing(),
                        position_ms: snapshot.position_ms,
                        rate: playback.rate,
                    });
                } else if snapshot.is_playing() {
                    self.apply_party_paused(playback.paused, true, &mut actions);
                } else {
                    self.party_behind = true;
                    self.should_play = false;
                }
            }
            return actions;
        }
        self.mismatch_since = None;

        let settled = self
            .last_seek
            .is_none_or(|last| mono - last > PARTY_SEEK_SETTLE_MS);
        let due = self
            .last_correction
            .is_none_or(|last| mono - last >= PARTY_CORRECTION_INTERVAL_MS);
        if !settled || !due {
            return actions;
        }
        self.last_correction = Some(mono);
        let drift = snapshot.position_ms - expected;
        if self.measure_seek_lead && !playback.paused {
            self.measure_seek_lead = false;
            if drift.abs() < PARTY_MAX_SEEK_LEAD_MS {
                self.seek_lead_ms = (self.seek_lead_ms - drift).clamp(0, PARTY_MAX_SEEK_LEAD_MS);
            }
        }
        match PartySync::correction(
            snapshot.position_ms,
            expected,
            playback,
            self.party_rate_nudge.is_some(),
        ) {
            PartyCorrection::Seek { position_ms } => {
                actions.extend(self.clear_nudge(playback.rate));
                let target = if playback.paused {
                    position_ms
                } else {
                    position_ms + self.seek_lead_ms
                };
                let target = if snapshot.duration_ms > 0 {
                    target.min(snapshot.duration_ms)
                } else {
                    target
                };
                actions.push(PlayerSyncAction::SeekTo(target));
                self.last_seek = Some(mono);
                self.measure_seek_lead = !playback.paused;
            }
            PartyCorrection::Nudge { rate } => {
                if self.party_rate_nudge != Some(rate) {
                    self.party_rate_nudge = Some(rate);
                    actions.push(PlayerSyncAction::SetSpeed(rate));
                }
            }
            PartyCorrection::InSync => {
                actions.extend(self.clear_nudge(playback.rate));
            }
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::models::{PartyMedia, PartyMember, PartyPresence};

    fn party(member_id: &str, host_id: &str, host_only: bool) -> ActiveParty {
        let media = PartyMedia {
            kind: "movie".into(),
            meta_id: "tt1".into(),
            meta_type: "movie".into(),
            title: "Synthetic".into(),
            ..Default::default()
        };
        ActiveParty {
            id: "party-1".into(),
            code: "ABC234".into(),
            member_id: member_id.into(),
            host_member_id: Some(host_id.into()),
            members: vec![
                PartyMember {
                    id: host_id.into(),
                    display_name: "Host".into(),
                    ..Default::default()
                },
                PartyMember {
                    id: member_id.into(),
                    display_name: "Guest".into(),
                    ..Default::default()
                },
            ],
            presence: BTreeMap::from([
                (
                    host_id.into(),
                    PartyPresence {
                        member_id: host_id.into(),
                        status: PartyMemberStatus::Ready,
                        media_key: Some(media.key()),
                        behind_ms: None,
                    },
                ),
                (
                    member_id.into(),
                    PartyPresence {
                        member_id: member_id.into(),
                        status: PartyMemberStatus::Ready,
                        media_key: Some(media.key()),
                        behind_ms: None,
                    },
                ),
            ]),
            media,
            max_members: 3,
            connected: true,
            host_only,
            sharing: false,
        }
    }

    fn playback(seq: u64, host: bool, paused: bool, pos: i64, at: i64) -> PartyPlayback {
        PartyPlayback {
            seq,
            member_id: Some(if host { "m1" } else { "m2" }.into()),
            paused,
            position_ms: pos,
            rate: 1.0,
            at,
            media_key: Some(party("m2", "m1", false).media.key()),
            waiting: false,
        }
    }

    fn snapshot(position_ms: i64, paused: bool) -> PlayerSyncSnapshot {
        PlayerSyncSnapshot {
            position_ms,
            duration_ms: 120_000,
            paused,
            loading: false,
            ended: false,
            speed: 1.0,
        }
    }

    #[test]
    fn constants_match_upstream_player_party() {
        assert_eq!(PARTY_TICK_MS, 250);
        assert_eq!(PARTY_NOTICE_DURATION_MS, 3_000);
        assert_eq!(PARTY_BUFFERING_REPORT_DELAY_MS, 1_000);
        assert_eq!(PARTY_OUTSIDE_TOGGLE_DELAY_MS, 1_200);
        assert_eq!(PARTY_SEEK_SETTLE_MS, 2_500);
        assert_eq!(PARTY_CORRECTION_INTERVAL_MS, 500);
        assert_eq!(PARTY_MAX_SEEK_LEAD_MS, 3_000);
        assert_eq!(PARTY_BEHIND_DISPLAY_STEP_MS, 1_000);
        assert_eq!(PARTY_DESCRIPTION_LIMIT, 600);
    }

    #[test]
    fn guest_nudges_seeks_and_respects_pause_tolerance() {
        let party = party("m2", "m1", false);
        let shared = playback(1, true, false, 10_000, 1_000);
        let mut sync = PlayerSyncLoop::new(party.media.key(), true);

        // First state applies pause state and seeks to a far timeline.
        let first = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&shared),
            snapshot: snapshot(10_000, false),
            now_ms: 1_000,
            mono_ms: 0,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(first.contains(&PlayerSyncAction::SetLocalStatus {
            status: PartyMemberStatus::Ready,
            media_key: party.media.key(),
            behind_ms: None,
        }));

        // Small drift (within 250ms) does nothing once settled.
        sync.last_seek = Some(0);
        let no_action = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&shared),
            snapshot: snapshot(10_200, false),
            now_ms: 1_000,
            mono_ms: 3_000,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(!no_action.iter().any(|action| matches!(
            action,
            PlayerSyncAction::SetSpeed(_) | PlayerSyncAction::SeekTo(_)
        )));

        // 600ms drift -> 5% nudge (1.05) for a behind local player.
        let nudge = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&shared),
            snapshot: snapshot(9_400, false),
            now_ms: 1_000,
            mono_ms: 3_600,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(nudge.contains(&PlayerSyncAction::SetSpeed(1.05)));

        // >1500ms drift -> snap seek (while nudging still snaps past threshold).
        let seek = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&shared),
            snapshot: snapshot(7_000, false),
            now_ms: 1_000,
            mono_ms: 4_200,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(
            seek.iter()
                .any(|action| matches!(action, PlayerSyncAction::SeekTo(pos) if *pos == 10_000))
        );
        assert!(seek.contains(&PlayerSyncAction::SetSpeed(1.0)));

        // Paused playback tolerance: 400ms is left alone, 600ms seeks to the paused timeline.
        let paused = playback(2, true, true, 20_000, 5_000);
        let _ = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&paused),
            snapshot: snapshot(20_000, true),
            now_ms: 5_000,
            mono_ms: 5_000,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        let tolerated = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&paused),
            snapshot: snapshot(20_400, true),
            now_ms: 5_000,
            mono_ms: 8_000,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(
            !tolerated
                .iter()
                .any(|action| matches!(action, PlayerSyncAction::SeekTo(_)))
        );
        let corrected = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&paused),
            snapshot: snapshot(20_600, true),
            now_ms: 5_000,
            mono_ms: 8_500,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(
            corrected
                .iter()
                .any(|action| matches!(action, PlayerSyncAction::SeekTo(20_000)))
        );
    }

    #[test]
    fn host_outside_toggle_publishes_after_delay_and_guest_gets_locked() {
        let host_party = party("m1", "m1", false);
        let mut host = PlayerSyncLoop::new(host_party.media.key(), true);
        let shared = playback(1, true, false, 10_000, 0);
        let host_key = host_party.media.key();
        let base = |mono_ms| PlayerSyncInput {
            party: &host_party,
            playback: Some(&shared),
            snapshot: snapshot(10_000, false),
            now_ms: 0,
            mono_ms,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &host_key,
        };
        let _ = host.tick(&base(0));
        // Player paused outside the party: not published before 1.2s.
        let early = host.tick(&PlayerSyncInput {
            snapshot: snapshot(10_000, true),
            ..base(1_100)
        });
        assert!(
            !early
                .iter()
                .any(|action| matches!(action, PlayerSyncAction::PublishPlayback { .. }))
        );
        let published = host.tick(&PlayerSyncInput {
            snapshot: snapshot(10_000, true),
            ..base(2_350)
        });
        assert!(published.iter().any(|action| matches!(
            action,
            PlayerSyncAction::PublishPlayback {
                paused: true,
                position_ms: 10_000,
                ..
            }
        )));

        // Host-only guest attempting to play is paused back and sees the host-only message.
        let locked_party = party("m2", "m1", true);
        let paused = playback(2, true, true, 10_000, 0);
        let mut guest = PlayerSyncLoop::new(locked_party.media.key(), false);
        let locked_key = locked_party.media.key();
        let input = |mono_ms, playing_now: bool| PlayerSyncInput {
            party: &locked_party,
            playback: Some(&paused),
            snapshot: snapshot(10_000, !playing_now),
            now_ms: 0,
            mono_ms,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &locked_key,
        };
        let _ = guest.tick(&input(0, false));
        assert!(
            !guest
                .tick(&input(1_000, true))
                .iter()
                .any(|action| matches!(action, PlayerSyncAction::SetPaused(_)))
        );
        let locked = guest.tick(&input(2_250, true));
        assert!(locked.contains(&PlayerSyncAction::SetPaused(true)));
    }

    #[test]
    fn waiting_and_behind_status_reports_bounded_gap_and_catch_up() {
        let party = party("m2", "m1", true);
        let shared = playback(1, true, false, 10_000, 0);
        let mut sync = PlayerSyncLoop::new(party.media.key(), true);
        let _ = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&shared),
            snapshot: snapshot(10_000, false),
            now_ms: 0,
            mono_ms: 0,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        // Put the guest behind by 7.4s; reported gap rounds to 5s steps (10s max(step)).
        sync.party_behind = true;
        let actions = sync.tick(&PlayerSyncInput {
            party: &party,
            playback: Some(&shared),
            snapshot: snapshot(2_600, false),
            now_ms: 0,
            mono_ms: 500,
            away_from_playback: false,
            error: false,
            is_scrubbing: false,
            initial_load_completed: true,
            party_key: &party.media.key(),
        });
        assert!(actions.contains(&PlayerSyncAction::SetLocalStatus {
            status: PartyMemberStatus::Behind,
            media_key: party.media.key(),
            behind_ms: Some(5_000),
        }));
        assert_eq!(sync.party_behind_ms, Some(7_400));
        sync.catch_up();
        assert!(!sync.party_behind);
        assert_eq!(sync.party_behind_ms, None);
    }
}
