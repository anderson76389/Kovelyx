//! Video players installed on this computer. Finding them, starting them and following their progress
//! is the release's own code (`nuvio-gpui-tracking`); this file decides when a stream goes to one.
use super::{Data, Result, engine::Prepared, setting_values::Values};
use nuvio_core::streams::{StreamItem, sanitize_playback_headers};
use nuvio_gpui_tracking::external_player as release;
pub(crate) use nuvio_gpui_tracking::external_player::{
    ExternalPlaybackRequest, ExternalPlayerApp as App, ExternalPlayerOpenResult as Opened,
};
use nuvio_trackers::WatchProgressPlaybackSession;
use std::{collections::HashMap, path::PathBuf};

pub(crate) const ENABLED: &str = "desktop_external_player_enabled";
pub(crate) const SELECTED: &str = "desktop_external_player_id";
pub(crate) const FORWARD_SUBTITLES: &str = "external_player_forward_subtitles";

/// Which player a stream was asked to open in, whatever the profile prefers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    Outside,
    Here,
}

/// `effectivePlayerSettings`: the saved choice, as far as its player is still installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preference {
    /// Streams open outside by themselves.
    pub(crate) on: bool,
    /// The chosen player, or else the first one there is.
    pub(crate) app: Option<App>,
    /// Subtitles go along. Only some players take them.
    pub(crate) subtitles: bool,
}
impl Preference {
    pub(crate) fn of(values: &Values, installed: &[App]) -> Self {
        let id = values.raw(SELECTED);
        let chosen = installed.iter().find(|app| Some(&app.id) == id.as_ref());
        let app = chosen.or(installed.first()).cloned();
        Self {
            on: values.flag(ENABLED, false) && chosen.is_some(),
            subtitles: values.flag(FORWARD_SUBTITLES, false)
                && app.as_ref().is_none_or(|app| app.supports_playback_options),
            app,
        }
    }

    /// `externalPlayerUsable`: the player can open the stream as it is listed.
    pub(crate) fn can_open(&self, row: &StreamItem) -> bool {
        let torrent = row.needs_local_debrid_resolve() && row.p2p_info_hash().is_some();
        self.app
            .as_ref()
            .is_some_and(|app| app.accepts_headers(&headers(row)))
            && row.server_target.is_none()
            && row.behavior_hints.clear_keys.is_none()
            && !torrent
    }
}

fn headers(row: &StreamItem) -> HashMap<String, String> {
    sanitize_playback_headers(row.request_headers())
        .into_iter()
        .collect()
}

impl Data {
    /// The players there are. It asks the system, so not on the thread that draws.
    pub(crate) fn external_players(&self) -> Vec<App> {
        release::external_players_list(self.tracking().api(), None).unwrap_or_default()
    }

    pub(crate) fn external_preference(&self) -> Result<Preference> {
        let values = self.setting_values(&[ENABLED, SELECTED, FORWARD_SUBTITLES])?;
        Ok(Preference::of(&values, &self.external_players()))
    }

    /// `selectCustomPlayer`: the program the user picked, or `None` when it cannot be one.
    pub(crate) async fn add_external_player(&self, program: PathBuf) -> Option<App> {
        nuvio_gpui_tracking::picked(program);
        let added = release::external_player_select_custom(self.tracking().api()).await;
        added.ok().flatten()
    }

    /// What the other player would be given of what was prepared, and whether streams go there by
    /// themselves. `None` when only Nuvio can play it.
    pub(crate) async fn outside_request(
        &self,
        row: &StreamItem,
        prepared: &Prepared,
        session: &WatchProgressPlaybackSession,
    ) -> Option<(ExternalPlaybackRequest, bool)> {
        // Torrents and media servers play through Nuvio itself.
        if prepared.torrent.is_some() || prepared.server.is_some() {
            return None;
        }
        let data = self.clone();
        let preference = tokio::task::spawn_blocking(move || data.external_preference());
        let preference = preference.await.ok()?.ok()?;
        let app = preference.app.as_ref()?;
        // The link that was found has headers of its own.
        let split = |line: &String| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        };
        let headers: HashMap<_, _> = prepared.headers.iter().filter_map(split).collect();
        if row.behavior_hints.clear_keys.is_some() || !app.accepts_headers(&headers) {
            return None;
        }
        let request = ExternalPlaybackRequest {
            source_url: prepared.url.clone(),
            title: session.title.clone(),
            stream_title: row.name.clone().or_else(|| row.title.clone()),
            source_headers: headers,
            resume_position_ms: 0,
            subtitles: None,
            season: session.season_number,
            episode: session.episode_number,
            episode_title: session.episode_title.clone().filter(|title| !title.is_empty()),
            skip_segments_json: None,
            content_end_seconds: None,
            duration_ms: None,
            playback_session: Some(session.clone()),
            behavior_hints: Some(row.behavior_hints.clone()),
            force_external: false,
        };
        Some((request, preference.on))
    }

    /// Opens a download in the other player, when what plays goes there by itself.
    pub(crate) async fn download_outside(
        &self,
        file: &nuvio_core::PlayerInitConfig,
        session: &WatchProgressPlaybackSession,
    ) -> Option<Opened> {
        let prepared = Prepared {
            url: file.source_url.clone(),
            file: None,
            headers: Vec::new(),
            torrent: None,
            usenet: None,
            server: None,
            link: None,
        };
        let row = StreamItem::default();
        let request = self.outside_request(&row, &prepared, session);
        let (mut request, _) = request.await.filter(|(_, by_itself)| *by_itself)?;
        request.resume_position_ms = file.initial_position_ms;
        Some(self.go_outside(request).await)
    }

    pub(crate) async fn go_outside(&self, request: ExternalPlaybackRequest) -> Opened {
        let profile = self.tracking();
        let opened = release::external_player_open(profile.app(), profile.api(), request).await;
        opened.unwrap_or(Opened::Failed)
    }

    /// Goes on in the other player with what plays here (`open_in_external_player`).
    pub(crate) async fn go_on_outside(&self, mut request: ExternalPlaybackRequest) -> Opened {
        // The subtitles that are here go along, and no others are looked for.
        let data = self.clone();
        let preference = tokio::task::spawn_blocking(move || data.external_preference()).await;
        if preference.is_ok_and(|preference| preference.is_ok_and(|preference| preference.subtitles)) {
            let subtitles = self.tracking().playing_subtitles();
            request.subtitles = (!subtitles.is_empty()).then_some(subtitles);
        }
        let profile = self.tracking();
        release::open_external_for_player(&profile.app(), &profile.api().shared(), request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, options: bool) -> App {
        App {
            id: id.into(),
            name: id.to_uppercase(),
            supported_headers: vec!["referer".into()],
            supports_playback_options: options,
        }
    }
    fn values(id: &str) -> Values {
        let mut values = Values::default();
        values.apply(&[
            (ENABLED, Some("true".into())),
            (SELECTED, (!id.is_empty()).then(|| id.to_owned())),
            (FORWARD_SUBTITLES, Some("true".into())),
        ]);
        values
    }

    #[test]
    fn a_player_that_is_gone_gives_way_to_the_first_and_streams_stay_here() {
        let installed = [app("one", false), app("two", true)];
        let chosen = Preference::of(&values("two"), &installed);
        assert!(chosen.on && chosen.subtitles);
        assert_eq!(chosen.app.unwrap().id, "two");
        let gone = Preference::of(&values("three"), &installed);
        assert!(!gone.on && !gone.subtitles);
        assert_eq!(gone.app.unwrap().id, "one");
        assert_eq!(Preference::of(&values("two"), &[]).app, None);
    }

    #[test]
    fn only_what_the_player_can_open_is_offered() {
        let preference = Preference::of(&values("one"), &[app("one", true)]);
        let mut row = StreamItem {
            url: Some("https://media.example.test/film.mkv".into()),
            ..Default::default()
        };
        assert!(preference.can_open(&row));
        let mut keys = row.clone();
        keys.behavior_hints.clear_keys = Some(Default::default());
        assert!(!preference.can_open(&keys));
        row.url = None;
        row.info_hash = Some("a".repeat(40));
        assert!(!preference.can_open(&row));
    }
}
