//! Stream auto-play (`StreamAutoPlayModels`, `StreamAutoPlayPolicy`, `StreamAutoPlaySelector`)
//! and its player settings (`PlayerSettingsRepository` stream selection and auto-play fields).
//!
//! Desktop feature policy: P2P on, Usenet off. Media-server results are the port's `server:`
//! groups (upstream `serverTarget`).

use regex::RegexBuilder;
use std::collections::{HashMap, HashSet};

pub mod cache;
pub mod filename_matcher;
pub mod next_episode;
use serde::{Deserialize, Serialize};

use crate::streams::{StreamDebridCacheState, StreamItem};

/// Minimal view of an addon stream group needed by `StreamAutoPlaySelector.orderAddonStreams`.
pub trait StreamGroupOrder {
    fn order_addon_id(&self) -> &str;
    fn order_addon_name(&self) -> &str;
    fn is_direct_debrid_group(&self) -> bool;
}

/// `StreamAutoPlaySelector.orderAddonStreams` (`StreamAutoPlaySelector.kt:9-40`): preferred
/// groups first, then direct-debrid groups, then installed addons in `installed_order`, then
/// the remaining groups (plugins, other servers, ...) in their original order.
pub fn order_addon_streams<T: StreamGroupOrder>(
    groups: Vec<T>,
    installed_order: &[String],
    preferred_group_ids: &HashSet<String>,
) -> Vec<T> {
    if groups.is_empty() {
        return groups;
    }
    if !preferred_group_ids.is_empty() {
        let (preferred, rest): (Vec<T>, Vec<T>) = groups
            .into_iter()
            .partition(|group| preferred_group_ids.contains(group.order_addon_id()));
        let mut ordered = preferred;
        ordered.extend(order_addon_streams(rest, installed_order, &HashSet::new()));
        return ordered;
    }
    let mut addon_rank_by_name: HashMap<&str, usize> = HashMap::with_capacity(installed_order.len());
    for (index, addon_name) in installed_order.iter().enumerate() {
        addon_rank_by_name.entry(addon_name.as_str()).or_insert(index);
    }
    let (direct_debrid_entries, remaining_entries): (Vec<T>, Vec<T>) = groups
        .into_iter()
        .partition(|group| group.order_addon_id().starts_with("debrid:") || group.is_direct_debrid_group());
    if installed_order.is_empty() {
        let mut ordered = direct_debrid_entries;
        ordered.extend(remaining_entries);
        return ordered;
    }
    let (mut addon_entries, plugin_entries): (Vec<T>, Vec<T>) = remaining_entries
        .into_iter()
        .partition(|group| addon_rank_by_name.contains_key(group.order_addon_name()));
    addon_entries.sort_by_key(|group| addon_rank_by_name[group.order_addon_name()]);
    let mut ordered = direct_debrid_entries;
    ordered.extend(addon_entries);
    ordered.extend(plugin_entries);
    ordered
}

/// `StreamAutoPlayMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamAutoPlayMode {
    #[default]
    Manual,
    FirstStream,
    RegexMatch,
}

/// `StreamAutoPlaySource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StreamAutoPlaySource {
    #[default]
    AllSources,
    InstalledAddonsOnly,
    EnabledPluginsOnly,
}

impl StreamAutoPlayMode {
    fn parse(value: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(value.to_owned())).ok()
    }
    fn name(self) -> &'static str {
        match self {
            Self::Manual => "MANUAL",
            Self::FirstStream => "FIRST_STREAM",
            Self::RegexMatch => "REGEX_MATCH",
        }
    }
}

impl StreamAutoPlaySource {
    fn parse(value: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(value.to_owned())).ok()
    }
    fn name(self) -> &'static str {
        match self {
            Self::AllSources => "ALL_SOURCES",
            Self::InstalledAddonsOnly => "INSTALLED_ADDONS_ONLY",
            Self::EnabledPluginsOnly => "ENABLED_PLUGINS_ONLY",
        }
    }
}

/// `STREAM_AUTO_PLAY_TIMEOUT_VALUES` (`Int.MAX_VALUE` is unlimited).
pub const STREAM_AUTO_PLAY_TIMEOUT_VALUES: [i32; 16] =
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 30, i32::MAX];
/// `SOURCE_FALLBACK_MAX_SOURCES_RANGE` and its default.
pub const SOURCE_FALLBACK_MAX_SOURCES_RANGE: std::ops::RangeInclusive<i32> = 1..=10;
pub const DEFAULT_SOURCE_FALLBACK_MAX_SOURCES: i32 = 3;
/// `SOURCE_STARTUP_TIMEOUT_SECONDS_RANGE`, step and default.
pub const SOURCE_STARTUP_TIMEOUT_SECONDS_RANGE: std::ops::RangeInclusive<i32> = 5..=45;
pub const SOURCE_STARTUP_TIMEOUT_SECONDS_STEP: i32 = 5;
pub const DEFAULT_SOURCE_STARTUP_TIMEOUT_SECONDS: i32 = 15;

/// `snapToAllowedTimeout`: the nearest allowed value, ties to the lower one.
pub fn snap_to_allowed_timeout(value: i32) -> i32 {
    if value <= 0 {
        return 0;
    }
    let mut best = STREAM_AUTO_PLAY_TIMEOUT_VALUES[0];
    let mut best_distance = i64::MAX;
    for allowed in STREAM_AUTO_PLAY_TIMEOUT_VALUES {
        let distance = (i64::from(value) - i64::from(allowed)).abs();
        if distance < best_distance || (distance == best_distance && allowed < best) {
            best_distance = distance;
            best = allowed;
        }
    }
    best
}

/// Storage keys (`PlayerSettingsStorage`), profile scoped.
pub mod keys {
    pub const REUSE_LAST_LINK_ENABLED: &str = "stream_reuse_last_link_enabled";
    pub const REUSE_LAST_LINK_CACHE_HOURS: &str = "stream_reuse_last_link_cache_hours";
    pub const MODE: &str = "stream_auto_play_mode";
    pub const SOURCE: &str = "stream_auto_play_source";
    pub const SELECTED_ADDONS: &str = "stream_auto_play_selected_addons";
    pub const SELECTED_PLUGINS: &str = "stream_auto_play_selected_plugins";
    pub const REGEX: &str = "stream_auto_play_regex";
    pub const TIMEOUT_SECONDS: &str = "stream_auto_play_timeout_seconds";
    pub const FALLBACK_ON_FAILURE: &str = "stream_auto_play_fallback_on_failure";
    pub const FALLBACK_MAX_SOURCES: &str = "stream_auto_play_fallback_max_sources";
    pub const FALLBACK_STARTUP_TIMEOUT_SECONDS: &str = "stream_auto_play_fallback_startup_timeout_seconds";
    pub const PREFER_BINGE_GROUP: &str = "stream_auto_play_prefer_binge_group";
    pub const REUSE_BINGE_GROUP: &str = "stream_auto_play_reuse_binge_group";
}

/// The stream selection and auto-play fields of `PlayerSettingsUiState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamAutoPlaySettings {
    pub reuse_last_link_enabled: bool,
    pub reuse_last_link_cache_hours: i32,
    pub mode: StreamAutoPlayMode,
    pub source: StreamAutoPlaySource,
    pub selected_addons: Vec<String>,
    pub selected_plugins: Vec<String>,
    pub regex: String,
    pub timeout_seconds: i32,
    pub fallback_on_failure: bool,
    pub fallback_max_sources: i32,
    pub fallback_startup_timeout_seconds: i32,
    pub prefer_binge_group: bool,
    pub reuse_binge_group: bool,
}

impl Default for StreamAutoPlaySettings {
    fn default() -> Self {
        Self {
            reuse_last_link_enabled: false,
            reuse_last_link_cache_hours: 24,
            mode: StreamAutoPlayMode::Manual,
            source: StreamAutoPlaySource::AllSources,
            selected_addons: Vec::new(),
            selected_plugins: Vec::new(),
            regex: String::new(),
            timeout_seconds: 3,
            fallback_on_failure: false,
            fallback_max_sources: DEFAULT_SOURCE_FALLBACK_MAX_SOURCES,
            fallback_startup_timeout_seconds: DEFAULT_SOURCE_STARTUP_TIMEOUT_SECONDS,
            prefer_binge_group: true,
            reuse_binge_group: false,
        }
    }
}

fn sorted_set(values: &[String]) -> Vec<String> {
    let mut values: Vec<String> = values.to_vec();
    values.sort();
    values.dedup();
    values
}

impl StreamAutoPlaySettings {
    /// `loadFromDisk` for these fields; also returns the writes of the timeout migration
    /// (11 was "unlimited"; other values snap to the allowed list).
    pub fn load(get: impl Fn(&str) -> Option<String>) -> (Self, Vec<(&'static str, String)>) {
        let defaults = Self::default();
        let boolean =
            |key: &str, default: bool| get(key).and_then(|v| v.trim().parse().ok()).unwrap_or(default);
        let integer = |key: &str| get(key).and_then(|v| v.trim().parse::<i32>().ok());
        let set = |key: &str| {
            get(key)
                .and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok())
                .map(|values| sorted_set(&values))
                .unwrap_or_default()
        };
        let mut migrations = Vec::new();
        let mut timeout = integer(keys::TIMEOUT_SECONDS).unwrap_or(defaults.timeout_seconds);
        if timeout == 11 {
            timeout = i32::MAX;
            migrations.push((keys::TIMEOUT_SECONDS, timeout.to_string()));
        } else if !STREAM_AUTO_PLAY_TIMEOUT_VALUES.contains(&timeout) {
            timeout = snap_to_allowed_timeout(timeout);
            migrations.push((keys::TIMEOUT_SECONDS, timeout.to_string()));
        }
        let settings = Self {
            reuse_last_link_enabled: boolean(keys::REUSE_LAST_LINK_ENABLED, defaults.reuse_last_link_enabled),
            reuse_last_link_cache_hours: integer(keys::REUSE_LAST_LINK_CACHE_HOURS)
                .unwrap_or(defaults.reuse_last_link_cache_hours),
            mode: get(keys::MODE)
                .and_then(|v| StreamAutoPlayMode::parse(&v))
                .unwrap_or_default(),
            source: get(keys::SOURCE)
                .and_then(|v| StreamAutoPlaySource::parse(&v))
                .unwrap_or_default(),
            selected_addons: set(keys::SELECTED_ADDONS),
            selected_plugins: set(keys::SELECTED_PLUGINS),
            regex: get(keys::REGEX).unwrap_or_default(),
            timeout_seconds: timeout,
            fallback_on_failure: boolean(keys::FALLBACK_ON_FAILURE, defaults.fallback_on_failure),
            fallback_max_sources: integer(keys::FALLBACK_MAX_SOURCES)
                .map(|value| {
                    value.clamp(
                        *SOURCE_FALLBACK_MAX_SOURCES_RANGE.start(),
                        *SOURCE_FALLBACK_MAX_SOURCES_RANGE.end(),
                    )
                })
                .unwrap_or(defaults.fallback_max_sources),
            fallback_startup_timeout_seconds: integer(keys::FALLBACK_STARTUP_TIMEOUT_SECONDS)
                .map(|value| {
                    value.clamp(
                        *SOURCE_STARTUP_TIMEOUT_SECONDS_RANGE.start(),
                        *SOURCE_STARTUP_TIMEOUT_SECONDS_RANGE.end(),
                    )
                })
                .unwrap_or(defaults.fallback_startup_timeout_seconds),
            prefer_binge_group: boolean(keys::PREFER_BINGE_GROUP, defaults.prefer_binge_group),
            reuse_binge_group: boolean(keys::REUSE_BINGE_GROUP, defaults.reuse_binge_group),
        };
        (settings, migrations)
    }

    /// The setters: every changed field as a storage write (normalized like the setters).
    pub fn writes(&self, current: &Self) -> Vec<(&'static str, String)> {
        let next = self.normalized();
        let mut writes = Vec::new();
        let mut push = |changed: bool, key: &'static str, value: String| {
            if changed {
                writes.push((key, value));
            }
        };
        push(
            next.reuse_last_link_enabled != current.reuse_last_link_enabled,
            keys::REUSE_LAST_LINK_ENABLED,
            next.reuse_last_link_enabled.to_string(),
        );
        push(
            next.reuse_last_link_cache_hours != current.reuse_last_link_cache_hours,
            keys::REUSE_LAST_LINK_CACHE_HOURS,
            next.reuse_last_link_cache_hours.to_string(),
        );
        push(next.mode != current.mode, keys::MODE, next.mode.name().to_owned());
        push(
            next.source != current.source,
            keys::SOURCE,
            next.source.name().to_owned(),
        );
        push(
            next.selected_addons != current.selected_addons,
            keys::SELECTED_ADDONS,
            serde_json::to_string(&next.selected_addons).unwrap_or_default(),
        );
        push(
            next.selected_plugins != current.selected_plugins,
            keys::SELECTED_PLUGINS,
            serde_json::to_string(&next.selected_plugins).unwrap_or_default(),
        );
        push(next.regex != current.regex, keys::REGEX, next.regex.clone());
        push(
            next.timeout_seconds != current.timeout_seconds,
            keys::TIMEOUT_SECONDS,
            next.timeout_seconds.to_string(),
        );
        push(
            next.fallback_on_failure != current.fallback_on_failure,
            keys::FALLBACK_ON_FAILURE,
            next.fallback_on_failure.to_string(),
        );
        push(
            next.fallback_max_sources != current.fallback_max_sources,
            keys::FALLBACK_MAX_SOURCES,
            next.fallback_max_sources.to_string(),
        );
        push(
            next.fallback_startup_timeout_seconds != current.fallback_startup_timeout_seconds,
            keys::FALLBACK_STARTUP_TIMEOUT_SECONDS,
            next.fallback_startup_timeout_seconds.to_string(),
        );
        push(
            next.prefer_binge_group != current.prefer_binge_group,
            keys::PREFER_BINGE_GROUP,
            next.prefer_binge_group.to_string(),
        );
        push(
            next.reuse_binge_group != current.reuse_binge_group,
            keys::REUSE_BINGE_GROUP,
            next.reuse_binge_group.to_string(),
        );
        writes
    }

    fn normalized(&self) -> Self {
        Self {
            selected_addons: sorted_set(&self.selected_addons),
            selected_plugins: sorted_set(&self.selected_plugins),
            fallback_max_sources: self.fallback_max_sources.clamp(
                *SOURCE_FALLBACK_MAX_SOURCES_RANGE.start(),
                *SOURCE_FALLBACK_MAX_SOURCES_RANGE.end(),
            ),
            fallback_startup_timeout_seconds: self.fallback_startup_timeout_seconds.clamp(
                *SOURCE_STARTUP_TIMEOUT_SECONDS_RANGE.start(),
                *SOURCE_STARTUP_TIMEOUT_SECONDS_RANGE.end(),
            ),
            ..self.clone()
        }
    }

    /// `StreamAutoPlayPolicy.isEffectivelyEnabled`.
    pub fn is_effectively_enabled(&self) -> bool {
        if self.reuse_last_link_enabled || (self.reuse_binge_group && self.prefer_binge_group) {
            return true;
        }
        match self.mode {
            StreamAutoPlayMode::Manual => false,
            StreamAutoPlayMode::FirstStream => true,
            StreamAutoPlayMode::RegexMatch => is_regex_selection_configured(&self.regex),
        }
    }
}

/// `StreamAutoPlayPolicy.isRegexSelectionConfigured`.
pub fn is_regex_selection_configured(pattern: &str) -> bool {
    let pattern = pattern.trim();
    !pattern.is_empty() && pattern.chars().any(char::is_alphanumeric) && user_regex(pattern).is_some()
}

/// The regex dialog's save check: `runCatching { Regex(value, IGNORE_CASE) }.isSuccess`.
pub fn is_valid_regex(pattern: &str) -> bool {
    user_regex(pattern).is_some()
}

/// `Regex(pattern, IGNORE_CASE)`: Kotlin patterns use lookaround, so `fancy-regex` is used.
fn user_regex(pattern: &str) -> Option<fancy_regex::Regex> {
    fancy_regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .ok()
}

// ---- StreamAutoPlaySelector -----------------------------------------------------------------

/// `StreamAutoPlayEvaluation`.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamAutoPlayEvaluation {
    pub stream: Option<StreamItem>,
    pub ready_streams: Vec<StreamItem>,
    pub has_pending_debrid_candidate: bool,
}

/// The inputs of `evaluateAutoPlayStream`.
pub struct AutoPlayRequest<'a> {
    pub mode: StreamAutoPlayMode,
    pub regex_pattern: &'a str,
    pub source: StreamAutoPlaySource,
    pub installed_addon_names: &'a [String],
    pub selected_addons: &'a [String],
    pub selected_plugins: &'a [String],
    pub preferred_binge_group: Option<&'a str>,
    pub prefer_binge_group_in_selection: bool,
    pub binge_group_only: bool,
    pub debrid_enabled: bool,
    pub active_resolver_provider_id: Option<&'a str>,
}

fn is_server_stream(stream: &StreamItem) -> bool {
    stream.addon_id.starts_with("server:")
}

fn matches_resolver(value: Option<&str>, active: Option<&str>) -> bool {
    let active = active.map(str::trim).unwrap_or_default();
    active.is_empty() || value.is_none_or(|value| value.eq_ignore_ascii_case(active))
}

fn is_pending_debrid_auto_play(stream: &StreamItem, request: &AutoPlayRequest) -> bool {
    if !request.debrid_enabled || !stream.is_installed_addon_stream() || !stream.needs_local_debrid_resolve()
    {
        return false;
    }
    let status = stream.debrid_cache_status.as_ref();
    if !matches_resolver(
        status.map(|status| status.provider_id.as_str()),
        request.active_resolver_provider_id,
    ) {
        return false;
    }
    status.is_none_or(|status| status.state == StreamDebridCacheState::Checking)
}

fn is_ready_debrid_auto_play(stream: &StreamItem, active: Option<&str>) -> bool {
    if stream.is_direct_debrid_stream() {
        matches_resolver(
            stream
                .client_resolve
                .as_ref()
                .and_then(|resolve| resolve.service.as_deref()),
            active,
        )
    } else if stream.is_cached_debrid_torrent_stream() {
        matches_resolver(
            stream
                .debrid_cache_status
                .as_ref()
                .map(|status| status.provider_id.as_str()),
            active,
        )
    } else {
        false
    }
}

/// `UsenetPlayback.isMarkedUnavailable`: a release whose articles were found missing or damaged
/// with the current providers (the UNAVAILABLE label badge).
pub fn is_marked_usenet_unavailable(stream: &StreamItem) -> bool {
    stream.is_usenet()
        && stream.badges.iter().any(|badge| {
            badge.name == "UNAVAILABLE" && badge.image_url.trim().is_empty() && badge.tag_style == "label"
        })
}

/// `isAutoPlayable` (desktop: P2P and Usenet on).
fn is_auto_playable(stream: &StreamItem, request: &AutoPlayRequest) -> bool {
    let policy = crate::app_feature_policy::DESKTOP;
    // `UsenetRepository.isSupported`: the policy and an engine in this build (RUS-02).
    is_auto_playable_with(
        stream,
        request,
        policy.usenet_enabled && crate::app_feature_policy::usenet_engine_present(),
    )
}

fn is_auto_playable_with(stream: &StreamItem, request: &AutoPlayRequest, usenet_supported: bool) -> bool {
    let policy = crate::app_feature_policy::DESKTOP;
    if stream.is_usenet() && !usenet_supported {
        return false;
    }
    stream.playable_direct_url().is_some()
        || is_server_stream(stream)
        // A release already found unplayable with these providers is never chosen automatically.
        || (stream.is_usenet() && usenet_supported && !is_marked_usenet_unavailable(stream))
        || (policy.p2p_enabled
            && stream.needs_local_debrid_resolve()
            && stream.p2p_info_hash().is_some()
            && !is_pending_debrid_auto_play(stream, request))
        || (request.debrid_enabled
            && stream.is_addon_debrid_candidate()
            && is_ready_debrid_auto_play(stream, request.active_resolver_provider_id))
        || (stream.should_open_externally()
            && stream
                .external_open_url()
                .is_some_and(|url| url.to_lowercase().starts_with("nuvio://")))
}

/// `evaluateAutoPlayStream`.
pub fn evaluate_auto_play_stream(
    streams: &[StreamItem],
    request: &AutoPlayRequest,
) -> StreamAutoPlayEvaluation {
    if streams.is_empty() {
        return StreamAutoPlayEvaluation::default();
    }
    let installed = |stream: &StreamItem| request.installed_addon_names.contains(&stream.addon_name);
    let scoped = streams.iter().filter(|stream| match request.source {
        StreamAutoPlaySource::AllSources => true,
        StreamAutoPlaySource::InstalledAddonsOnly => is_server_stream(stream) || installed(stream),
        StreamAutoPlaySource::EnabledPluginsOnly => !installed(stream),
    });
    let candidates: Vec<&StreamItem> = scoped
        .filter(|stream| {
            if is_server_stream(stream) {
                true
            } else if installed(stream) {
                request.selected_addons.is_empty() || request.selected_addons.contains(&stream.addon_name)
            } else {
                request.selected_plugins.is_empty() || request.selected_plugins.contains(&stream.addon_name)
            }
        })
        .collect();
    if candidates.is_empty() {
        return StreamAutoPlayEvaluation::default();
    }
    if request.mode == StreamAutoPlayMode::Manual && !request.binge_group_only {
        return StreamAutoPlayEvaluation::default();
    }
    let target = request.preferred_binge_group.map(str::trim).unwrap_or_default();
    let in_group = |stream: &&StreamItem| stream.behavior_hints.binge_group.as_deref() == Some(target);
    let binge_candidates: Vec<&StreamItem> = if request.prefer_binge_group_in_selection && !target.is_empty()
    {
        candidates.iter().copied().filter(in_group).collect()
    } else {
        Vec::new()
    };
    let preferred_ready = binge_candidates
        .iter()
        .copied()
        .find(|stream| is_auto_playable(stream, request));
    if request.binge_group_only {
        return StreamAutoPlayEvaluation {
            stream: preferred_ready.cloned(),
            ready_streams: preferred_ready.into_iter().cloned().collect(),
            has_pending_debrid_candidate: preferred_ready.is_none()
                && binge_candidates
                    .iter()
                    .any(|stream| is_pending_debrid_auto_play(stream, request)),
        };
    }
    if request.mode == StreamAutoPlayMode::Manual {
        return StreamAutoPlayEvaluation::default();
    }
    let preferred = if request.prefer_binge_group_in_selection && !target.is_empty() {
        candidates
            .iter()
            .copied()
            .find(|stream| in_group(stream) && is_auto_playable(stream, request))
    } else {
        None
    };
    let matching: Vec<&StreamItem> = match request.mode {
        StreamAutoPlayMode::Manual => Vec::new(),
        StreamAutoPlayMode::FirstStream => candidates.clone(),
        StreamAutoPlayMode::RegexMatch => {
            let pattern = request.regex_pattern.trim();
            let Some(user) = user_regex(pattern) else {
                return StreamAutoPlayEvaluation::default();
            };
            // Words inside negative lookaheads `(?!...(a|b))` also exclude a stream anywhere.
            let exclusion = regex::Regex::new(r"\(\?![^)]*?\(([^)]+)\)").expect("exclusion regex");
            let words: Vec<String> = exclusion
                .captures_iter(pattern)
                .flat_map(|captures| {
                    captures[1]
                        .split('|')
                        .map(|word| word.trim().to_owned())
                        .collect::<Vec<_>>()
                })
                .filter(|word| !word.is_empty())
                .collect();
            let exclude = (!words.is_empty()).then(|| {
                RegexBuilder::new(&format!(
                    r"\b({})\b",
                    words
                        .iter()
                        .map(|word| regex::escape(word))
                        .collect::<Vec<_>>()
                        .join("|")
                ))
                .case_insensitive(true)
                .build()
                .expect("exclusion words")
            });
            candidates
                .iter()
                .copied()
                .filter(|stream| {
                    let text = format!(
                        "{} {} {} {} {}",
                        stream.addon_name,
                        stream.name.as_deref().unwrap_or_default(),
                        stream.label(),
                        stream.description.as_deref().unwrap_or_default(),
                        stream.playable_direct_url().unwrap_or_default()
                    );
                    user.is_match(&text).unwrap_or(false)
                        && exclude.as_ref().is_none_or(|exclude| !exclude.is_match(&text))
                })
                .collect()
        }
    };
    if matching.is_empty() && preferred.is_none() {
        return StreamAutoPlayEvaluation::default();
    }
    let mut ready: Vec<StreamItem> = preferred.into_iter().cloned().collect();
    for stream in &matching {
        if is_auto_playable(stream, request) && preferred.is_none_or(|preferred| preferred != *stream) {
            ready.push((*stream).clone());
        }
    }
    if let Some(selected) = ready.first().cloned() {
        return StreamAutoPlayEvaluation {
            stream: Some(selected),
            ready_streams: ready,
            has_pending_debrid_candidate: false,
        };
    }
    StreamAutoPlayEvaluation {
        ready_streams: ready,
        stream: None,
        has_pending_debrid_candidate: matching
            .iter()
            .any(|stream| is_pending_debrid_auto_play(stream, request)),
    }
}

#[cfg(test)]
mod tests;
