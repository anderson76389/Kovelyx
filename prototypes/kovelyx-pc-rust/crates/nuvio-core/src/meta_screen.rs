//! Detail page (meta screen) settings.
//!
//! Ported literally from NuvioDesktop (`upstream/Dev` @ `3bc13a527`):
//! `features/details/MetaScreenSettingsRepository.kt` (section keys and definitions, the stored
//! JSON payload, normalization, reordering, tab groups, `resetToDefaults`),
//! `features/details/EpisodeRatingsVisibility.kt` and
//! `desktopMain/features/details/MetaScreenSettingsStorage.desktop.kt` (the profile-scoped
//! `meta_screen_settings` key holding one JSON payload). The localized titles and descriptions
//! live in the UI.

use std::collections::HashMap;

use serde::Deserialize;
use serde::Serialize;

/// The profile-scoped store key (`ProfileScopedKey.of("meta_screen_settings")`).
pub const STORAGE_KEY: &str = "meta_screen_settings";

/// Most sections one tab group may hold (`setTabGroup`).
pub const MAX_SECTIONS_PER_TAB_GROUP: usize = 3;

/// `MetaScreenSectionKey`; the serde names are the Kotlin enum names stored in the payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MetaScreenSectionKey {
    Actions,
    Overview,
    Production,
    Cast,
    Comments,
    Trailers,
    Episodes,
    Details,
    Collection,
    MoreLikeThis,
}

impl MetaScreenSectionKey {
    /// `MetaScreenSectionKey.valueOf`.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "ACTIONS" => Self::Actions,
            "OVERVIEW" => Self::Overview,
            "PRODUCTION" => Self::Production,
            "CAST" => Self::Cast,
            "COMMENTS" => Self::Comments,
            "TRAILERS" => Self::Trailers,
            "EPISODES" => Self::Episodes,
            "DETAILS" => Self::Details,
            "COLLECTION" => Self::Collection,
            "MORE_LIKE_THIS" => Self::MoreLikeThis,
            _ => return None,
        })
    }

    /// `MetaScreenSectionKey.name`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Actions => "ACTIONS",
            Self::Overview => "OVERVIEW",
            Self::Production => "PRODUCTION",
            Self::Cast => "CAST",
            Self::Comments => "COMMENTS",
            Self::Trailers => "TRAILERS",
            Self::Episodes => "EPISODES",
            Self::Details => "DETAILS",
            Self::Collection => "COLLECTION",
            Self::MoreLikeThis => "MORE_LIKE_THIS",
        }
    }

    /// `canBeTabbed`: every section but Actions and Overview.
    pub fn can_be_tabbed(self) -> bool {
        self != Self::Actions && self != Self::Overview
    }

    /// `desktopHeroOwnedMetaSectionKeys`: drawn by the desktop hero, so hidden from the list.
    pub fn is_desktop_hero_owned(self) -> bool {
        matches!(self, Self::Actions | Self::Overview)
    }
}

/// `MetaScreenSettingsRepository.definitions`, in their default order.
pub const DEFINITIONS: [MetaScreenSectionKey; 10] = [
    MetaScreenSectionKey::Actions,
    MetaScreenSectionKey::Overview,
    MetaScreenSectionKey::Episodes,
    MetaScreenSectionKey::Production,
    MetaScreenSectionKey::Cast,
    MetaScreenSectionKey::Comments,
    MetaScreenSectionKey::Trailers,
    MetaScreenSectionKey::Details,
    MetaScreenSectionKey::Collection,
    MetaScreenSectionKey::MoreLikeThis,
];

/// `MetaScreenBackgroundMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MetaScreenBackgroundMode {
    Normal,
    Cinematic,
    #[default]
    DominantColor,
}

impl MetaScreenBackgroundMode {
    /// `parse`: case-insensitive stored names.
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw?.to_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "cinematic" => Some(Self::Cinematic),
            "dominant_color" => Some(Self::DominantColor),
            _ => None,
        }
    }

    /// `persist`.
    pub fn persist(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Cinematic => "cinematic",
            Self::DominantColor => "dominant_color",
        }
    }

    /// `usesBackdropBackground`.
    pub fn uses_backdrop_background(self) -> bool {
        self != Self::Normal
    }

    /// `fromLegacyCinematic`.
    pub fn from_legacy_cinematic(enabled: bool) -> Self {
        if enabled { Self::Cinematic } else { Self::default() }
    }
}

/// `MetaEpisodeCardStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MetaEpisodeCardStyle {
    #[default]
    Horizontal,
    List,
}

impl MetaEpisodeCardStyle {
    /// `parse`: case-insensitive stored names.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_lowercase().as_str() {
            "horizontal" => Some(Self::Horizontal),
            "list" => Some(Self::List),
            _ => None,
        }
    }

    /// `persist`.
    pub fn persist(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::List => "list",
        }
    }
}

/// `EpisodeRatingsVisibility`; the serde names are the Kotlin enum names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EpisodeRatingsVisibility {
    #[default]
    ShowAll,
    HideEpisodes,
    HideUnwatchedEpisodes,
}

impl EpisodeRatingsVisibility {
    /// `parse`: the exact enum name, otherwise `SHOW_ALL`.
    pub fn parse(value: &str) -> Self {
        match value {
            "HIDE_EPISODES" => Self::HideEpisodes,
            "HIDE_UNWATCHED_EPISODES" => Self::HideUnwatchedEpisodes,
            _ => Self::ShowAll,
        }
    }

    /// `name`.
    pub fn name(self) -> &'static str {
        match self {
            Self::ShowAll => "SHOW_ALL",
            Self::HideEpisodes => "HIDE_EPISODES",
            Self::HideUnwatchedEpisodes => "HIDE_UNWATCHED_EPISODES",
        }
    }

    /// `showRatings`.
    pub fn show_ratings(self) -> bool {
        self != Self::HideEpisodes
    }

    /// `showRating(isWatched)`.
    pub fn show_rating(self, is_watched: bool) -> bool {
        match self {
            Self::ShowAll => true,
            Self::HideEpisodes => false,
            Self::HideUnwatchedEpisodes => is_watched,
        }
    }
}

/// `StoredMetaScreenSectionPreference` (Kotlin field names, `tabGroup` written as `null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSectionPreference {
    key: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    order: i32,
    #[serde(default)]
    tab_group: Option<i32>,
}

/// `StoredMetaScreenSettingsPayload`, fields in declaration order.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredPayload {
    #[serde(default)]
    items: Vec<StoredSectionPreference>,
    #[serde(default)]
    background_mode: Option<String>,
    #[serde(rename = "cinematicBackground", default)]
    cinematic_background: bool,
    #[serde(default)]
    hero_trailer_playback: bool,
    #[serde(rename = "tvStyleLayout", default)]
    tab_layout: bool,
    #[serde(rename = "episodeCardStyle", default = "default_episode_card_style")]
    episode_card_style: String,
    #[serde(default)]
    blur_unwatched_episodes: bool,
    #[serde(default)]
    poster_transition_enabled: bool,
    #[serde(default = "default_true")]
    show_overall_ratings: bool,
    #[serde(default = "default_episode_ratings_visibility")]
    episode_ratings_visibility: String,
}

fn default_true() -> bool {
    true
}

fn default_episode_card_style() -> String {
    "horizontal".to_string()
}

fn default_episode_ratings_visibility() -> String {
    EpisodeRatingsVisibility::ShowAll.name().to_string()
}

/// `MetaScreenSectionItem` without its localized title and description.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaScreenSectionItem {
    pub key: MetaScreenSectionKey,
    pub enabled: bool,
    pub order: i32,
    pub tab_group: Option<i32>,
}

impl MetaScreenSectionItem {
    /// `tabGroupForRendering`: list-style episodes never join a tab group.
    pub fn tab_group_for_rendering(&self, episode_card_style: MetaEpisodeCardStyle) -> Option<i32> {
        if self.key == MetaScreenSectionKey::Episodes && episode_card_style == MetaEpisodeCardStyle::List {
            None
        } else {
            self.tab_group
        }
    }
}

/// `MetaScreenSettingsUiState`: the sections in their order and every appearance option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaScreenSettings {
    pub items: Vec<MetaScreenSectionItem>,
    pub background_mode: MetaScreenBackgroundMode,
    pub cinematic_background: bool,
    pub hero_trailer_playback: bool,
    pub tab_layout: bool,
    pub episode_card_style: MetaEpisodeCardStyle,
    pub blur_unwatched_episodes: bool,
    pub poster_transition_enabled: bool,
    pub show_overall_ratings: bool,
    pub episode_ratings_visibility: EpisodeRatingsVisibility,
}

impl Default for MetaScreenSettings {
    /// The state after `ensureLoaded` with nothing stored (every section, default order).
    fn default() -> Self {
        Self::from_parts(HashMap::new(), Options::default())
    }
}

/// The repository's scalar fields.
#[derive(Debug, Clone, Copy)]
struct Options {
    background_mode: MetaScreenBackgroundMode,
    hero_trailer_playback: bool,
    tab_layout: bool,
    episode_card_style: MetaEpisodeCardStyle,
    blur_unwatched_episodes: bool,
    poster_transition_enabled: bool,
    show_overall_ratings: bool,
    episode_ratings_visibility: EpisodeRatingsVisibility,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            background_mode: MetaScreenBackgroundMode::default(),
            hero_trailer_playback: false,
            tab_layout: false,
            episode_card_style: MetaEpisodeCardStyle::Horizontal,
            blur_unwatched_episodes: false,
            poster_transition_enabled: false,
            show_overall_ratings: true,
            episode_ratings_visibility: EpisodeRatingsVisibility::ShowAll,
        }
    }
}

/// One `MetaScreenSettingsRepository` setter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MetaScreenSettingsChange {
    BackgroundMode {
        mode: MetaScreenBackgroundMode,
    },
    PosterTransitionEnabled {
        enabled: bool,
    },
    HeroTrailerPlayback {
        enabled: bool,
    },
    TabLayout {
        enabled: bool,
    },
    EpisodeCardStyle {
        style: MetaEpisodeCardStyle,
    },
    BlurUnwatchedEpisodes {
        enabled: bool,
    },
    ShowOverallRatings {
        enabled: bool,
    },
    EpisodeRatingsVisibility {
        visibility: EpisodeRatingsVisibility,
    },
    Enabled {
        key: MetaScreenSectionKey,
        enabled: bool,
    },
    TabGroup {
        key: MetaScreenSectionKey,
        group: Option<i32>,
    },
    Move {
        from: MetaScreenSectionKey,
        to: MetaScreenSectionKey,
    },
    Reset,
}

impl MetaScreenSettings {
    /// `ensureLoaded`: blank or malformed payloads fall back to the defaults; an unknown
    /// background mode falls back to the legacy `cinematicBackground` flag; sections with an
    /// unknown key are dropped and the rest normalized (missing sections join at the end in
    /// definition order, orders renumbered).
    pub fn decode(payload: Option<&str>) -> Self {
        let parsed = payload
            .map(str::trim)
            .filter(|payload| !payload.is_empty())
            .and_then(|payload| serde_json::from_str::<StoredPayload>(payload).ok());
        let Some(parsed) = parsed else {
            return Self::default();
        };
        let options = Options {
            background_mode: MetaScreenBackgroundMode::parse(parsed.background_mode.as_deref())
                .unwrap_or_else(|| {
                    MetaScreenBackgroundMode::from_legacy_cinematic(parsed.cinematic_background)
                }),
            hero_trailer_playback: parsed.hero_trailer_playback,
            tab_layout: parsed.tab_layout,
            episode_card_style: MetaEpisodeCardStyle::parse(&parsed.episode_card_style)
                .unwrap_or(MetaEpisodeCardStyle::Horizontal),
            blur_unwatched_episodes: parsed.blur_unwatched_episodes,
            poster_transition_enabled: parsed.poster_transition_enabled,
            show_overall_ratings: parsed.show_overall_ratings,
            episode_ratings_visibility: EpisodeRatingsVisibility::parse(&parsed.episode_ratings_visibility),
        };
        // `associate`-style map: a repeated key keeps its last entry.
        let preferences = parsed
            .items
            .into_iter()
            .filter_map(|item| {
                let key = MetaScreenSectionKey::from_name(&item.key)?;
                Some((key, item))
            })
            .collect();
        Self::from_parts(preferences, options)
    }

    /// `normalizePreferences` + `publish`.
    fn from_parts(
        preferences: HashMap<MetaScreenSectionKey, StoredSectionPreference>,
        options: Options,
    ) -> Self {
        let mut ordered = DEFINITIONS.to_vec();
        // `sortedBy` is stable: missing sections keep their definition order at the end.
        ordered.sort_by_key(|key| preferences.get(key).map_or(i32::MAX, |stored| stored.order));
        let items = ordered
            .into_iter()
            .enumerate()
            .map(|(index, key)| {
                let stored = preferences.get(&key);
                MetaScreenSectionItem {
                    key,
                    enabled: stored.is_none_or(|stored| stored.enabled),
                    order: index as i32,
                    tab_group: stored.and_then(|stored| stored.tab_group),
                }
            })
            .collect();
        Self {
            items,
            background_mode: options.background_mode,
            cinematic_background: options.background_mode.uses_backdrop_background(),
            hero_trailer_playback: options.hero_trailer_playback,
            tab_layout: options.tab_layout,
            episode_card_style: options.episode_card_style,
            blur_unwatched_episodes: options.blur_unwatched_episodes,
            poster_transition_enabled: options.poster_transition_enabled,
            show_overall_ratings: options.show_overall_ratings,
            episode_ratings_visibility: options.episode_ratings_visibility,
        }
    }

    /// The JSON written by `persist` (every field, as `encodeDefaults = true`).
    pub fn encode(&self) -> String {
        let payload = StoredPayload {
            items: self
                .items
                .iter()
                .map(|item| StoredSectionPreference {
                    key: item.key.name().to_string(),
                    enabled: item.enabled,
                    order: item.order,
                    tab_group: item.tab_group,
                })
                .collect(),
            background_mode: Some(self.background_mode.persist().to_string()),
            cinematic_background: self.background_mode.uses_backdrop_background(),
            hero_trailer_playback: self.hero_trailer_playback,
            tab_layout: self.tab_layout,
            episode_card_style: self.episode_card_style.persist().to_string(),
            blur_unwatched_episodes: self.blur_unwatched_episodes,
            poster_transition_enabled: self.poster_transition_enabled,
            show_overall_ratings: self.show_overall_ratings,
            episode_ratings_visibility: self.episode_ratings_visibility.name().to_string(),
        };
        serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string())
    }

    /// Whether `key` is shown (`items.any { it.key == key && it.enabled }`).
    pub fn is_enabled(&self, key: MetaScreenSectionKey) -> bool {
        self.items.iter().any(|item| item.key == key && item.enabled)
    }

    /// Applies one repository setter; a refused change (a full tab group, an untabbable
    /// section, an unknown move) leaves the settings unchanged.
    pub fn apply(&mut self, change: MetaScreenSettingsChange) {
        match change {
            MetaScreenSettingsChange::BackgroundMode { mode } => {
                self.background_mode = mode;
                self.cinematic_background = mode.uses_backdrop_background();
            }
            MetaScreenSettingsChange::PosterTransitionEnabled { enabled } => {
                self.poster_transition_enabled = enabled
            }
            MetaScreenSettingsChange::HeroTrailerPlayback { enabled } => self.hero_trailer_playback = enabled,
            MetaScreenSettingsChange::TabLayout { enabled } => self.tab_layout = enabled,
            MetaScreenSettingsChange::EpisodeCardStyle { style } => self.episode_card_style = style,
            MetaScreenSettingsChange::BlurUnwatchedEpisodes { enabled } => {
                self.blur_unwatched_episodes = enabled
            }
            MetaScreenSettingsChange::ShowOverallRatings { enabled } => self.show_overall_ratings = enabled,
            MetaScreenSettingsChange::EpisodeRatingsVisibility { visibility } => {
                self.episode_ratings_visibility = visibility;
            }
            MetaScreenSettingsChange::Enabled { key, enabled } => {
                if let Some(item) = self.items.iter_mut().find(|item| item.key == key) {
                    item.enabled = enabled;
                }
            }
            MetaScreenSettingsChange::TabGroup { key, group } => self.set_tab_group(key, group),
            MetaScreenSettingsChange::Move { from, to } => self.move_by_key(from, to),
            MetaScreenSettingsChange::Reset => *self = Self::default(),
        }
    }

    /// `setTabGroup`: only tabbable sections, at most three per group.
    fn set_tab_group(&mut self, key: MetaScreenSectionKey, group: Option<i32>) {
        if !key.can_be_tabbed() {
            return;
        }
        if let Some(group) = group {
            let members = self
                .items
                .iter()
                .filter(|item| item.tab_group == Some(group) && item.key != key)
                .count();
            if members >= MAX_SECTIONS_PER_TAB_GROUP {
                return;
            }
        }
        if let Some(item) = self.items.iter_mut().find(|item| item.key == key) {
            item.tab_group = group;
        }
    }

    /// `moveByKey`: moves `from` to `to`'s position and renumbers the orders.
    fn move_by_key(&mut self, from: MetaScreenSectionKey, to: MetaScreenSectionKey) {
        if from == to {
            return;
        }
        let Some(from_index) = self.items.iter().position(|item| item.key == from) else {
            return;
        };
        let Some(to_index) = self.items.iter().position(|item| item.key == to) else {
            return;
        };
        let item = self.items.remove(from_index);
        self.items.insert(to_index, item);
        for (index, item) in self.items.iter_mut().enumerate() {
            item.order = index as i32;
        }
    }
}

#[cfg(test)]
mod tests;
