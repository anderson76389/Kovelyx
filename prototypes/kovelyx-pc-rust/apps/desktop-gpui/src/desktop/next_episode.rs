//! The next episode: its card, the start by itself and the "still watching" question
//! (`PlayerNextEpisodeAutoPlay.kt`, `player_host/next_episode.rs`).
use super::*;
use crate::Command;
use crate::services::stream_policy::Choice;
use gpui::{
    AnimationExt as _, Div, FontWeight, Role, SharedString, Stateful, Task, div, linear_color_stop,
    linear_gradient, px, rgb, rgba,
};
use nuvio_core::meta::MetaVideo;
use nuvio_core::release_date::{is_episode_release_aired, now_epoch_ms};
use nuvio_player::next_episode::{
    STILL_WATCHING_COUNTDOWN_SECONDS, next_consecutive_auto_play_count, resolve_next_episode,
    should_enter_still_watching_prompt, should_preload_next_episode_sources, should_show_next_episode_card,
};

/// The `3 downTo 1` countdown once a source was found.
const COUNTDOWN: u32 = 3;
/// `NEXT_EPISODE_HARD_TIMEOUT_MS`.
const SEARCH_LIMIT: Duration =
    Duration::from_millis(nuvio_core::stream_auto_play::next_episode::NEXT_EPISODE_HARD_TIMEOUT_MS);

/// Everything about the episode after the one playing. Starts over with each playback.
#[derive(Default)]
pub(super) struct State {
    visible: bool,
    /// Closed by the user, or given up for the sources panel.
    dismissed: bool,
    ended: bool,
    preloaded: bool,
    run: Option<Run>,
    /// When playback closes if nobody answers.
    question: Option<(Instant, Task<()>)>,
    /// It was paused since it was asked, so playing is somebody going on with this episode.
    rests: bool,
    /// What comes next while the series is shuffled.
    shuffled: Option<Option<String>>,
    drag: Option<Drag>,
}
/// The card is held, or on its way out to the right.
struct Drag {
    from: f32,
    by: f32,
    moved: bool,
    leaving: bool,
}
/// How far the pointer goes before the card follows it.
const HOLDS: f32 = 8.;
/// `.next-episode-card.dismissed`.
const LEAVES: Duration = Duration::from_millis(320);
struct Run {
    /// Started by the card and not by the user: leaving the end of the episode stops it.
    automatic: bool,
    stage: Stage,
    _task: Task<()>,
}
enum Stage {
    Searching,
    Countdown(String, u32),
}

/// How many episodes in a row started by themselves, for the "still watching" question.
pub(super) struct BingeRun {
    db: std::sync::Weak<nuvio_storage::Database>,
    profile: i32,
    series: String,
    episode: String,
    count: i32,
}

pub(super) fn has_aired(video: &MetaVideo, now: i64) -> bool {
    is_episode_release_aired(video.released.as_deref(), now).unwrap_or(true)
}
fn next_episode<'a>(meta: &'a MetaDetails, current: &str, state: &State) -> Option<&'a MetaVideo> {
    if let Some(next) = &state.shuffled {
        return meta.videos.iter().find(|v| Some(&v.id) == next.as_ref());
    }
    let current = meta.videos.iter().find(|v| v.id == current)?;
    resolve_next_episode(&meta.videos, current.season, current.episode)
}

/// What a finished search leads to.
enum Found {
    /// The first plays; the others are for when it does not open.
    Sources(Box<services::stream_search::State>, Vec<StreamItem>),
    /// The user picks in the panel.
    Nothing,
}

/// What the wait for sources ended with.
enum Next {
    Results,
    /// The time to compare them is over: the first match plays.
    Compared,
    Over,
}

impl Player {
    fn next_state(&self) -> Option<&State> {
        Some(&self.desktop.as_ref()?.playback_navigation.next)
    }

    /// Picks what comes after an episode that was just opened, while its series is shuffled.
    pub(super) fn pick_shuffled_next(&mut self, cx: &mut Context<Self>) {
        let Some((meta, current, _)) = self.playback_route() else {
            return;
        };
        let (meta, video) = (meta.clone(), current.to_owned());
        let Some(data) = self.app().data.clone() else { return };
        let (playing, episode) = (meta.clone(), video.clone());
        let pick = rt().spawn_blocking(move || data.shuffled_next(&playing, &episode));
        cx.spawn(async move |this, cx| {
            let Ok(next) = pick.await else { return };
            let _ = this.update(cx, |v, cx| {
                let still = |(shown, current, _): (&Arc<MetaDetails>, &str, _)| {
                    Arc::ptr_eq(shown, &meta) && current == video
                };
                if v.commands.is_some() && v.playback_route().is_some_and(still) {
                    v.app().playback_navigation.next.shuffled = next;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn reset_auto_next(&mut self) {
        if let Some(a) = self.desktop.as_mut() {
            a.playback_navigation.next = Default::default();
            a.playback_navigation.segments = Default::default();
        }
    }
    pub(super) fn reset_binge_run(&mut self) {
        if let Some(a) = self.desktop.as_mut() {
            a.playback_navigation.binge = None;
        }
    }

    fn binge_count(&self) -> i32 {
        let Some(a) = self.desktop.as_ref() else { return 0 };
        match (&a.playback_navigation.binge, &a.data, self.playback_route()) {
            (Some(run), Some(data), Some((meta, episode, _)))
                if run.profile == data.profile
                    && run.db.ptr_eq(&Arc::downgrade(&data.db))
                    && run.series == meta.id
                    && run.episode == episode =>
            {
                run.count
            }
            _ => 0,
        }
    }

    pub(super) fn count_binge(&mut self, meta: &MetaDetails, video: &str, automatic: bool) {
        let count = next_consecutive_auto_play_count(self.binge_count(), automatic);
        let a = self.app();
        a.playback_navigation.binge = a.data.as_ref().filter(|_| count > 0).map(|data| BingeRun {
            db: Arc::downgrade(&data.db),
            profile: data.profile,
            series: meta.id.clone(),
            episode: video.to_owned(),
            count,
        });
    }

    pub(crate) fn still_watching_open(&self) -> bool {
        self.next_state().is_some_and(|state| state.question.is_some())
    }

    pub(crate) fn exit_still_watching(&mut self, cx: &mut Context<Self>) {
        self.reset_binge_run();
        self.dismiss_player(cx);
    }

    /// The card goes away for the rest of this episode, with whatever it was doing.
    pub(super) fn cancel_auto_next(&mut self) {
        if let Some(a) = self.desktop.as_mut() {
            let state = &mut a.playback_navigation.next;
            state.run = None;
            state.dismissed = true;
            state.visible = false;
        }
    }
    fn drag(&mut self) -> Option<&mut Drag> {
        let next = &mut self.desktop.as_mut()?.playback_navigation.next;
        next.drag.as_mut().filter(|drag| !drag.leaving)
    }
    fn hold_next_card(&mut self, x: f32) {
        let next = &mut self.app().playback_navigation.next;
        next.drag = (next.question.is_none()).then_some(Drag {
            from: x,
            by: 0.,
            moved: false,
            leaving: false,
        });
    }
    pub(crate) fn drag_next_card(&mut self, event: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        let held = event.pressed_button == Some(gpui::MouseButton::Left);
        let Some(drag) = self.drag() else { return };
        let by = f32::from(event.position.x) - drag.from;
        if !held {
            self.app().playback_navigation.next.drag = None;
        } else if by > HOLDS || drag.moved {
            drag.moved = true;
            drag.by = by.max(0.);
        } else {
            return;
        }
        cx.notify();
    }
    /// Far enough to the right the card goes, with what it was about to do. Otherwise it is back.
    pub(crate) fn drop_next_card(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        let pad = crate::hud::metrics(window.viewport_size().width.into()).pad;
        let Some(drag) = self.drag().filter(|drag| drag.moved) else {
            return;
        };
        drag.leaving = drag.by > 2. * pad;
        if drag.leaving {
            self.app().playback_navigation.next.run = None;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LEAVES).await;
                let _ = this.update(cx, |v, cx| {
                    if v.next_state()
                        .is_some_and(|next| next.drag.as_ref().is_some_and(|drag| drag.leaving))
                    {
                        v.cancel_auto_next();
                        v.app().playback_navigation.next.drag = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            drag.by = 0.;
        }
        cx.notify();
    }
    /// The card where it stands, held or leaving.
    pub(super) fn placed_next_card(&self, card: Stateful<Div>, right: f32, wide: f32) -> gpui::AnyElement {
        let drag = self.next_state().and_then(|next| next.drag.as_ref());
        let by = drag.map_or(0., |drag| drag.by);
        let card = card.absolute().right(px(right - by));
        if !drag.is_some_and(|drag| drag.leaving) {
            return card.into_any_element();
        }
        let leave = gpui::Animation::new(LEAVES).with_easing(gpui::ease_out_quint());
        card.with_animation("up-next-leaves", leave, move |card, t| {
            card.right(px(right - by - wide * t))
                .opacity((1. - t / 0.75).max(0.))
        })
        .into_any_element()
    }

    pub(crate) fn cancel_active_auto_next(&mut self) -> bool {
        let running = self.next_state().is_some_and(|state| state.run.is_some());
        if running {
            self.cancel_auto_next();
        }
        running
    }
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn autoplay_waiting(&self) -> bool {
        self.next_state().is_some_and(|state| state.run.is_some())
    }

    /// The position says something about the end of the episode (`threshold_open`).
    fn end_is_known(&self) -> bool {
        let playback = &self.output.playback;
        !playback.loading
            && playback.has_played
            && self.output.error.is_none()
            && self.scrub_ms.is_none()
            && !nuvio_trackers::progress::is_short_placeholder_duration(playback.duration_ms)
    }

    /// The card's effect, on each update of the player.
    pub(crate) fn update_auto_next(&mut self, cx: &mut Context<Self>) {
        self.skip_chosen_segments(cx);
        let Some(a) = self.desktop.as_ref().filter(|a| a.active.is_some()) else {
            return;
        };
        let prefs = &a.playback_navigation.preferences.up_next;
        let playback = self.output.playback.clone();
        // A stream that broke has not ended, and a seek that shows nothing is not there yet.
        let ended = nuvio_trackers::completion::is_finished(&playback, None);
        let position = playback.reached_ms();
        let auto = prefs.auto_play_next_episode_enabled;
        let (near, preload) = if self.end_is_known() {
            let intervals = self.skip_intervals();
            let near = ended
                || should_show_next_episode_card(
                    position,
                    playback.duration_ms,
                    &intervals,
                    prefs.threshold_mode,
                    prefs.threshold_percent,
                    prefs.threshold_minutes_before_end,
                );
            let preload = prefs.preload_next_episode_sources
                && !a.playback_navigation.next.preloaded
                && should_preload_next_episode_sources(
                    position,
                    playback.duration_ms,
                    &intervals,
                    prefs.threshold_mode,
                    prefs.threshold_percent,
                    prefs.threshold_minutes_before_end,
                    a.playback_navigation.preferences.search_seconds,
                );
            (near, preload)
        } else {
            (false, false)
        };
        let state = &a.playback_navigation.next;
        if !near && !preload && !state.visible && state.run.is_none() && !ended {
            return;
        }
        let Some((meta, current, _)) = self.playback_route() else {
            return;
        };
        let Some(next) = next_episode(meta, current, state) else {
            return;
        };
        let aired = has_aired(next, now_epoch_ms());
        let (meta, video) = (meta.clone(), next.id.clone());
        let ask = should_enter_still_watching_prompt(
            prefs.still_watching_enabled,
            auto,
            aired,
            self.binge_count(),
            prefs.still_watching_episode_threshold,
        );
        let state = &mut self.app().playback_navigation.next;
        if preload && aired {
            state.preloaded = true;
            if let Some(data) = self.app().data.clone() {
                // The search is held for a while, so it is enough to start it.
                rt().spawn(async move {
                    let _ = data.search_streams(&meta, &video, false).await;
                });
            }
        }
        let state = &mut self.app().playback_navigation.next;
        // The end of playback brings a closed card back once.
        if ended && !std::mem::replace(&mut state.ended, ended) && auto && aired {
            state.dismissed = false;
        }
        state.ended = ended;
        if state.question.is_some() {
            state.rests |= playback.paused;
            if state.rests && playback.is_playing() {
                state.question = None;
                (state.dismissed, state.visible) = (true, false);
                self.reset_binge_run();
                cx.notify();
            }
            return;
        }
        let show = near && !state.dismissed;
        if !show && state.run.as_ref().is_some_and(|run| run.automatic) {
            state.run = None;
            cx.notify();
        }
        if std::mem::replace(&mut state.visible, show) == show {
            return;
        }
        cx.notify();
        let idle = state.run.is_none();
        // Only the host of a party goes on to another episode.
        if !show || self.party_timeline_locked() {
        } else if ask {
            self.ask_still_watching(cx);
        } else if auto && aired && idle {
            self.start_next_episode(true, cx);
        }
    }

    fn ask_still_watching(&mut self, cx: &mut Context<Self>) {
        self.send(Command::SetPaused(true));
        let task = cx.spawn(async move |this, cx| {
            for _ in 0..STILL_WATCHING_COUNTDOWN_SECONDS {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| v.exit_still_watching(cx));
        });
        let limit = Duration::from_secs(u64::try_from(STILL_WATCHING_COUNTDOWN_SECONDS).unwrap_or_default());
        let next = &mut self.app().playback_navigation.next;
        (next.question, next.rests) = (Some((Instant::now() + limit, task)), false);
        cx.notify();
    }

    /// `nextEpisodePlayable`.
    pub(crate) fn next_episode_ready(&self) -> bool {
        self.playback_route()
            .zip(self.next_state())
            .and_then(|((meta, current, _), state)| next_episode(meta, current, state))
            .is_some_and(|next| has_aired(next, now_epoch_ms()))
    }
    pub(super) fn next_episode_is(&self, wanted: impl Fn(&MetaVideo) -> bool) -> bool {
        self.playback_route()
            .zip(self.next_state())
            .and_then(|((meta, current, _), state)| next_episode(meta, current, state))
            .is_some_and(|next| wanted(next) && has_aired(next, now_epoch_ms()))
    }

    /// The card's button, Shift+N, or yes to the question.
    pub(crate) fn play_next_episode(&mut self, cx: &mut Context<Self>) {
        if !self.timeline_refused(crate::player::Command::Speed(1.), cx) {
            self.play_next_with_party(cx);
        }
    }
    /// `playNextEpisode()`.
    pub(super) fn play_next_with_party(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.desktop.as_mut() else { return };
        let state = &mut a.playback_navigation.next;
        if state.question.take().is_some() {
            self.reset_binge_run();
        } else if let Some(run) = &mut state.run {
            run.automatic = false;
            return;
        }
        self.start_next_episode(false, cx);
    }

    fn start_next_episode(&mut self, automatic: bool, cx: &mut Context<Self>) {
        let Some(((meta, current, _), state)) = self.playback_route().zip(self.next_state()) else {
            return;
        };
        let next = next_episode(meta, current, state);
        let Some(next) = next.filter(|next| has_aired(next, now_epoch_ms())) else {
            return;
        };
        let (meta, video) = (meta.clone(), next.id.clone());
        if self.play_downloaded(&meta, &video, automatic, cx) {
            return;
        }
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let rules = &a.playback_navigation.preferences.up_next;
        let policy = data.next_episode_policy(
            rules.auto_play_next_episode_enabled,
            rules.auto_play_next_episode_fallback_enabled,
            a.stream_page
                .playing
                .as_ref()
                .and_then(|row| row.behavior_hints.binge_group.as_deref()),
        );
        let Some(policy) = policy else {
            self.pick_next_episode_source(video, cx);
            return;
        };
        let arranger = data.clone();
        let task = cx.spawn(async move |this, cx| {
            let search = {
                let (meta, video) = (meta.clone(), video.clone());
                rt().spawn(async move { data.search_streams(&meta, &video, false).await })
            };
            let found = match search.await {
                Ok(Ok(mut search)) => {
                    let timer = |wait| cx.background_executor().timer(wait);
                    let mut delay = policy.delay().map(timer);
                    let mut limit = timer(policy.delay().unwrap_or_default() + SEARCH_LIMIT);
                    loop {
                        let state = arranger.with_outcomes(&search.borrow_and_update());
                        let choice = policy.decide(&state, delay.is_none());
                        match choice {
                            Choice::Play(rows) => break Found::Sources(Box::new(state), rows),
                            Choice::List => break Found::Nothing,
                            Choice::Wait => {}
                        }
                        let next = {
                            use futures::future::Either::{Left, Right};
                            let comparing = delay.is_some();
                            let changed = std::pin::pin!(search.changed());
                            match futures::future::select(changed, delay.as_mut().unwrap_or(&mut limit)).await
                            {
                                Left((Ok(()), _)) => Next::Results,
                                Left((Err(_), _)) => Next::Over,
                                Right(_) if comparing => Next::Compared,
                                Right(_) => Next::Over,
                            }
                        };
                        match next {
                            Next::Results => {}
                            Next::Compared => delay = None,
                            Next::Over => {
                                let state = arranger.with_outcomes(&search.borrow());
                                break match policy.decide_now(&state) {
                                    Choice::Play(rows) => Found::Sources(Box::new(state), rows),
                                    _ => Found::Nothing,
                                };
                            }
                        }
                    }
                }
                _ => Found::Nothing,
            };
            let Found::Sources(state, rows) = found else {
                let _ = this.update(cx, |v, cx| v.pick_next_episode_source(video, cx));
                return;
            };
            let source = source_name(&rows[0]);
            for remaining in (1..=COUNTDOWN).rev() {
                let running = this.update(cx, |v, cx| {
                    cx.notify();
                    let run = v.app().playback_navigation.next.run.as_mut()?;
                    run.stage = Stage::Countdown(source.clone(), remaining);
                    Some(())
                });
                if !matches!(running, Ok(Some(()))) {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
            let _ = this.update(cx, |v, cx| {
                let automatic = v
                    .next_state()
                    .and_then(|state| state.run.as_ref())
                    .is_some_and(|run| run.automatic);
                let limits = (policy.fallbacks(), policy.startup_seconds());
                v.open_next_episode(meta, video, (*state, rows), limits, automatic, cx)
            });
        });
        let state = &mut self.app().playback_navigation.next;
        state.run = Some(Run {
            automatic,
            stage: Stage::Searching,
            _task: task,
        });
        cx.notify();
    }

    /// `onManualSelectionRequired`: the card gives way to the sources of the episode.
    pub(super) fn pick_next_episode_source(&mut self, video: String, cx: &mut Context<Self>) {
        self.cancel_auto_next();
        self.find_playback_sources(video, cx);
        cx.notify();
    }

    fn open_next_episode(
        &mut self,
        meta: Arc<MetaDetails>,
        video: String,
        (state, choices): (services::stream_search::State, Vec<StreamItem>),
        limits: (usize, u64),
        automatic: bool,
        cx: &mut Context<Self>,
    ) {
        self.count_binge(&meta, &video, automatic);
        self.change_playing(&meta, &video, &state, cx);
        self.open_chosen(&meta, &video, choices, limits, cx);
    }

    /// The card at the end of an episode, or with the "still watching" question.
    pub(super) fn next_episode_card(&self, width: f32, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let a = self.desktop.as_ref()?;
        let state = &a.playback_navigation.next;
        if !(state.visible || state.run.is_some() || state.question.is_some()) {
            return None;
        }
        let (meta, current, _) = self.playback_route()?;
        let next = next_episode(meta, current, state)?;
        let aired = has_aired(next, now_epoch_ms());
        let text = |key, fallback: &'static str| SharedString::from(crate::locale::tr(cx, key, fallback));
        let status = if let Some((due, _)) = &state.question {
            let left = due.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as i32;
            Some(crate::locale_format::text(
                cx,
                "player_still_watching_countdown",
                "Stopping in %1$d",
                &[crate::locale_format::Arg::Number(left)],
            ))
        } else {
            state.run.as_ref().map(|run| match &run.stage {
                Stage::Searching => {
                    crate::locale::tr(cx, "player_next_episode_finding_source", "Finding source…").to_owned()
                }
                Stage::Countdown(source, left) => crate::locale_format::text(
                    cx,
                    "player_next_episode_playing_via_countdown",
                    "Playing via %1$s in %2$ds…",
                    &[
                        crate::locale_format::Arg::Text(source),
                        crate::locale_format::Arg::Number(*left as i32),
                    ],
                ),
            })
        };
        let asking = state.question.is_some();
        let header = if asking {
            text("player_still_watching_title", "Are you still watching?")
        } else {
            text("player_next_episode", "Next Episode")
        };
        let title: SharedString = super::player_overlays::episode_title(next, cx).into();
        // `controls.css` changes every measure at 768 px and grows some with the width.
        let wide = width >= 768.;
        let scale = |low: f32, share: f32, high: f32| (width * share).clamp(low, high);
        let (thumb_w, thumb_h, thumb_r) = if wide {
            let w = scale(108., 0.08, 132.);
            (w, w * 9. / 16., 11.)
        } else {
            (78., 44., 9.)
        };
        let (small, large, action) = if wide {
            (
                scale(12., 0.0085, 14.),
                scale(15., 0.01, 17.),
                scale(13., 0.009, 15.),
            )
        } else {
            (10., 12., 11.)
        };
        let gap = if wide { scale(11., 0.008, 14.) } else { 8. };
        let hidden = !a.details.watched_episodes.contains(&next.id)
            && a.data
                .as_ref()
                .is_some_and(|data| data.meta_screen.blur_unwatched_episodes);
        let art = a
            .data
            .as_ref()
            .and_then(|data| data.images.clone())
            .zip(next.thumbnail.as_ref().or(meta.background.as_ref()))
            .map(|(cache, url)| {
                if hidden {
                    a.artwork.spoiler_panel(cache, url.clone(), 384, thumb_r)
                } else {
                    a.artwork.panel(cache, url.clone(), 384, thumb_r)
                }
                .size_full()
            });
        let thumb = div()
            .relative()
            .flex_none()
            .w(px(thumb_w))
            .h(px(thumb_h))
            .rounded(px(thumb_r))
            .overflow_hidden()
            .bg(rgba(0xffffff14))
            .children(art)
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0), 0.),
                linear_color_stop(rgba(0x52), 1.),
            )));
        let line = |size: f32| div().text_size(px(size)).line_height(px(size * 1.25)).truncate();
        let copy = div()
            .min_w_0()
            .flex_1()
            .pl(px(gap))
            .flex()
            .flex_col()
            .gap(px(if wide { 3. } else { 2. }))
            .child(
                line(small)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(0xffffffcc))
                    .child(header.clone()),
            )
            .child(line(large).font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            .children(status.map(|status| line(small).text_color(rgba(0xffffffc7)).child(status)));
        let button = |glyph: &'static str, label: SharedString| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(if wide { 4. } else { 3. }))
                .ml(px(if wide { 8. } else { 4. }))
                .px(px(if wide { 11. } else { 8. }))
                .py(px(if wide { 7. } else { 5. }))
                .rounded_full()
                .border_1()
                .border_color(rgba(0xffffff33))
                .text_size(px(action))
                .line_height(px(action * 1.2))
                .child(crate::hud::icon(glyph, if wide { 17. } else { 13. }))
                .child(label)
        };
        let play = if aired {
            text("detail_btn_play", "Play")
        } else {
            text("player_next_episode_unaired", "Unaired")
        };
        Some(
            div()
                .id("up-next")
                .occlude()
                .flex()
                .items_center()
                .p(px(if wide { gap } else { 8. }))
                .rounded(px(if wide { 18. } else { 16. }))
                .border_1()
                .border_color(rgba(0xffffff1f))
                .bg(rgba(0x191919e3))
                .text_color(rgb(0xffffff))
                .role(Role::Button)
                .aria_label(format!("{header}: {title}"))
                .child(thumb)
                .child(copy)
                .child(button("icon-play", play).when(!aired, |button| button.opacity(0.72)))
                .when(aired, |card| {
                    card.tab_index(0)
                        .cursor_pointer()
                        .hover(|card| card.bg(rgba(0x292929e3)))
                        .focus_visible(|card| card.border_color(rgb(0xf5f5f5)))
                        .on_click(cx.listener(|v, _, window, cx| {
                            cx.stop_propagation();
                            let next = &mut v.app().playback_navigation.next;
                            // It was dragged and let go, which is no press.
                            if next.drag.as_ref().is_some_and(|drag| drag.moved) {
                                if next.drag.as_ref().is_some_and(|drag| !drag.leaving) {
                                    next.drag = None;
                                }
                                return;
                            }
                            next.drag = None;
                            v.focus.focus(window, cx);
                            v.play_next_episode(cx)
                        }))
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|v, event: &gpui::MouseDownEvent, _, _| {
                        v.hold_next_card(event.position.x.into());
                    }),
                )
                .on_mouse_move(cx.listener(|v, event, _, cx| v.drag_next_card(event, cx)))
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(|v, _, window, cx| v.drop_next_card(window, cx)),
                )
                .when(asking, |card| {
                    let exit = text("player_still_watching_exit", "Exit");
                    card.child(
                        button("icon-close", exit.clone())
                            .opacity(0.72)
                            .id("leave-binge")
                            .role(Role::Button)
                            .aria_label(exit)
                            .tab_index(0)
                            .cursor_pointer()
                            .focus_visible(|button| button.border_color(rgb(0xf5f5f5)))
                            .on_click(cx.listener(|v, _, _, cx| {
                                cx.stop_propagation();
                                v.exit_still_watching(cx)
                            })),
                    )
                }),
        )
    }
}

fn source_name(row: &StreamItem) -> String {
    row.name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&row.addon_name)
        .trim()
        .replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_episode_is_ordered_across_seasons() {
        let video = |id: &str, season, episode| MetaVideo {
            id: id.into(),
            title: id.into(),
            season: Some(season),
            episode: Some(episode),
            ..Default::default()
        };
        let meta = MetaDetails {
            videos: vec![video("s2", 2, 1), video("s1e2", 1, 2), video("s1e1", 1, 1)],
            ..Default::default()
        };
        let mut state = State::default();
        let next = |current: &str| next_episode(&meta, current, &State::default());
        assert_eq!(next("s1e1").unwrap().id, "s1e2");
        assert_eq!(next("s1e2").unwrap().id, "s2");
        assert!(next("s2").is_none());
        assert!(next("gone").is_none());
        // A shuffled series goes on wherever it was sent to.
        state.shuffled = Some(Some("s1e1".into()));
        assert_eq!(next_episode(&meta, "s2", &state).unwrap().id, "s1e1");
        state.shuffled = Some(None);
        assert!(next_episode(&meta, "s1e1", &state).is_none());
    }
}
