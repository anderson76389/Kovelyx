//! Only typed presentation fields are writable here. Keep unrecognized shared fallback settings
//! intact and use the database's scoped transaction so independent preference edits commute.
use super::*;
use nuvio_core::poster::PosterCardStyle;
use nuvio_trackers::progress::is_series_like;
#[derive(Clone, Copy)]
pub(crate) enum Edit {
    Hover(bool),
    Delay(i32),
    Width(i32),
    Landscape(bool),
    LandscapeLogo(bool),
    LibraryBadge(bool),
    Moving(nuvio_core::poster::AnimatedArtworkMode),
    Labels(bool),
    Radius(i32),
    HeroLink(bool),
    Trailer(bool),
    TrailerSound(bool),
    /// The second a trailer over a card starts at.
    TrailerStart(i32),
    HomeBackground(nuvio_core::meta_screen::MetaScreenBackgroundMode),
    /// The cards as they come. What has a page of its own stays.
    Reset,
}
impl Data {
    pub(crate) fn edit_poster(&self, edit: Edit) -> Result<PosterCardStyle> {
        if matches!(edit, Edit::Reset) {
            return self.change_poster(|map, style| {
                let reset = serde_json::to_value(style.reset_to_defaults());
                if let Ok(serde_json::Value::Object(reset)) = reset {
                    map.extend(reset);
                }
            });
        }
        let (key, value) = match edit {
            Edit::Hover(enabled) => ("hoverPreviewEnabled", serde_json::Value::from(enabled)),
            Edit::Delay(ms) if (500..=5000).contains(&ms) && ms % 500 == 0 => {
                ("hoverPreviewOpenDelayMillis", ms.into())
            }
            Edit::Width(dp) if [104, 112, 120, 126, 134, 140].contains(&dp) => ("widthDp", dp.into()),
            Edit::Landscape(enabled) => ("catalogLandscapeModeEnabled", enabled.into()),
            Edit::LandscapeLogo(enabled) => ("alwaysShowLandscapeClearlogo", enabled.into()),
            Edit::LibraryBadge(enabled) => ("showLibraryBadge", enabled.into()),
            Edit::Moving(mode) => ("animatedArtworkMode", serde_json::to_value(mode).map_err(err)?),
            Edit::Labels(visible) => ("hideLabelsEnabled", (!visible).into()),
            Edit::Radius(r) if (0..=32).contains(&r) => ("cornerRadiusDp", r.into()),
            Edit::HeroLink(enabled) => ("homeHeroTrailerEnabled", enabled.into()),
            Edit::Trailer(enabled) => ("hoverPreviewTrailerEnabled", enabled.into()),
            Edit::TrailerSound(enabled) => ("hoverPreviewTrailerSoundEnabled", enabled.into()),
            Edit::TrailerStart(second) if (0..=5).contains(&second) => {
                ("hoverPreviewTrailerStartSeconds", second.into())
            }
            Edit::HomeBackground(mode) => (
                "homeBackgroundMode",
                match mode {
                    nuvio_core::meta_screen::MetaScreenBackgroundMode::Normal => "Normal",
                    nuvio_core::meta_screen::MetaScreenBackgroundMode::Cinematic => "Cinematic",
                    nuvio_core::meta_screen::MetaScreenBackgroundMode::DominantColor => "DominantColor",
                }
                .into(),
            ),
            _ => return Err("Unsupported poster style value.".into()),
        };
        self.change_poster(move |map, _| {
            if let Edit::Width(dp) = edit {
                map.insert("heightDp".into(), (dp * 3 / 2).into());
            }
            map.insert(key.into(), value);
        })
    }

    /// Changes the stored style. Fields other versions keep in it stay.
    fn change_poster(
        &self,
        change: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>, PosterCardStyle),
    ) -> Result<PosterCardStyle> {
        self.db
            .update_poster_style(self.profile, move |map| {
                let style = |map: &serde_json::Map<String, serde_json::Value>| {
                    serde_json::from_value::<PosterCardStyle>(serde_json::Value::Object(map.clone()))
                };
                let current = style(map).unwrap_or_default().normalized();
                change(map, current);
                let stored =
                    serde_json::to_value(map).map_err(|e| nuvio_storage::StorageError::Io(e.to_string()))?;
                serde_json::from_value::<PosterCardStyle>(stored)
                    .map(PosterCardStyle::normalized)
                    .map_err(|_| nuvio_storage::StorageError::Io("Invalid poster preferences".into()))
            })
            .map_err(err)
    }
}
/// `CardDepthStyleRepository`: an edge of light and a sheen over cards. Off unless chosen.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct CardDepth {
    pub enabled: bool,
    pub edge_strength: i64,
    pub sheen_strength: i64,
    pub edge_coverage: i64,
    pub posters_enabled: bool,
    pub continue_watching_enabled: bool,
    pub episode_cards_enabled: bool,
    pub cast_enabled: bool,
    pub trailers_enabled: bool,
}
impl Default for CardDepth {
    fn default() -> Self {
        Self {
            enabled: false,
            edge_strength: 28,
            sheen_strength: 10,
            edge_coverage: 0,
            posters_enabled: true,
            continue_watching_enabled: true,
            episode_cards_enabled: true,
            cast_enabled: true,
            trailers_enabled: true,
        }
    }
}
impl CardDepth {
    pub(crate) const KEY: &str = "card_depth_style";
    pub(crate) fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
    pub(crate) fn load(db: &Database, profile: i32) -> Self {
        db.get_setting(&nuvio_storage::profile_setting_key(Self::KEY, profile))
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }
}

/// The titles whose posters carry the watched mark, movies and whole series alike.
#[derive(Default)]
pub(super) struct WatchedPosters(std::collections::HashSet<String>);
impl WatchedPosters {
    pub(super) fn of(state: &WatchedState) -> Self {
        let (titles, series) = state.poster_keys();
        let known = |key: &str| {
            let (kind, id) = key.strip_suffix(":-1:-1")?.split_once(':')?;
            Some((is_series_like(kind, true), watched_poster_key(kind, id)))
        };
        let titles = titles.iter().filter_map(|key| known(key));
        let series = series
            .iter()
            .filter_map(|key| known(key))
            .filter(|(series, _)| *series);
        Self(titles.chain(series).map(|(_, key)| key).collect())
    }
}

/// `watchedItemTypeAliases`: sources name the same kind of title in several ways.
fn watched_poster_key(kind: &str, id: &str) -> String {
    let kind = kind.trim().to_ascii_lowercase();
    let group = match kind.as_str() {
        "film" => "movie",
        kind if is_series_like(kind, true) => "series",
        kind => kind,
    };
    format!("{group}:{}", id.trim())
}

impl Data {
    /// Called wherever the watched history has just been read or changed.
    pub(super) fn show_watched_posters(&self, state: &WatchedState) {
        if let Ok(mut posters) = self.poster_watched.write() {
            *posters = WatchedPosters::of(state);
        }
    }
    pub(crate) fn poster_watched(&self, kind: &str, id: &str) -> bool {
        self.poster_watched
            .read()
            .is_ok_and(|posters| posters.0.contains(&watched_poster_key(kind, id)))
    }

    /// `togglePosterWatched`: a film by itself, a series with all its released episodes.
    pub(crate) async fn toggle_poster_watched(&self, item: &MetaPreview) -> Result<()> {
        self.tracking().toggle_poster(item).await?;
        self.show_watched_posters(&self.shown_history()?);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watched_posters_know_every_name_of_a_kind() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let data = Data::new(db.clone(), 1, 1).unwrap();
        let film = MetaDetails {
            id: "tt1".into(),
            kind: "movie".into(),
            ..Default::default()
        };
        data.toggle_title_watched(&film, None).unwrap();
        assert!(data.poster_watched("movie", "tt1") && data.poster_watched("Film", "tt1"));
        assert!(!data.poster_watched("series", "tt1") && !data.poster_watched("movie", "tt2"));
        data.toggle_title_watched(&film, None).unwrap();
        assert!(!data.poster_watched("movie", "tt1"));
    }

    #[test]
    fn card_depth_is_off_until_chosen() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        assert_eq!(CardDepth::load(&db, 1), CardDepth::default());
        db.set_setting("card_depth_style", r#"{"enabled":true,"edgeStrength":40}"#)
            .unwrap();
        let depth = CardDepth::load(&db, 1);
        assert!(
            depth.enabled && depth.posters_enabled && depth.edge_strength == 40 && depth.sheen_strength == 10
        );
    }
    #[test]
    fn changes_preserve_unrecognized_and_concurrent_profile_fields() {
        let db = Arc::new(Database::open_in_memory().unwrap());
        let main = Data::new(db.clone(), 1, 1).unwrap();
        let other = Data::new(db.clone(), 2, 1).unwrap();
        let key = nuvio_storage::profile_setting_key("poster_card_style", 1);
        db.set_setting(&key, r#"{"unknownFutureFlag":42}"#).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| main.edit_poster(Edit::Hover(false)).unwrap());
            s.spawn(|| main.edit_poster(Edit::Delay(1000)).unwrap());
        });
        assert!(main.edit_poster(Edit::Delay(17)).is_err());
        assert!(main.edit_poster(Edit::Width(4096)).is_err());
        assert_eq!(main.edit_poster(Edit::Width(140)).unwrap().height_dp, 210);
        assert!(
            main.edit_poster(Edit::Landscape(true))
                .unwrap()
                .catalog_landscape_mode_enabled
        );
        assert_eq!(other.poster.width_dp, 126);
        let mode = main
            .edit_poster(Edit::HomeBackground(
                nuvio_core::meta_screen::MetaScreenBackgroundMode::DominantColor,
            ))
            .unwrap();
        assert_eq!(mode.home_background_mode, "DominantColor");
        assert_eq!(
            Data::new(db.clone(), 1, 1).unwrap().poster.home_background_mode,
            "DominantColor"
        );
        assert_eq!(
            Data::new(db.clone(), 2, 1).unwrap().poster.home_background_mode,
            "Normal"
        );
        assert!(
            main.edit_poster(Edit::LandscapeLogo(true))
                .unwrap()
                .always_show_landscape_clearlogo
        );
        assert!(
            !main
                .edit_poster(Edit::LibraryBadge(false))
                .unwrap()
                .show_library_badge
        );
        let reopened = Data::new(db.clone(), 1, 1).unwrap();
        assert_eq!(reopened.poster.home_background_mode, "DominantColor");
        assert!(reopened.poster.always_show_landscape_clearlogo);
        assert!(!reopened.poster.show_library_badge);
        assert!(!other.poster.always_show_landscape_clearlogo);
        assert!(other.poster.show_library_badge);
        let updated = main.edit_poster(Edit::HeroLink(true)).unwrap();
        assert!(!updated.hover_preview_enabled);
        assert_eq!(updated.hover_preview_open_delay_millis, 1000);
        assert!(updated.home_hero_trailer_enabled);
        assert!(other.poster.hover_preview_enabled);
        assert_eq!(other.poster.hover_preview_open_delay_millis, 2000);
        let val: serde_json::Value = serde_json::from_str(&db.get_setting(&key).unwrap().unwrap()).unwrap();
        assert_eq!(val["unknownFutureFlag"], 42);
    }
}
