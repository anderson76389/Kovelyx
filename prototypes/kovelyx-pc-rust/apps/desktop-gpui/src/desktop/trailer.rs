//! The small player behind trailers: over the picture of a featured title (`HomeHeroTrailerLayer`),
//! over the one of a title's page, and in the sheet of its trailers. The film's own player closes
//! it, and nothing it plays reaches the watch history.
use super::{backdrop::Piece, detail_trailer::Modal, *};
use crate::{
    player::{Command, Connection, open_config},
    presentation::Viewport,
};
use gpui::{Canvas, Div, ObjectFit, canvas, point, px};
use nuvio_core::{DecoderPriority, PlayerInitConfig, PlayerPlaybackSnapshot, ResizeMode, meta::MetaTrailer};
use services::trailer::Clip;
use std::cell::Cell;

/// `HERO_TRAILER_START_DELAY_MS`.
const BANNER_DELAY: Duration = Duration::from_millis(800);
/// The page of a title shows before anything else is looked up for it.
const PAGE_DELAY: Duration = Duration::from_millis(250);
/// `HoverTrailerExtractionDebounceMillis`: it is looked up before the preview of the card opens.
const CARD_DELAY: Duration = Duration::from_secs(1);
/// `HoverTrailerFadeDurationMillis`.
const FADE: Duration = Duration::from_millis(480);
/// How far Home may be scrolled (`HERO_TRAILER_VISIBLE_SCROLL_FRACTION`).
const VISIBLE: f32 = 0.35;
/// The player's volume goes from 0 to 2, and 1 is the sound as it was recorded.
const FULL_VOLUME: f64 = 1.;
/// Every frame is a picture of its own, so they are no larger than a full HD window.
const WIDEST: f32 = 1_920.;

/// What a trailer is wanted for.
enum Wanted {
    /// The featured title, and the one after it.
    Banner(Box<MetaPreview>, Option<Box<MetaPreview>>),
    Page(Arc<MetaDetails>),
    /// The card under the pointer, in the preview over it.
    Card(Box<MetaPreview>),
    Sheet(Arc<MetaDetails>, Box<MetaTrailer>),
}

pub(super) struct TrailerPreview {
    pub(super) key: Option<String>,
    epoch: u64,
    request: Option<tokio::task::AbortHandle>,
    listener: Option<gpui::Task<()>>,
    pub(super) commands: Option<Connection>,
    pub(super) file: Option<tempfile::NamedTempFile>,
    pub(super) frame: Option<Arc<gpui::RenderImage>>,
    pub(super) muted: bool,
    pub(super) playback: Arc<PlayerPlaybackSnapshot>,
    /// It ended or did not play, and is not started again where it is.
    over: bool,
    /// The page scrolled past it.
    away: bool,
    shown: Cell<Option<motion::Glide>>,
    viewport: Cell<Option<Viewport>>,
}
impl Default for TrailerPreview {
    fn default() -> Self {
        Self {
            key: None,
            epoch: 0,
            request: None,
            listener: None,
            commands: None,
            file: None,
            frame: None,
            muted: true,
            playback: Default::default(),
            over: false,
            away: false,
            shown: Cell::new(None),
            viewport: Cell::new(None),
        }
    }
}
impl TrailerPreview {
    pub(super) fn cancel(&mut self) {
        self.epoch = home::preview_epoch();
        self.key = None;
        self.over = false;
        self.away = false;
        self.stop();
    }
    fn stop(&mut self) {
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.listener = None;
        self.commands = None;
        self.file = None;
        self.playback = Default::default();
    }
    fn drop_frame(&mut self, cx: &mut Context<Player>) {
        if let Some(frame) = self.frame.take() {
            cx.drop_image(frame, None);
        }
    }
    /// It belongs to the preview of a card, and not behind the page.
    pub(super) fn on_card(&self) -> bool {
        self.key.as_deref().is_some_and(|key| key.starts_with(CARD))
    }
    /// Looked up, loading or playing behind the page.
    pub(super) fn busy(&self) -> bool {
        !self.on_card() && (self.request.is_some() || self.commands.is_some())
    }
    pub(super) fn plays_for(&self, key: &str) -> bool {
        self.key.as_deref() == Some(key) && self.frame.is_some()
    }
    /// How much of the trailer shows over the page's picture, and whether that is changing.
    pub(super) fn share(&self, cx: &gpui::App) -> (f32, bool) {
        if self.on_card() {
            return (0., false);
        }
        self.share_now(cx)
    }
    pub(super) fn share_now(&self, cx: &gpui::App) -> (f32, bool) {
        let goal = if self.frame.is_some() && !self.over {
            1.
        } else {
            0.
        };
        motion::glide(&self.shown, goal, FADE, motion::standard, cx)
    }
    /// Tells the player how large the area of the page is that the trailer fills, or fits in.
    pub(super) fn fit(&self, width: f32, height: f32, scale: f32, cover: bool) {
        if !self.on_card() {
            self.fit_now(width, height, scale, cover);
        }
    }
    pub(super) fn fit_now(&self, width: f32, height: f32, scale: f32, cover: bool) {
        let scale = scale.min(WIDEST / width.max(height).max(1.));
        let mode = if cover { ResizeMode::Zoom } else { ResizeMode::Fit };
        let Some(viewport) = Viewport::new([width, height], scale, mode) else {
            return;
        };
        self.viewport.set(Some(viewport));
        if let Some(commands) = &self.commands {
            commands.set_viewport(viewport);
        }
    }
    pub(super) fn send(&self, command: Command) -> bool {
        self.commands
            .as_ref()
            .is_some_and(|commands| commands.try_send(command).is_ok())
    }
    /// The frame over a piece of an area.
    pub(super) fn piece(&self, piece: Piece) -> Option<Canvas<()>> {
        let frame = self.frame.clone()?;
        Some(canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let top = bounds.top() - px(piece.above);
                let whole = gpui::Bounds::new(
                    point(bounds.left(), top),
                    gpui::size(bounds.size.width, px(piece.height)),
                );
                let place = ObjectFit::Cover.get_bounds(whole, frame.size(0));
                let fade = piece.fade.map(|(from, to)| (top + px(from), top + px(to)));
                exact::paint(frame, place, bounds, fade, window);
            },
        ))
    }
    pub(super) fn rounded_piece(
        &self,
        height: f32,
        corners: gpui::Corners<gpui::Pixels>,
    ) -> Option<Canvas<()>> {
        let frame = self.frame.clone()?;
        Some(canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let whole = gpui::Bounds::new(bounds.origin, gpui::size(bounds.size.width, px(height)));
                let placed = ObjectFit::Cover.get_bounds(whole, frame.size(0));
                let _ = window.paint_image(bounds, placed, corners, frame, 0, false);
            },
        ))
    }
}
impl Drop for TrailerPreview {
    fn drop(&mut self) {
        if let Some(request) = self.request.take() {
            request.abort();
        }
    }
}

pub(super) fn page_key(m: &MetaDetails) -> String {
    format!("page:{}:{}", m.kind, m.id)
}
const CARD: &str = "card:";
pub(super) fn card_key(m: &MetaPreview) -> String {
    format!("{CARD}{}:{}", m.kind, m.id)
}

/// The button for the sound of a trailer behind a page, left of the fullscreen one.
pub(super) fn sound_button(a: &Desktop, pad: f32, share: f32, cx: &Context<Player>) -> Option<Div> {
    use crate::locale::tr;
    if share <= 0. {
        return None;
    }
    let (label, icon) = if a.home.trailer_preview.muted {
        let label = tr(cx, "compose_player_unmute", "Unmute");
        (label, "material:roundedVolumeOff")
    } else {
        (tr(cx, "compose_player_mute", "Mute"), "material:roundedVolumeUp")
    };
    let button = home::round_button("hero-preview-mute", label, icon, a)
        .reach_in(spatial::Place::Aside, cx)
        .right(px(pad + 60.))
        .on_click(cx.listener(|v, _, _, cx| v.toggle_preview_audio(cx)));
    Some(
        gpui::div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .opacity(share)
            .child(button),
    )
}

impl Desktop {
    /// The trailer that belongs behind what is on screen.
    fn wanted_trailer(&self, height: f32) -> Option<(String, Wanted)> {
        if let Some(m) = self.preview.trailer(self) {
            return Some((card_key(m), Wanted::Card(Box::new(m.clone()))));
        }
        match &self.page {
            Page::Section(Section::Home) => {
                let home = &self.home;
                let plays = home.trailers && home.settings.hero_enabled && home.rests() < height * VISIBLE;
                let item = home.featured().filter(|_| plays)?;
                let next = home.after_featured().filter(|next| next.id != item.id);
                let next = next.cloned().map(Box::new);
                Some((item.stable_key(), Wanted::Banner(Box::new(item.clone()), next)))
            }
            Page::Details(m) => {
                let data = self.data.as_ref()?;
                let plays = data.meta_screen.hero_trailer_playback && !m.trailers.is_empty();
                plays.then(|| (page_key(m), Wanted::Page(m.clone())))
            }
            _ => None,
        }
    }
}

impl Player {
    pub(crate) fn end_home_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.desktop.as_mut() {
            if a.home.detail_trailer.take().is_some() {
                crate::keep_awake::set(false);
            }
            if a.home.trailer_preview.key.is_some() {
                a.home.trailer_preview.cancel();
            }
            a.home.trailer_preview.drop_frame(cx);
        }
    }

    /// Looks at the page once for each frame.
    pub(super) fn sync_home_preview(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.follow_window(window, cx);
        let Some(a) = self.desktop.as_ref() else { return };
        let busy = self.commands.is_some();
        if let Some(modal) = &a.home.detail_trailer {
            if busy || !modal.matches(&a.page) {
                self.end_home_preview(cx);
            }
            return;
        }
        let viewport = crate::title_bar::room(window);
        let height = home::banner_height(viewport.width.into(), viewport.height.into());
        let Some((key, wanted)) = a.wanted_trailer(height).filter(|_| !busy) else {
            if a.home.trailer_preview.key.is_some() || a.home.trailer_preview.frame.is_some() {
                self.end_home_preview(cx);
            }
            return;
        };
        if a.home.trailer_preview.key.as_ref() == Some(&key) {
            // `isHeroCollapsed`: it waits while it is out of sight.
            let away = matches!(wanted, Wanted::Page(_)) && a.details_ui.passed(&a.series_ui.page_scroll);
            let preview = &mut self.app().home.trailer_preview;
            if preview.away != away && preview.frame.is_some() && preview.send(Command::SetPaused(away)) {
                preview.away = away;
            }
            return;
        }
        self.end_home_preview(cx);
        self.request_trailer(key, wanted, cx);
    }

    /// Plays one of the trailers of the open title in its sheet.
    pub(super) fn play_in_sheet(
        &mut self,
        m: Arc<MetaDetails>,
        trailer: MetaTrailer,
        cx: &mut Context<Self>,
    ) {
        self.app().home.trailer_preview.cancel();
        self.app().home.trailer_preview.drop_frame(cx);
        let key = format!("sheet:{}:{}", m.kind, m.id);
        self.request_trailer(key, Wanted::Sheet(m, Box::new(trailer)), cx);
    }

    fn request_trailer(&mut self, key: String, wanted: Wanted, cx: &mut Context<Self>) {
        let a = self.app();
        let style = a.data.as_ref().map(|data| &data.poster);
        let sound = style.is_some_and(|style| style.hover_preview_trailer_sound_enabled);
        let start = style.map_or(0, |style| style.hover_preview_trailer_start_seconds);
        let start = if matches!(wanted, Wanted::Card(_)) {
            i64::from(start) * 1_000
        } else {
            0
        };
        let home = &mut a.home;
        let (muted, delay) = match &wanted {
            Wanted::Banner(..) => (!home.trailer_sound, BANNER_DELAY),
            Wanted::Page(_) => (!home.page_sound, PAGE_DELAY),
            Wanted::Card(_) => (!sound, CARD_DELAY),
            Wanted::Sheet(..) => (false, Duration::ZERO),
        };
        let preview = &mut home.trailer_preview;
        preview.muted = muted;
        preview.over = false;
        preview.away = false;
        preview.key = Some(key);
        preview.epoch = home::preview_epoch();
        let epoch = preview.epoch;
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let request = rt().spawn(async move {
            tokio::time::sleep(delay).await;
            match wanted {
                Wanted::Banner(item, next) => {
                    let clip = data.featured_trailer(&item).await;
                    if let Some(next) = next {
                        tokio::spawn(async move { data.prepare_trailer(&next).await });
                    }
                    clip
                }
                Wanted::Page(m) => data.trailer(&m, None).await,
                Wanted::Card(m) => data.featured_trailer(&m).await,
                Wanted::Sheet(m, trailer) => data.trailer(&m, Some(&trailer)).await,
            }
        });
        self.app().home.trailer_preview.request = Some(request.abort_handle());
        cx.spawn(async move |entity, cx| {
            let clip = request.await.ok().flatten();
            // It is ready before the preview of its card opens, and starts with it.
            while entity
                .read_with(cx, |v, _| {
                    v.desktop.as_ref().is_some_and(|a| a.waits_for_card(epoch))
                })
                .unwrap_or(false)
            {
                cx.background_executor().timer(Duration::from_millis(40)).await;
            }
            let _ = entity.update(cx, |v, cx| {
                let free = v.commands.is_none();
                let Some(a) = v.desktop.as_mut().filter(|a| free && a.plays_trailer(epoch)) else {
                    return;
                };
                a.home.trailer_preview.request = None;
                match clip {
                    Some(clip) => v.start_trailer(epoch, clip, start, cx),
                    None => v.end_trailer(false, cx),
                }
            });
        })
        .detach();
    }

    fn start_trailer(&mut self, epoch: u64, clip: Clip, start: i64, cx: &mut Context<Self>) {
        let (source, audio_url) = match &clip {
            Clip::File(file) => (file.path().to_str().map(str::to_owned), None),
            Clip::Address(address) => (Some(address.video_url.clone()), address.audio_url.clone()),
        };
        let player = source.and_then(|source_url| {
            open_config(PlayerInitConfig {
                source_url,
                audio_url,
                play_when_ready: false,
                initial_position_ms: start,
                decoder_priority: match clip {
                    Clip::File(_) => DecoderPriority::Software,
                    Clip::Address(_) => DecoderPriority::Auto,
                },
                ..Default::default()
            })
            .ok()
        });
        let Some((commands, mut output)) = player else {
            return self.end_trailer(false, cx);
        };
        // Always start paused. The decoder sees volume before its first resume command.
        let preview = &mut self.app().home.trailer_preview;
        let volume = if preview.muted { 0. } else { FULL_VOLUME };
        if commands.try_send(Command::Volume(volume)).is_err() {
            return self.end_trailer(false, cx);
        }
        let known = preview.viewport.get();
        if let Some(viewport) = known.or_else(|| Viewport::new([1_280., 720.], 1., ResizeMode::Fit)) {
            commands.set_viewport(viewport);
        }
        preview.commands = Some(commands);
        preview.file = match clip {
            Clip::File(file) => Some(file),
            Clip::Address(_) => None,
        };
        preview.listener = Some(cx.spawn(async move |entity, cx| {
            let mut resumed = false;
            while output.changed().await.is_ok() {
                let latest = output.borrow_and_update().clone();
                let more = entity.update(cx, |v, cx| {
                    let free = v.commands.is_none();
                    let Some(a) = v.desktop.as_mut().filter(|a| free && a.plays_trailer(epoch)) else {
                        return false;
                    };
                    let sheet = a.home.detail_trailer.is_some();
                    let preview = &mut a.home.trailer_preview;
                    let before = std::mem::replace(&mut preview.playback, latest.playback.clone());
                    if latest.error.is_some() || (latest.playback.ended && !sheet) {
                        v.end_trailer(latest.error.is_none(), cx);
                        return false;
                    }
                    if !resumed && latest.playback.duration_ms > 0 && !latest.playback.loading {
                        resumed = preview.send(Command::SetPaused(false));
                    }
                    if let Some(frame) = latest.frame
                        && preview.frame.as_ref().is_none_or(|old| old.id != frame.id)
                    {
                        preview.drop_frame(cx);
                        preview.frame = Some(frame);
                        cx.notify();
                    }
                    if sheet {
                        crate::keep_awake::set(latest.playback.is_playing());
                        if before != latest.playback {
                            cx.notify();
                        }
                    }
                    true
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// The trailer fades out and does not start again, or the sheet says that it did not play.
    fn end_trailer(&mut self, played: bool, cx: &mut Context<Self>) {
        let home = &mut self.app().home;
        let preview = &mut home.trailer_preview;
        preview.request = None;
        preview.commands = None;
        preview.file = None;
        preview.over = true;
        if let Some(modal) = home.detail_trailer.as_mut() {
            modal.failed = !played;
            crate::keep_awake::set(false);
        }
        let epoch = preview.epoch;
        // This may be the listener's own task.
        cx.spawn(async move |entity, cx| {
            cx.background_executor().timer(FADE).await;
            let _ = entity.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut().filter(|a| a.plays_trailer(epoch)) {
                    a.home.trailer_preview.drop_frame(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_preview_audio(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let page = matches!(a.page, Page::Details(_));
        let home = &mut a.home;
        let preview = &mut home.trailer_preview;
        let volume = if preview.muted { FULL_VOLUME } else { 0. };
        if preview.send(Command::Volume(volume)) {
            preview.muted = !preview.muted;
            if page {
                home.page_sound = !preview.muted;
            } else {
                home.trailer_sound = !preview.muted;
            }
            cx.notify();
        }
    }
}

impl Desktop {
    fn waits_for_card(&self, epoch: u64) -> bool {
        let preview = &self.home.trailer_preview;
        preview.on_card() && !self.preview.is_shown() && self.plays_trailer(epoch)
    }
    fn plays_trailer(&self, epoch: u64) -> bool {
        let preview = &self.home.trailer_preview;
        let card = self.preview.trailer(self).map(card_key);
        preview.epoch == epoch
            && match &self.home.detail_trailer {
                Some(modal) => Modal::matches(modal, &self.page),
                None if card.is_some() => card == preview.key,
                None => matches!(self.page, Page::Section(Section::Home) | Page::Details(_)),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailer_that_is_over_does_not_hold_the_banner() {
        let mut preview = TrailerPreview::default();
        preview.key = Some("movie:tt1".into());
        preview.over = true;
        assert!(!preview.busy() && !preview.plays_for("movie:tt1"));
        let epoch = preview.epoch;
        preview.cancel();
        assert!(preview.key.is_none() && !preview.over && preview.epoch != epoch);
    }
}
