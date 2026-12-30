//! The sheet where the episodes to shuffle are chosen and the picked one is shown before it plays
//! (`EpisodeShuffleSheet`).
use super::*;
use crate::locale::tr;
use crate::locale_format::{Arg, text};
use gpui::{Div, FocusHandle, FontWeight, KeyDownEvent, Role, Stateful, div, px, rgb, rgba, svg};
use nuvio_trackers::shuffle::EpisodeShuffleSettings;
use services::shuffle::{Offer, Pick};
use std::cell::OnceCell;

const TEXT: f32 = 1.08;
const INK: u32 = 0xf5f7f8;
const MUTED: u32 = 0xb8bec5;

pub(super) struct Sheet {
    title: Arc<MetaDetails>,
    /// The episodes there are to pick from, once they are counted.
    offer: Option<Offer>,
    include_watched: bool,
    pick: Option<Pick>,
    starting: bool,
    focus: OnceCell<FocusHandle>,
}

#[derive(Clone, Copy, PartialEq)]
enum Start {
    Play,
    ByHand,
    FromTheBeginning,
}

impl Player {
    /// `onShuffleClick`: stops a shuffled series, and lets the user choose for another one.
    pub(super) fn press_shuffle(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Page::Details(title) = &a.page else { return };
        let Some(settings) = a.details.shuffle else { return };
        if settings.enabled {
            let title = title.clone();
            let off = EpisodeShuffleSettings {
                enabled: false,
                ..settings
            };
            self.save_shuffle(title, off, None, cx);
            return;
        }
        self.choose_shuffled(cx);
    }

    /// Opens the sheet for the title on screen.
    pub(super) fn choose_shuffled(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Page::Details(title) = &a.page else { return };
        let Some(settings) = a.details.shuffle else { return };
        let title = title.clone();
        let Some(data) = a.data.clone() else { return };
        a.shuffle = Some(Sheet {
            title: title.clone(),
            offer: None,
            include_watched: settings.include_watched,
            pick: None,
            starting: false,
            focus: OnceCell::new(),
        });
        let counted = rt().spawn(async move { data.shuffle_offer(&title) });
        cx.spawn(async move |this, cx| {
            let offer = counted.await;
            let _ = this.update(cx, |v, cx| {
                match offer {
                    Ok(Ok(offer)) => {
                        if let Some(sheet) = v.app().shuffle.as_mut() {
                            sheet.offer = Some(offer);
                        }
                    }
                    _ => v.app().shuffle = None,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn close_shuffle(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.app().shuffle.as_ref().is_some_and(|sheet| !sheet.starting);
        if open {
            self.app().shuffle = None;
            cx.notify();
        }
        open
    }

    fn pick_shuffled(&mut self, include_watched: bool, cx: &mut Context<Self>) {
        if let Some(sheet) = self.app().shuffle.as_mut() {
            sheet.include_watched = include_watched;
            sheet.pick = sheet.offer.as_mut().and_then(|offer| offer.pick(include_watched));
            cx.notify();
        }
    }

    fn start_shuffled(&mut self, start: Start, cx: &mut Context<Self>) {
        let Some(sheet) = self.app().shuffle.as_mut() else {
            return;
        };
        let Some(pick) = sheet.pick.clone().filter(|_| !sheet.starting) else {
            return;
        };
        sheet.starting = true;
        let settings = EpisodeShuffleSettings {
            enabled: true,
            include_watched: sheet.include_watched,
        };
        let title = sheet.title.clone();
        self.save_shuffle(title, settings, Some((pick.video.id, start)), cx);
    }

    /// Saves the choice, tells what changed, and then plays the episode that was picked.
    fn save_shuffle(
        &mut self,
        title: Arc<MetaDetails>,
        settings: EpisodeShuffleSettings,
        play: Option<(String, Start)>,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let before = a.details.shuffle;
        let (saved, shown) = (title.clone(), title.clone());
        let work = rt().spawn(async move {
            data.save_shuffle(&saved.id, settings)?;
            data.details_state(&saved)
        });
        cx.spawn(async move |this, cx| {
            let state = work.await;
            let _ = this.update(cx, |v, cx| {
                let a = v.app();
                if !matches!(&a.page, Page::Details(m) if Arc::ptr_eq(m, &shown)) {
                    return;
                }
                let Ok(Ok(state)) = state else {
                    if let Some(sheet) = a.shuffle.as_mut() {
                        sheet.starting = false;
                    }
                    a.notify(tr(cx, "shuffle_save_failed", "Could not update shuffle. Try again.").into());
                    cx.notify();
                    return;
                };
                a.details = state;
                a.shuffle = None;
                let changed = before.is_none_or(|before| {
                    before.enabled != settings.enabled
                        || settings.enabled && before.include_watched != settings.include_watched
                });
                if changed {
                    let message = match settings {
                        EpisodeShuffleSettings { enabled: false, .. } => {
                            tr(cx, "shuffle_disabled", "Shuffle off")
                        }
                        EpisodeShuffleSettings {
                            include_watched: true,
                            ..
                        } => tr(cx, "shuffle_enabled_all", "Shuffle on · All episodes"),
                        _ => tr(cx, "shuffle_enabled_unwatched", "Shuffle on · Unwatched episodes"),
                    };
                    a.notify(message.into());
                }
                if let Some((video, start)) = play {
                    v.play_shuffled(title, video, start, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn play_shuffled(
        &mut self,
        title: Arc<MetaDetails>,
        video: String,
        start: Start,
        cx: &mut Context<Self>,
    ) {
        if start == Start::FromTheBeginning {
            let a = self.app();
            let Some(profile) = a.data.as_ref().map(|data| data.profile) else {
                return;
            };
            let resume = continue_watching::Resume {
                profile,
                parent: title.id.clone(),
                video: video.clone(),
                position: 0,
                restart: true,
                fraction: None,
                party: false,
            };
            self.app().home.continue_resume = Some(resume);
            self.streams(title, video, cx);
            return;
        }
        if start == Start::ByHand {
            self.streams_by_hand(title, video, cx);
        } else {
            self.streams(title, video, cx);
        }
    }
}

fn words(size: f32, line: f32) -> Div {
    div().lines(size * TEXT, line * TEXT)
}

enum Look {
    Filled,
    Outlined,
    Plain,
}

fn wide(
    id: &'static str,
    label: &'static str,
    look: Look,
    ready: bool,
    a: &Desktop,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let accent = palette.secondary.to_rgb_u32();
    let button = words(14., 20.)
        .boxed()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .w_full()
        .min_h(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded_full()
        .font_weight(FontWeight::SEMIBOLD);
    let button = match look {
        Look::Filled => button
            .bg(rgb(accent))
            .text_color(rgb(palette.on_secondary.to_rgb_u32())),
        Look::Outlined => button.border_1().border_color(rgba(INK << 8 | 71)),
        Look::Plain => button.text_color(rgb(accent)),
    };
    if !ready {
        return button.opacity(0.38).child(label);
    }
    button
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_2().border_color(rgb(palette.focus_ring.to_rgb_u32())))
        .child(label)
        .on_click(cx.listener(move |v, _, _, cx| action(v, cx)))
}

fn choose(sheet: &Sheet, a: &Desktop, cx: &Context<Player>) -> Vec<gpui::AnyElement> {
    let muted = |text: &'static str| {
        words(14., 20.)
            .text_color(rgb(MUTED))
            .child(text)
            .into_any_element()
    };
    let mut parts = vec![
        words(16., 22.)
            .child(tr(
                cx,
                "shuffle_choose_episodes",
                "Choose which episodes to shuffle.",
            ))
            .into_any_element(),
    ];
    let Some(offer) = &sheet.offer else {
        parts.push(muted(tr(cx, "random_episode_loading", "Loading episodes…")));
        return parts;
    };
    if offer.all == 0 {
        parts.push(muted(tr(
            cx,
            "random_episode_empty_subtitle",
            "No episodes are available to shuffle.",
        )));
        return parts;
    }
    let unwatched = tr(cx, "random_episode_unwatched", "Unwatched episodes");
    let all = tr(cx, "random_episode_include_watched", "All episodes");
    parts.push(
        wide(
            "shuffle-unwatched",
            unwatched,
            Look::Outlined,
            offer.unwatched > 0,
            a,
            cx,
            |v, cx| v.pick_shuffled(false, cx),
        )
        .into_any_element(),
    );
    parts.push(
        wide("shuffle-all", all, Look::Outlined, true, a, cx, |v, cx| {
            v.pick_shuffled(true, cx)
        })
        .into_any_element(),
    );
    if offer.unwatched == 0 {
        parts.push(muted(tr(
            cx,
            "random_episode_caught_up",
            "You have watched every episode. Choose All episodes to watch again.",
        )));
    }
    parts
}

fn picture(pick: &Pick, a: &Desktop, cx: &Context<Player>) -> Div {
    let hides = a
        .data
        .as_ref()
        .is_some_and(|d| d.meta_screen.blur_unwatched_episodes);
    let hidden = hides && !pick.watched;
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let thumb = pick
        .video
        .thumbnail
        .as_ref()
        .filter(|url| !hidden && !url.trim().is_empty());
    let frame = div()
        .relative()
        .w_full()
        .h(px(272.))
        .rounded(px(16.))
        .overflow_hidden()
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()));
    let frame = match cache.zip(thumb) {
        Some((cache, url)) => frame.child(a.artwork.panel(cache.clone(), url.clone(), 768, 16.).size_full()),
        None => {
            let icon = if hidden {
                "material:visibilityOff"
            } else {
                "material:shuffle"
            };
            let label = tr(cx, "shuffle_artwork_hidden", "Artwork hidden to avoid spoilers");
            frame.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .text_color(rgb(MUTED))
                    .child(svg().path(icon).size(px(32.)).text_color(rgb(MUTED)))
                    .children(hidden.then_some(label)),
            )
        }
    };
    let badge = if pick.watched {
        tr(cx, "episodes_cd_watched", "Watched")
    } else {
        tr(cx, "shuffle_unwatched", "Unwatched")
    };
    frame.child(
        words(12., 16.)
            .absolute()
            .bottom(px(12.))
            .left(px(12.))
            .px(px(10.))
            .around(5.)
            .rounded(px(6.))
            .bg(rgba(0x000000cc))
            .text_color(rgb(0xffffff))
            .font_weight(FontWeight::SEMIBOLD)
            .child(badge),
    )
}

fn preview(sheet: &Sheet, pick: &Pick, a: &Desktop, cx: &Context<Player>) -> Vec<gpui::AnyElement> {
    let small = |text: &'static str| words(12., 16.).text_color(rgb(MUTED)).child(text);
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let video = &pick.video;
    let from = if sheet.include_watched {
        tr(cx, "random_episode_include_watched", "All episodes")
    } else {
        tr(cx, "random_episode_unwatched", "Unwatched episodes")
    };
    let mut parts = vec![
        picture(pick, a, cx).into_any_element(),
        small(from).into_any_element(),
        words(14., 20.)
            .text_color(accent)
            .font_weight(FontWeight::SEMIBOLD)
            .child(tr(cx, "shuffle_preview_title", "Your episode"))
            .into_any_element(),
    ];
    if let Some((season, episode)) = video.season.zip(video.episode) {
        let code = text(
            cx,
            "streams_episode_badge",
            "S%1$d E%2$d",
            &[Arg::Number(season), Arg::Number(episode)],
        );
        parts.push(
            words(14., 20.)
                .text_color(rgb(MUTED))
                .child(code)
                .into_any_element(),
        );
    }
    parts.push(words(22., 28.).child(video.title.clone()).into_any_element());
    if let Some(about) = video.overview.as_ref().filter(|text| !text.trim().is_empty()) {
        parts.push(
            words(14., 20.)
                .text_color(rgb(MUTED))
                .line_clamp(4)
                .text_ellipsis()
                .child(about.clone())
                .into_any_element(),
        );
    }
    let ready = !sheet.starting;
    let label = if sheet.starting {
        tr(cx, "shuffle_starting", "Starting shuffle…")
    } else if pick.resumes {
        tr(cx, "action_resume", "Resume")
    } else {
        tr(cx, "shuffle_play_episode", "Play episode")
    };
    parts.push(
        wide("shuffle-play", label, Look::Filled, ready, a, cx, |v, cx| {
            v.start_shuffled(Start::Play, cx)
        })
        .into_any_element(),
    );
    let include = sheet.include_watched;
    let count = sheet
        .offer
        .as_ref()
        .map_or(0, |offer| if include { offer.all } else { offer.unwatched });
    if count > 1 {
        let label = tr(cx, "shuffle_again", "Shuffle again");
        parts.push(
            wide(
                "shuffle-again",
                label,
                Look::Outlined,
                ready,
                a,
                cx,
                move |v, cx| v.pick_shuffled(include, cx),
            )
            .into_any_element(),
        );
    } else {
        parts.push(
            small(tr(
                cx,
                "shuffle_only_episode",
                "This is the only episode in your selection.",
            ))
            .into_any_element(),
        );
    }
    let label = tr(cx, "play_manually", "Play manually");
    parts.push(
        wide("shuffle-by-hand", label, Look::Plain, ready, a, cx, |v, cx| {
            v.start_shuffled(Start::ByHand, cx)
        })
        .into_any_element(),
    );
    if pick.resumes {
        let label = tr(cx, "cw_action_start_from_beginning", "Start from beginning");
        parts.push(
            wide("shuffle-restart", label, Look::Plain, ready, a, cx, |v, cx| {
                v.start_shuffled(Start::FromTheBeginning, cx)
            })
            .into_any_element(),
        );
    }
    parts
}

pub(super) fn overlay(
    a: &Desktop,
    height: f32,
    window: &mut Window,
    cx: &mut Context<Player>,
) -> Option<Stateful<Div>> {
    let sheet = a.shuffle.as_ref()?;
    if !matches!(&a.page, Page::Details(m) if Arc::ptr_eq(m, &sheet.title)) {
        return None;
    }
    let opened = sheet.focus.get().is_none();
    let focus = sheet.focus.get_or_init(|| cx.focus_handle());
    if opened {
        focus.focus(window, cx);
    }
    let palette = shell::colors(a);
    let back = tr(cx, "action_back", "Back");
    let header = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .children(sheet.pick.as_ref().map(|_| {
            div()
                .id("shuffle-back")
                .role(Role::Button)
                .aria_label(back)
                .reach(cx)
                .cursor_pointer()
                .p(px(8.))
                .rounded_full()
                .focus_visible(|s| s.border_2().border_color(rgb(INK)))
                .child(svg().path("nav-back").size(px(22.)).text_color(rgb(INK)))
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(sheet) = v.app().shuffle.as_mut().filter(|sheet| !sheet.starting) {
                        sheet.pick = None;
                        cx.notify();
                    }
                }))
        }))
        .child(
            div()
                .min_w_0()
                .child(words(22., 28.).font_weight(FontWeight::SEMIBOLD).child(tr(
                    cx,
                    "random_episode_title",
                    "Shuffle",
                )))
                .child(
                    words(14., 20.)
                        .truncate()
                        .text_color(rgb(MUTED))
                        .child(sheet.title.name.clone()),
                ),
        );
    let parts = match &sheet.pick {
        Some(pick) => preview(sheet, pick, a, cx),
        None => choose(sheet, a, cx),
    };
    let body = div()
        .id("shuffle-sheet")
        .role(Role::Dialog)
        .aria_label(tr(cx, "random_episode_title", "Shuffle"))
        .track_focus(focus)
        .tab_group()
        .tab_stop(false)
        .on_key_down(cx.listener(|v, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                v.close_shuffle(cx);
                cx.stop_propagation();
            }
        }))
        .occlude()
        .w_full()
        .max_w(px(620.))
        .max_h(px(height * 0.92))
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .flex()
        .flex_col()
        .gap(px(14.))
        .rounded(px(28.))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .bg(rgb(palette.background_elevated.to_rgb_u32()))
        .px(px(20.))
        .pt(px(12.))
        .pb(px(20.))
        .child(
            div()
                .flex_none()
                .mx_auto()
                .w(px(36.))
                .h(px(4.))
                .rounded_full()
                .bg(rgb(0x3a4040)),
        )
        .child(header.flex_none())
        .children(parts);
    Some(
        div()
            .id("shuffle-modal")
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .id("shuffle-scrim")
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x0000008f))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.close_shuffle(cx);
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(10.))
                    .px(px(10.))
                    .flex()
                    .justify_center()
                    .child(body),
            ),
    )
}
