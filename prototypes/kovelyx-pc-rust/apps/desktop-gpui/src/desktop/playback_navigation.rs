//! What the player knows about the title it has open, and the prompts over the video.
use super::*;
use gpui::{Div, Stateful, div, px, rgba};
use nuvio_player::content_end::{content_end_percent, credits_start_seconds};
use nuvio_player::next_episode::{SkipInterval, UpNextSettings};
use nuvio_player::skip_intro::{
    SkipSegmentsSettings, active_skip_interval, auto_skip_key, skip_prompt_label, skip_prompt_label_key,
};
use nuvio_player::skip_sources::merge_skip_intervals;
use std::borrow::Cow;

/// The corners of the skip prompt.
const CORNER: f32 = 16.;
/// The line at the bottom of the skip prompt, between its corners, and how much of it is over.
fn running_out(part: f32) -> gpui::Canvas<()> {
    const THICK: f32 = 3.;
    let line = gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            // How far in the corner is where the line starts.
            let inset = CORNER - (CORNER * CORNER - (CORNER - THICK) * (CORNER - THICK)).sqrt();
            let radii = gpui::point(px(CORNER), px(CORNER));
            let (left, right) = (bounds.left(), bounds.right());
            let (top, bottom) = (bounds.top(), bounds.bottom());
            let mut path = gpui::PathBuilder::fill();
            path.move_to(gpui::point(left + px(inset), top));
            path.arc_to(
                radii,
                px(0.),
                false,
                false,
                gpui::point(left + px(CORNER), bottom),
            );
            path.line_to(gpui::point(right - px(CORNER), bottom));
            path.arc_to(radii, px(0.), false, false, gpui::point(right - px(inset), top));
            path.close();
            let Ok(path) = path.build() else { return };
            window.paint_path(path.clone(), rgba(0xffffff26));
            let mut done = bounds;
            done.size.width *= part;
            let done = Some(gpui::ContentMask { bounds: done });
            window.with_content_mask(done, |window| window.paint_path(path, rgba(0x1e1e1ed9)));
        },
    );
    line.w_full().h(px(THICK))
}

/// Where the prompts over the video go.
pub(crate) struct Prompts {
    /// How wide the one of the floating window may get, at its top left. It has no other.
    pub(crate) floating: Option<f32>,
    pub(crate) pad: f32,
    pub(crate) bottom: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// The controls are there, and the title with them.
    pub(crate) controls: bool,
    pub(crate) titled: bool,
}

#[derive(Clone)]
pub(super) struct Preferences {
    pub(super) skip: SkipSegmentsSettings,
    chapters_enabled: bool,
    pub(super) up_next: UpNextSettings,
    /// How long a search waits for a better source, which sets how early the next one starts.
    pub(super) search_seconds: i32,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            skip: SkipSegmentsSettings::default(),
            chapters_enabled: true,
            up_next: UpNextSettings::default(),
            search_seconds: 3,
        }
    }
}
impl From<&crate::services::settings::PlaybackPreferences> for Preferences {
    fn from(prefs: &crate::services::settings::PlaybackPreferences) -> Self {
        Self {
            skip: prefs.skip.clone(),
            chapters_enabled: prefs.chapters,
            up_next: prefs.threshold.clone(),
            search_seconds: prefs.search_seconds,
        }
    }
}
impl Desktop {
    /// Where the player saves what the user changes during playback.
    pub(crate) fn playback_profile(&self) -> Option<Data> {
        self.data.clone()
    }
}
#[derive(Default)]
pub(super) struct Navigation {
    pub(super) preferences: Preferences,
    pub(super) guide: super::player_details::Guide,
    pub(super) panel: Option<super::player_drawers::Drawer>,
    pub(super) next: super::next_episode::State,
    pub(super) binge: Option<super::next_episode::BingeRun>,
    pub(super) segments: super::skip_segments::Segments,
    pub(super) draft: super::submit_segment::Draft,
}
impl Player {
    pub(crate) fn cycle_resize_mode(&mut self, cx: &mut Context<Self>) {
        if self.commands.is_none() || self.pip.is_some() {
            return;
        }
        let mode = self.resize_mode.next_on_desktop();
        self.resize_mode = mode;
        self.toast(mode.label(), Some("icon-aspect"), cx);
        if let Some(a) = self.desktop.as_mut()
            && let Some(data) = a.data.clone()
        {
            // Ordered writes avoid a stale mode winning when a user cycles rapidly.
            // Reopening a source and shutdown already await the finishing barrier.
            let previous = a.resize_write.take();
            let write = rt()
                .spawn(async move {
                    if let Some(previous) = previous {
                        previous.await;
                    }
                    let result =
                        tokio::task::spawn_blocking(move || data.save_native_resize_mode(mode)).await;
                    if !matches!(result, Ok(Ok(()))) {
                        eprintln!("Could not save player resize preference.");
                    }
                })
                .map(|_| ())
                .boxed()
                .shared();
            a.finishing.retain(|prev| prev.clone().now_or_never().is_none());
            a.finishing.push(write.clone());
            a.resize_write = Some(write);
        }
        self.interact(cx);
    }

    pub(crate) fn has_playback_chapters(&self) -> bool {
        self.output.chapters.len() > 1
            && self
                .desktop
                .as_ref()
                .is_none_or(|app| app.playback_navigation.preferences.chapters_enabled)
    }

    /// The authenticated application's file picker uses the same profile settings as a stream.
    /// A command-line/standalone player has no Data and must not consult any persisted profile.
    pub(crate) fn open_using_current_profile(
        &mut self,
        mut cfg: nuvio_core::PlayerInitConfig,
        title: String,
        cx: &mut Context<Self>,
    ) {
        self.reset_binge_run();
        let data = self.desktop.as_ref().and_then(|a| a.data.clone());
        let Some(data) = data else {
            self.open_config(cfg, title, cx);
            return;
        };
        self.stop(cx);
        let writes = self.app().finishing.clone();
        let playing = data.clone();
        self.job(
            async move {
                futures::future::join_all(writes).await;
                data.native_playback_settings()
            },
            cx,
            move |v, prefs, cx| {
                let navigation = Preferences::from(&prefs);
                prefs.configure(&mut cfg);
                let resize_mode = prefs.resize_mode;
                let interface = prefs.interface;
                let subtitles = playing.play_subtitles(&cfg, None);
                let tracks = crate::player::TrackPreferences::from_profile(prefs).with_subtitles(subtitles);
                v.open_config_with_tracks(cfg, title, tracks, resize_mode, cx);
                v.interface = interface;
                v.app().playback_navigation.preferences = navigation;
            },
        );
    }

    /// The parts that can be skipped: those the services know of and those the chapters name.
    pub(super) fn skip_intervals(&self) -> Cow<'_, [SkipInterval]> {
        match self.desktop.as_ref() {
            Some(a) if a.playback_navigation.preferences.skip.skip_intro_enabled => self.marked_parts(),
            _ => Cow::Borrowed(&[]),
        }
    }
    fn marked_parts(&self) -> Cow<'_, [SkipInterval]> {
        let Some(a) = self.desktop.as_ref() else {
            return Cow::Borrowed(&[]);
        };
        let nav = &a.playback_navigation;
        let chapters = if nav.preferences.skip.skip_intro_enabled {
            &*self.output.skip_intervals
        } else {
            &[]
        };
        let known = &nav.segments.known;
        if known.is_empty() {
            return Cow::Borrowed(chapters);
        }
        let movie = self.playback_route().is_some_and(|(m, _, _)| m.kind == "movie");
        Cow::Owned(merge_skip_intervals(known, chapters, movie))
    }

    pub(super) fn credits_start(&self) -> Option<f64> {
        credits_start_seconds(&self.marked_parts())
    }

    /// `currentContentEndPercent`: from the credits of what is playing, with skipping off too.
    pub(super) fn content_end_percent(&self) -> Option<f64> {
        let credits = self.credits_start();
        content_end_percent(credits, self.output.playback.duration_ms)
    }

    pub(super) fn playback_route(&self) -> Option<(&Arc<MetaDetails>, &str, &[Arc<StreamItem>])> {
        let a = self.desktop.as_ref()?;
        a.active.as_ref()?;
        if let Page::Streams { meta, video, rows } = &a.page {
            Some((meta, video, rows))
        } else {
            None
        }
    }

    pub(crate) fn integrated_playback(&self) -> bool {
        self.playback_route().is_some()
    }
    pub(crate) fn can_show_episodes(&self) -> bool {
        self.playback_route()
            .is_some_and(|(m, _, _)| !m.videos.is_empty())
    }
    /// Where the visible skip prompt goes.
    fn skip_target(&self) -> Option<i64> {
        let playback = &self.output.playback;
        if self.party_timeline_locked() || self.playback_route().is_none() {
            return None;
        }
        active_skip_interval(&self.skip_intervals(), playback.position_ms, playback.duration_ms)
            .map(|(_, action)| action.target_ms)
            .filter(|target| (playback.position_ms + 1..=playback.duration_ms).contains(target))
    }

    pub(crate) fn skip_segment(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(target) = self.skip_target() else { return };
        // The button disappears after seeking. Return focus to the persistent player root
        // instead of leaving keyboard shortcuts on a dead hit target.
        self.focus.focus(window, cx);
        self.jump(target);
        self.interact(cx)
    }

    /// Where the title over the timeline starts, for the prompt that stays above it.
    pub(crate) fn note_heading(&self) -> Option<gpui::Canvas<()>> {
        let top = self
            .desktop
            .as_ref()?
            .playback_navigation
            .segments
            .heading
            .clone();
        let measure = gpui::canvas(
            move |bounds, _, _| top.set(Some(bounds.top().into())),
            |_, (), _, _| {},
        );
        Some(measure.absolute().inset_0())
    }

    /// `skip-prompt`: over the video while something can be skipped. With the controls hidden it goes
    /// away after a while, and it is there again with them, above the title.
    fn skip_prompt(&self, place: &Prompts, cx: &Context<Self>) -> Option<Stateful<Div>> {
        const HEIGHT: f32 = 44.;
        self.skip_target()?;
        let playback = &self.output.playback;
        let intervals = self.skip_intervals();
        let (interval, action) =
            active_skip_interval(&intervals, playback.position_ms, playback.duration_ms)?;
        let segments = &self.desktop.as_ref()?.playback_navigation.segments;
        let (key, text) = (
            skip_prompt_label_key(interval, action),
            skip_prompt_label(interval, action),
        );
        let label = crate::locale::tr(cx, key, text);
        let now = cx.background_executor().now();
        let shown = segments
            .prompt
            .shown(&auto_skip_key(interval), place.controls, now)?;
        let base = place.height - place.bottom;
        let lift = segments.heading.get().filter(|_| place.titled).map_or(0., |top| {
            let wanted = (base - top + 14.).ceil().max(0.);
            wanted.min((base - HEIGHT - 12.).max(0.))
        });
        // It is above the title at once, and takes its time down again.
        let slot = &segments.prompt.lift;
        let last = slot.get().map_or(0., |glide| glide.goal());
        if lift > last {
            slot.set(None);
        }
        let length = Duration::from_millis(220);
        let (lift, moving) = motion::glide(slot, lift, length, motion::ease_out, cx);
        let row = div()
            .map(|row| match place.floating {
                Some(_) => row.h(px(34.)).px(px(10.)),
                None => row.h(px(HEIGHT)).px(px(18.)),
            })
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(14.))
            .line_height(px(16.8))
            .child(crate::hud::icon("icon-skip-next", 20.))
            .child(div().min_w_0().truncate().child(label));
        let progress = shown.map(running_out);
        let prompt = div()
            .id("skip-segment")
            .role(gpui::Role::Button)
            .tab_stop(true)
            .cursor_pointer()
            .aria_label(label)
            .on_click(cx.listener(move |v, _, window, cx| {
                cx.stop_propagation();
                if v.skip_target() == Some(action.target_ms) {
                    v.skip_segment(window, cx);
                }
            }))
            .occlude()
            .absolute()
            .map(|prompt| match place.floating {
                Some(widest) => prompt.left(px(10.)).top(px(10.)).max_w(px(widest)),
                None => prompt.left(px(place.pad)).bottom(px(place.bottom + lift)),
            })
            .flex()
            .flex_col()
            .rounded(px(CORNER))
            .bg(rgba(0x1e1e1ed9))
            .child(row)
            .children(progress)
            .children(motion::next_frame(moving || shown.is_some()));
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let prompt = prompt.child(settings::fixture::marked("skip-segment"));
        Some(prompt)
    }

    pub(crate) fn playback_prompts(&self, place: Prompts, cx: &Context<Self>) -> Option<Div> {
        self.playback_route()?;
        let Prompts {
            pad, bottom, width, ..
        } = place;
        let mut layer = div().absolute().inset_0();
        let mut any = false;
        if let Some(prompt) = self.skip_prompt(&place, cx) {
            any = true;
            layer = layer.child(prompt);
        }
        if place.floating.is_none()
            && let Some(card) = self.next_episode_card(width, cx)
        {
            let skip_visible = std::mem::replace(&mut any, true);
            // `min(292px, …)`, and from 768 px `clamp(380px, 30vw, 460px)`.
            let wanted = if width >= 768. {
                (width * 0.3).clamp(380., 460.)
            } else {
                292.
            };
            let wide = wanted.min(width - 2. * pad).max(0.);
            let card = card.w(px(wide)).bottom(px(if skip_visible && width < 560. {
                bottom + 55.
            } else {
                bottom
            }));
            layer = layer.child(self.placed_next_card(card, pad, wide));
        }
        any.then_some(layer)
    }
}
