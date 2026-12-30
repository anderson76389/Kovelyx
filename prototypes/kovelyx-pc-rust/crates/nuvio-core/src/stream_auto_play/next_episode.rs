//! The selection rules of `PlayerNextEpisodeAutoPlay`, `NextEpisodeStreamSelectionCoordinator`,
//! `playerSourceIdentityKey` and `nextSourceFallbackCandidate`.

use std::collections::HashSet;

use super::{
    AutoPlayRequest, StreamAutoPlayMode, StreamAutoPlaySettings, StreamAutoPlaySource,
    evaluate_auto_play_stream,
};
use crate::streams::StreamItem;

/// `NEXT_EPISODE_HARD_TIMEOUT_MS`.
pub const NEXT_EPISODE_HARD_TIMEOUT_MS: u64 = 120_000;

/// `PlayerSettingsUiState.streamAutoPlayFallbackActive`.
pub fn fallback_active(settings: &StreamAutoPlaySettings, external_player_enabled: bool) -> bool {
    settings.fallback_on_failure && settings.mode != StreamAutoPlayMode::Manual && !external_player_enabled
}

/// The effective selection of `launchPlayerNextEpisodeAutoPlay`.
#[derive(Debug, Clone, PartialEq)]
pub struct NextEpisodePlan {
    pub mode: StreamAutoPlayMode,
    pub source: StreamAutoPlaySource,
    pub selected_addons: Vec<String>,
    pub selected_plugins: Vec<String>,
    pub regex: String,
    pub preferred_binge_group: Option<String>,
    pub prefer_binge_group: bool,
    pub binge_group_only: bool,
}

impl NextEpisodePlan {
    pub fn new(
        settings: &StreamAutoPlaySettings,
        next_episode_enabled: bool,
        next_episode_fallback_enabled: bool,
        current_binge_group: Option<&str>,
    ) -> Self {
        let manual = settings.mode == StreamAutoPlayMode::Manual
            && (next_episode_enabled || settings.prefer_binge_group);
        let binge_group_only = manual
            && (!next_episode_enabled || !next_episode_fallback_enabled)
            && settings.prefer_binge_group;
        Self {
            mode: if manual {
                StreamAutoPlayMode::FirstStream
            } else {
                settings.mode
            },
            source: if manual {
                StreamAutoPlaySource::AllSources
            } else {
                settings.source
            },
            selected_addons: if manual {
                Vec::new()
            } else {
                settings.selected_addons.clone()
            },
            selected_plugins: if manual {
                Vec::new()
            } else {
                settings.selected_plugins.clone()
            },
            regex: if manual {
                String::new()
            } else {
                settings.regex.clone()
            },
            preferred_binge_group: settings
                .prefer_binge_group
                .then(|| current_binge_group.map(str::to_owned))
                .flatten(),
            prefer_binge_group: settings.prefer_binge_group,
            binge_group_only,
        }
    }

    fn request<'a>(
        &'a self,
        installed: &'a [String],
        binge_group_only: bool,
        debrid_enabled: bool,
        active_resolver: Option<&'a str>,
    ) -> AutoPlayRequest<'a> {
        AutoPlayRequest {
            mode: self.mode,
            regex_pattern: &self.regex,
            source: self.source,
            installed_addon_names: installed,
            selected_addons: &self.selected_addons,
            selected_plugins: &self.selected_plugins,
            preferred_binge_group: self.preferred_binge_group.as_deref(),
            prefer_binge_group_in_selection: self.prefer_binge_group,
            binge_group_only,
            debrid_enabled,
            active_resolver_provider_id: active_resolver,
        }
    }

    /// `trySelectStream`.
    pub fn select(
        &self,
        streams: &[StreamItem],
        installed: &[String],
        debrid_enabled: bool,
        active_resolver: Option<&str>,
    ) -> Option<StreamItem> {
        evaluate_auto_play_stream(
            streams,
            &self.request(installed, self.binge_group_only, debrid_enabled, active_resolver),
        )
        .stream
    }

    /// `tryBingeGroupOnly`.
    pub fn select_preferred(
        &self,
        streams: &[StreamItem],
        installed: &[String],
        debrid_enabled: bool,
        active_resolver: Option<&str>,
    ) -> Option<StreamItem> {
        if self.preferred_binge_group.is_none() || !self.prefer_binge_group {
            return None;
        }
        let mut request = self.request(installed, true, debrid_enabled, active_resolver);
        request.prefer_binge_group_in_selection = true;
        evaluate_auto_play_stream(streams, &request).stream
    }

    /// `NextEpisodeStreamSelectionCoordinator.decide`.
    pub fn decide(
        &self,
        streams: &[StreamItem],
        is_loading: bool,
        selection_delay_elapsed: bool,
        installed: &[String],
        debrid_enabled: bool,
        active_resolver: Option<&str>,
    ) -> SelectionDecision {
        let selected = if selection_delay_elapsed || !is_loading {
            self.select(streams, installed, debrid_enabled, active_resolver)
        } else {
            self.select_preferred(streams, installed, debrid_enabled, active_resolver)
        };
        match selected {
            Some(stream) => SelectionDecision::Selected(Box::new(stream)),
            None if is_loading => SelectionDecision::Waiting,
            None => SelectionDecision::ManualSelection,
        }
    }
}

/// `NextEpisodeStreamSelectionDecision`.
#[derive(Debug, Clone, PartialEq)]
pub enum SelectionDecision {
    Selected(Box<StreamItem>),
    Waiting,
    ManualSelection,
}

/// `StreamItem.playerSourceIdentityKey` (the port has no `serverTarget`: media-server streams
/// key by their URL; desktop has no Usenet `fileMustInclude`).
pub fn player_source_identity_key(stream: &StreamItem) -> Option<String> {
    if let Some(nzb) = stream
        .nzb_url
        .as_deref()
        .map(str::trim)
        .filter(|nzb| !nzb.is_empty())
    {
        return Some(format!("nzb:{nzb}:"));
    }
    if let Some(hash) = stream.p2p_info_hash() {
        let hash = hash.trim().to_lowercase();
        if !hash.is_empty() {
            return Some(format!("torrent:{hash}:{}", stream.p2p_file_idx().unwrap_or(-1)));
        }
    }
    let subtitle = stream.description.clone().unwrap_or_default();
    if let Some(resolve) = &stream.client_resolve {
        let raw = resolve.stream.as_ref().and_then(|stream| stream.raw.as_ref());
        let parts: Vec<String> = [
            Some(stream.addon_id.clone()),
            resolve.service.clone(),
            resolve.service_index.map(|index| index.to_string()),
            resolve
                .info_hash
                .as_deref()
                .map(|hash| hash.trim().to_lowercase()),
            resolve.file_idx.map(|index| index.to_string()),
            resolve.magnet_uri.clone(),
            resolve.torrent_name.clone(),
            resolve.filename.clone(),
            raw.and_then(|raw| raw.torrent_name.clone()),
            raw.and_then(|raw| raw.filename.clone()),
            raw.and_then(|raw| raw.size).map(|size| size.to_string()),
            stream.behavior_hints.filename.clone(),
            stream.behavior_hints.video_size.map(|size| size.to_string()),
            Some(stream.label().to_owned()),
            Some(subtitle.clone()),
        ]
        .into_iter()
        .map(|part| part.unwrap_or_default().trim().to_owned())
        .collect();
        if parts.iter().any(|part| !part.is_empty()) {
            return Some(format!("resolve:{}", parts.join("|")));
        }
    }
    if let Some(hash) = stream
        .behavior_hints
        .video_hash
        .as_deref()
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
    {
        return Some(format!(
            "hash:{}:{hash}:{}:{}",
            stream.addon_id,
            stream
                .behavior_hints
                .video_size
                .map(|size| size.to_string())
                .unwrap_or_default(),
            stream.behavior_hints.filename.as_deref().unwrap_or_default()
        ));
    }
    if let Some(url) = stream.playable_direct_url() {
        return Some(format!("url:{}", url.trim()));
    }
    let parts: Vec<String> = [
        stream.addon_id.clone(),
        stream.addon_name.clone(),
        stream.label().to_owned(),
        subtitle,
        stream.behavior_hints.filename.clone().unwrap_or_default(),
        stream
            .behavior_hints
            .video_size
            .map(|size| size.to_string())
            .unwrap_or_default(),
        stream.source_name.clone().unwrap_or_default(),
        stream.sources.join(","),
    ]
    .into_iter()
    .map(|part| part.trim().to_owned())
    .collect();
    parts
        .iter()
        .any(|part| !part.is_empty())
        .then(|| format!("meta:{}", parts.join("|")))
}

/// `nextSourceFallbackCandidate`.
#[allow(clippy::too_many_arguments)]
pub fn next_source_fallback_candidate(
    streams: &[StreamItem],
    settings: &StreamAutoPlaySettings,
    tried_keys: &HashSet<String>,
    failed_addon_id: Option<&str>,
    failed_info_hash: Option<&str>,
    installed: &[String],
    debrid_enabled: bool,
    active_resolver: Option<&str>,
) -> Option<StreamItem> {
    let untried: Vec<StreamItem> = streams
        .iter()
        .filter(|stream| {
            let tried = player_source_identity_key(stream).is_some_and(|key| tried_keys.contains(&key));
            let same_torrent = failed_info_hash.is_some_and(|failed| {
                Some(stream.addon_id.as_str()) == failed_addon_id
                    && stream
                        .p2p_info_hash()
                        .is_some_and(|hash| hash.eq_ignore_ascii_case(failed))
            });
            !tried && !same_torrent
        })
        .cloned()
        .collect();
    evaluate_auto_play_stream(
        &untried,
        &AutoPlayRequest {
            mode: settings.mode,
            regex_pattern: &settings.regex,
            source: settings.source,
            installed_addon_names: installed,
            selected_addons: &settings.selected_addons,
            selected_plugins: &settings.selected_plugins,
            preferred_binge_group: None,
            prefer_binge_group_in_selection: false,
            binge_group_only: false,
            debrid_enabled,
            active_resolver_provider_id: active_resolver,
        },
    )
    .ready_streams
    .into_iter()
    .next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct(name: &str, binge: Option<&str>) -> StreamItem {
        StreamItem {
            name: Some(name.into()),
            addon_name: "A".into(),
            addon_id: "addon:A".into(),
            url: Some(format!("https://x/{name}.mkv")),
            behavior_hints: crate::streams::StreamBehaviorHints {
                binge_group: binge.map(str::to_owned),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn manual_mode_with_next_episode_auto_play_picks_the_first_stream() {
        let settings = StreamAutoPlaySettings::default();
        let plan = NextEpisodePlan::new(&settings, true, true, Some("g2"));
        assert_eq!(plan.mode, StreamAutoPlayMode::FirstStream);
        assert!(!plan.binge_group_only);
        let streams = [direct("one", Some("g1")), direct("two", Some("g2"))];
        let installed = vec!["A".to_owned()];
        // Prefer Binge Group is on by default.
        assert_eq!(
            plan.select(&streams, &installed, false, None)
                .unwrap()
                .name
                .as_deref(),
            Some("two")
        );
        // Without the fallback only the binge group may play.
        let only = NextEpisodePlan::new(&settings, true, false, Some("g3"));
        assert!(only.binge_group_only);
        assert_eq!(only.select(&streams, &installed, false, None), None);
        assert_eq!(
            only.decide(&streams, false, false, &installed, false, None),
            SelectionDecision::ManualSelection
        );
    }

    #[test]
    fn manual_mode_without_auto_play_or_binge_group_stays_manual() {
        let settings = StreamAutoPlaySettings {
            prefer_binge_group: false,
            ..Default::default()
        };
        let plan = NextEpisodePlan::new(&settings, false, false, Some("g1"));
        assert_eq!(plan.mode, StreamAutoPlayMode::Manual);
        assert_eq!(plan.preferred_binge_group, None);
    }

    #[test]
    fn while_loading_only_the_binge_group_is_taken() {
        let settings = StreamAutoPlaySettings {
            mode: StreamAutoPlayMode::FirstStream,
            ..Default::default()
        };
        let plan = NextEpisodePlan::new(&settings, true, true, Some("g2"));
        let installed = vec!["A".to_owned()];
        let streams = [direct("one", Some("g1"))];
        assert_eq!(
            plan.decide(&streams, true, false, &installed, false, None),
            SelectionDecision::Waiting
        );
        assert!(matches!(
            plan.decide(&streams, true, true, &installed, false, None),
            SelectionDecision::Selected(_)
        ));
    }

    #[test]
    fn fallback_candidates_skip_tried_sources() {
        let settings = StreamAutoPlaySettings {
            mode: StreamAutoPlayMode::FirstStream,
            ..Default::default()
        };
        let streams = [direct("one", None), direct("two", None)];
        let installed = vec!["A".to_owned()];
        let tried: HashSet<String> = [player_source_identity_key(&streams[0]).unwrap()].into();
        assert_eq!(tried.iter().next().unwrap(), "url:https://x/one.mkv");
        let next =
            next_source_fallback_candidate(&streams, &settings, &tried, None, None, &installed, false, None);
        assert_eq!(next.unwrap().name.as_deref(), Some("two"));
        assert!(fallback_active(
            &StreamAutoPlaySettings {
                fallback_on_failure: true,
                ..settings.clone()
            },
            false
        ));
    }
}
