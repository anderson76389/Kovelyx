//! What the player says about the title it has open: the opening screen, the pause screen and the
//! lines above the timeline (`openingOverlay`, `pauseMetadataOverlay`, `metadata`).
use super::*;
use gpui::{Div, FontWeight, div, linear_color_stop, linear_gradient, px, rgb, rgba};
use nuvio_core::meta::MetaVideo;

/// The title, the episode and the result being played.
struct Playing<'a> {
    app: &'a Desktop,
    meta: &'a MetaDetails,
    episode: Option<&'a MetaVideo>,
    row: Option<&'a StreamItem>,
}

/// `S1 E2`.
pub(super) fn episode_code(video: &MetaVideo, cx: &gpui::App) -> Option<String> {
    use crate::locale_format::Arg;
    let (season, episode) = (video.season?, video.episode?);
    Some(crate::locale_format::text(
        cx,
        "compose_player_episode_code_full",
        "S%1$d E%2$d",
        &[Arg::Number(season), Arg::Number(episode)],
    ))
}

/// `S1 E2 • Title`.
pub(super) fn episode_title(video: &MetaVideo, cx: &gpui::App) -> String {
    use crate::locale_format::Arg;
    match (video.season, video.episode) {
        (Some(season), Some(episode)) if !video.title.trim().is_empty() => crate::locale_format::text(
            cx,
            "compose_player_episode_title_format",
            "S%1$d E%2$d • %3$s",
            &[Arg::Number(season), Arg::Number(episode), Arg::Text(&video.title)],
        ),
        _ => episode_code(video, cx).unwrap_or_else(|| video.title.clone()),
    }
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

impl Player {
    fn playing(&self) -> Option<Playing<'_>> {
        let app = self.desktop.as_ref()?;
        let (meta, video, _) = self.playback_route()?;
        Some(Playing {
            app,
            meta,
            episode: meta.videos.iter().find(|episode| episode.id == video),
            row: app.stream_page.playing.as_ref(),
        })
    }

    /// Covers the player until its first picture. `None` for a file without a title.
    pub(crate) fn opening_overlay(&self, width: f32, height: f32, cx: &Context<Self>) -> Option<Div> {
        let playing = self.playing()?;
        let torrent = super::torrents::opening(playing.app, Some(&self.output.playback), cx);
        let (said, progress) = torrent.unwrap_or_default();
        let message = self.interface.loading_status.then(|| match said {
            Some(said) => said.into(),
            None => crate::locale::tr(cx, "player_loading_starting", "Starting stream…").into(),
        });
        Some(streams::opening_scene(
            playing.meta,
            playing.app,
            (width, height),
            message,
            progress,
            false,
            cx,
        ))
    }

    /// `pauseMetadataOverlay`, five seconds after a pause.
    pub(crate) fn pause_overlay(&self, pad: f32, width: f32, height: f32, cx: &Context<Self>) -> Option<Div> {
        let playing = self.playing()?;
        // `.player.pip-mode .pause-*`: smaller, and without the description.
        let floating = self.is_floating();
        let (small, close) = (floating.then_some(11.), if floating { 2. } else { 10. });
        let measure = |low: f32, share: f32, high: f32| (width * share).clamp(low, high);
        let line = |size: f32, height: f32| div().text_size(px(size)).line_height(px(size * height));
        let logo = playing
            .app
            .data
            .as_ref()
            .and_then(|data| data.images.as_ref())
            .zip(playing.app.artwork.logo_url(playing.meta.logo.as_ref(), 640))
            .map(|(cache, url)| {
                let (wide, tall) = if floating {
                    ((width * 0.5).min(160.), 36.)
                } else {
                    ((width * 0.35).min(480.), (height * 0.15).clamp(120., 160.))
                };
                // The canvas centres its image, and the release puts it at the left edge.
                let aspect = playing.app.artwork.aspect(url, 640).unwrap_or(wide / tall);
                playing
                    .app
                    .artwork
                    .middle_logo(cache.clone(), url.clone(), 640)
                    .mt(px(if floating { 4. } else { 14. }))
                    .w(px((tall * aspect).min(wide)))
                    .h(px(tall))
            });
        let named = logo.is_none();
        let title = line(if floating { 15. } else { measure(38., 0.032, 54.) }, 1.1)
            .max_w(px((width * 0.35).min(540.)))
            .mt(px(if floating { 4. } else { 14. }))
            .font_weight(FontWeight::EXTRA_BOLD)
            .line_clamp(if floating { 1 } else { 2 })
            .child(playing.meta.name.clone());
        let code = playing
            .episode
            .and_then(|episode| episode_code(episode, cx))
            .or_else(|| Some(playing.row?.addon_name.clone()))
            .filter(|text| !text.trim().is_empty());
        let episode = playing
            .episode
            .and_then(|episode| filled(Some(&episode.title)))
            .map(str::to_owned);
        let description = playing
            .episode
            .and_then(|episode| filled(episode.overview.as_deref()))
            .or_else(|| filled(playing.meta.description.as_deref()))
            .or_else(|| filled(playing.row?.description.as_deref()))
            .filter(|_| !floating)
            .map(str::to_owned);
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(rgba(0x000000d9), 0.),
                    linear_color_stop(rgba(0x00000000), 1.),
                ))
                .flex()
                .flex_col()
                .items_start()
                .justify_end()
                .px(px(if floating { 14. } else { pad }))
                .pb(px(if floating { 60. } else { 100. }))
                .child(
                    line(small.unwrap_or_else(|| measure(17., 0.0125, 20.)), 1.3)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xb8b8b8))
                        .child(crate::locale::tr(
                            cx,
                            "compose_player_youre_watching",
                            "You're watching",
                        )),
                )
                .children(logo)
                .when(named, |column| column.child(title))
                .children(code.map(|text| {
                    line(small.unwrap_or_else(|| measure(18., 0.0125, 21.)), 1.35)
                        .mt(px(close))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(0xd1d5db))
                        .child(text)
                }))
                .children(episode.map(|text| {
                    line(small.unwrap_or_else(|| measure(24., 0.018, 30.)), 1.25)
                        .max_w(px((width * 0.35).min(540.)))
                        .mt(px(if floating { 2. } else { 12. }))
                        .font_weight(FontWeight::BOLD)
                        .line_clamp(2)
                        .child(text)
                }))
                .children(description.map(|text| {
                    div()
                        .w(px((width * 0.3).max(340.).min(width - 2. * pad)))
                        .mt(px(16.))
                        .text_size(px(measure(16., 0.0115, 19.)))
                        .line_height(px(26.))
                        .text_color(rgb(0xd6d6d6))
                        .line_clamp(6)
                        .child(text)
                })),
        )
    }

    /// Below the title: the episode, and while paused the source with its badges.
    pub(crate) fn playing_lines(&self, episode_size: f32, meta_size: f32, cx: &Context<Self>) -> Vec<Div> {
        let Some(playing) = self.playing() else {
            return Vec::new();
        };
        let line = |size: f32, height: f32| {
            div()
                .max_w(px(760.))
                .text_size(px(size))
                .line_height(px(size * height))
                .truncate()
        };
        let mut lines = Vec::new();
        if let Some(episode) = playing.episode {
            lines.push(
                line(episode_size, 1.3)
                    .mt(px(4.))
                    .text_color(rgba(0xffffffe6))
                    .child(episode_title(episode, cx)),
            );
        }
        let paused = self.output.playback.paused && !self.output.playback.loading;
        if let Some(row) = playing.row.filter(|_| paused) {
            let name = row.label().replace('\n', " ");
            lines.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .max_w(px(760.))
                    .mt(px(4.))
                    // GPUI paints colour glyphs separately from the text colour.
                    .text_color(rgb(0xffffff))
                    .opacity(0.7)
                    .child(line(meta_size, 1.25).min_w_0().child(streams::stream_label(name)))
                    .child(
                        line(meta_size, 1.25)
                            .flex_none()
                            .italic()
                            .child(streams::stream_label(row.addon_name.clone())),
                    ),
            );
        }
        lines.extend(streams::playing_badges(playing.app));
        lines
    }
}
