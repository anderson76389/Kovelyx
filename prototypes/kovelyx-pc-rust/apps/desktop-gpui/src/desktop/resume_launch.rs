//! Release-style one-shot, nonmodal local launch prompt; no metadata lookup until explicit action.
use super::{Desktop, Page, Player, Reach, Section, rt, shell};
use crate::services::{Data, resume_launch::Candidate};
use gpui::{Context, Div, FontWeight, MouseButton, Role, div, prelude::*, px, relative, rgb, rgba};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};

const DISMISS_DELAY: Duration = Duration::from_secs(15);
const SWIPE_THRESHOLD: f32 = 80.;
#[derive(Clone)]
struct Owner(Weak<nuvio_storage::Database>, i32);
impl Owner {
    fn new(data: &Data) -> Self {
        Self(Arc::downgrade(&data.db), data.profile)
    }
    fn matches(&self, data: &Data) -> bool {
        self.1 == data.profile && self.0.upgrade().is_some_and(|db| Arc::ptr_eq(&db, &data.db))
    }
}
struct Prompt {
    owner: Owner,
    token: Arc<()>,
    candidate: Candidate,
    drag: Option<f32>,
    drag_offset: f32,
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    static ACTION_BOUNDS: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>> = const { std::cell::Cell::new(None) };
    static CARD_BOUNDS: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>> = const { std::cell::Cell::new(None) };
    static RECHECK_SETTLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[allow(dead_code)]
pub(super) fn observed_bounds() -> (
    Option<gpui::Bounds<gpui::Pixels>>,
    Option<gpui::Bounds<gpui::Pixels>>,
) {
    (ACTION_BOUNDS.with(|v| v.take()), CARD_BOUNDS.with(|v| v.take()))
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[allow(dead_code)]
pub(super) fn take_recheck_settled() -> bool {
    RECHECK_SETTLED.with(|v| v.take())
}

#[derive(Default)]
pub(super) struct State {
    attempted: Option<Owner>,
    visible: Option<Prompt>,
}
impl State {
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    #[allow(dead_code)]
    pub(super) fn is_visible(&self) -> bool {
        self.visible.is_some()
    }

    pub(super) fn leave_home(&mut self) {
        self.visible = None;
    }
    fn current(&self, data: Option<&Data>, token: &Arc<()>) -> bool {
        self.visible
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&p.token, token) && data.is_some_and(|d| p.owner.matches(d)))
    }
}
fn eligible(a: &Desktop, player_idle: bool) -> bool {
    player_idle
        && matches!(a.page, Page::Section(Section::Home))
        && a.home.complete
        && !a.loading
        && a.active.is_none()
        && a.auto_stream.is_none()
        && !a.party.blocks_resume_launch()
        && a.home.continue_rows.prefs.show_resume_prompt_on_launch
}

impl Player {
    pub(super) fn maybe_resume_launch(&mut self, cx: &mut Context<Self>) {
        let idle = self.commands.is_none();
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        if !eligible(a, idle)
            || a.resume_launch
                .attempted
                .as_ref()
                .is_some_and(|owner| owner.matches(&data))
        {
            return;
        }
        let owner = Owner::new(&data);
        a.resume_launch.attempted = Some(owner.clone());
        let route = a.generation;
        let job = rt().spawn_blocking(move || data.consume_interrupted_playback().ok().flatten());
        cx.spawn(async move |entity, cx| {
            let candidate = job.await.ok().flatten();
            let Some(candidate) = candidate else { return };
            let _ = entity.update(cx, |v, cx| {
                let idle = v.commands.is_none();
                let a = v.app();
                if !eligible(a, idle)
                    || a.generation != route
                    || !a.data.as_ref().is_some_and(|data| owner.matches(data))
                {
                    return;
                }
                let token = Arc::new(());
                a.resume_launch.visible = Some(Prompt {
                    owner,
                    token: token.clone(),
                    candidate,
                    drag: None,
                    drag_offset: 0.,
                });
                cx.notify();
                cx.spawn(async move |entity, cx| {
                    cx.background_executor().timer(DISMISS_DELAY).await;
                    let _ = entity.update(cx, |v, cx| v.dismiss_resume_launch(&token, cx));
                })
                .detach();
            });
        })
        .detach();
    }

    fn dismiss_resume_launch(&mut self, token: &Arc<()>, cx: &mut Context<Self>) {
        let a = self.app();
        if a.resume_launch.current(a.data.as_ref(), token) {
            a.resume_launch.visible = None;
            cx.notify();
        }
    }

    fn accept_resume_launch(&mut self, token: &Arc<()>, cx: &mut Context<Self>) {
        let idle = self.commands.is_none();
        let a = self.app();
        if !eligible(a, idle) || !a.resume_launch.current(a.data.as_ref(), token) {
            return;
        }
        let Some(prompt) = a.resume_launch.visible.take() else {
            return;
        };
        let Some(data) = a.data.clone() else { return };
        let route = a.generation;
        let owner = prompt.owner;
        cx.notify();
        let job =
            rt().spawn_blocking(move || data.revalidate_resume_candidate(&prompt.candidate).ok().flatten());
        cx.spawn(async move |entity, cx| {
            let item = job.await.ok().flatten();
            let _ = entity.update(cx, |v, cx| {
                #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
                RECHECK_SETTLED.with(|v| v.set(true));
                let idle = v.commands.is_none();
                let a = v.app();
                if !eligible(a, idle)
                    || a.generation != route
                    || !a.data.as_ref().is_some_and(|data| owner.matches(data))
                {
                    return;
                }
                let Some(item) = item else {
                    a.notice = Some("The saved playback target is no longer available.".into());
                    cx.notify();
                    return;
                };
                // The exact current profile still owns the same playback target.
                // Only now use the established normal stream-selection route.
                v.launch_continue_item(item, false, false, cx);
            });
        })
        .detach();
    }

    pub(super) fn resume_launch_escape(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.key != "escape" {
            return false;
        }
        let idle = self.commands.is_none();
        let a = self.app();
        if !eligible(a, idle) || a.resume_launch.visible.take().is_none() {
            return false;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}
/// Absolute bounds are local to the root, never a full-window click-catching scrim.
pub(super) fn overlay(
    a: &Desktop,
    player_idle: bool,
    width: f32,
    height: f32,
    cx: &Context<Player>,
) -> Option<Div> {
    let p = a.resume_launch.visible.as_ref()?;
    if !eligible(a, player_idle) || !p.owner.matches(a.data.as_ref()?) {
        return None;
    }
    let palette = shell::colors(a);
    let card_width = (width - 32.).clamp(1., 488.);
    let fraction = if p.candidate.item.progress_fraction.is_finite() {
        p.candidate.item.progress_fraction.clamp(0., 1.)
    } else {
        0.
    };
    let poster = p
        .candidate
        .item
        .poster
        .as_deref()
        .or(p.candidate.item.image_url.as_deref());
    let mut art = div()
        .w(px(54.))
        .h(px(78.))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(rgb(palette.background.to_rgb_u32()))
        .flex_none();
    if let Some(url) = poster {
        art = art.child(a.artwork.cached_panel(url.to_owned(), 8.).size_full());
    }
    let token = p.token.clone();
    let action_token = token.clone();
    let key_token = token.clone();
    let action = div()
        .id("resume-launch-action")
        .role(Role::Button)
        .aria_label(crate::locale::tr(cx, "resume_prompt_action", "Resume"))
        .reach(cx)
        .cursor_pointer()
        .flex_none()
        .size(px(42.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(palette.secondary.to_rgb_u32()))
        .hover(|style| style.opacity(0.9))
        .focus_visible(|style| style.border_1().border_color(rgb(0xf5f5f5)))
        .child(
            gpui::svg()
                .path("settings-play")
                .size(px(20.))
                .text_color(rgb(palette.on_secondary.to_rgb_u32())),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| cx.stop_propagation()),
        )
        .on_click(cx.listener(move |v, _, _, cx| v.accept_resume_launch(&action_token, cx)))
        .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, _, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                v.accept_resume_launch(&key_token, cx);
            }
        }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let action = action.relative().child(
        gpui::canvas(
            |_, _, _| (),
            |bounds, _, _, _| {
                ACTION_BOUNDS.with(|v| v.set(Some(bounds)));
            },
        )
        .absolute()
        .inset_0(),
    );
    let drag_token = token.clone();
    let move_token = token.clone();
    let release_token = token.clone();
    let release_out_token = token;
    let card =
        div()
            .id("resume-launch-card")
            .w_full()
            .rounded(px(20.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .bg(rgb(palette.background_card.to_rgb_u32()))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(art)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(11.)).text_color(rgb(0xbdbbc4)).child(
                                crate::locale::tr(
                                    cx,
                                    "floating_prompt_continue_where_left_off",
                                    "Continue where you left off",
                                ),
                            ))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(p.candidate.item.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0xbdbbc4))
                                    .truncate()
                                    .child(p.candidate.item.subtitle.clone()),
                            ),
                    )
                    .child(action),
            )
            .child(
                div()
                    .h(px(8.))
                    .w_full()
                    .rounded_full()
                    .bg(rgba(0xffffff4c))
                    .p(px(1.))
                    .child(
                        div()
                            .h(px(6.))
                            .w(relative(fraction))
                            .rounded_full()
                            .bg(rgb(palette.secondary.to_rgb_u32())),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &gpui::MouseDownEvent, _, _| {
                    let idle = v.commands.is_none();
                    let a = v.app();
                    if eligible(a, idle)
                        && a.resume_launch.current(a.data.as_ref(), &drag_token)
                        && let Some(prompt) = a.resume_launch.visible.as_mut()
                    {
                        prompt.drag = Some(f32::from(e.position.y));
                        prompt.drag_offset = 0.;
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |v, e: &gpui::MouseMoveEvent, _, cx| {
                let idle = v.commands.is_none();
                let a = v.app();
                if eligible(a, idle)
                    && a.resume_launch.current(a.data.as_ref(), &move_token)
                    && let Some(prompt) = a.resume_launch.visible.as_mut()
                    && let Some(start) = prompt.drag
                {
                    prompt.drag_offset = (f32::from(e.position.y) - start).max(0.);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |v, e: &gpui::MouseUpEvent, _, cx| {
                    v.finish_resume_swipe(&release_token, f32::from(e.position.y), cx)
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |v, e: &gpui::MouseUpEvent, _, cx| {
                    v.finish_resume_swipe(&release_out_token, f32::from(e.position.y), cx)
                }),
            );
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let card = card.relative().child(
        gpui::canvas(
            |_, _, _| (),
            |bounds, _, _, _| {
                CARD_BOUNDS.with(|v| v.set(Some(bounds)));
            },
        )
        .absolute()
        .inset_0(),
    );
    Some(
        div()
            .absolute()
            .left(px((width - card_width) * 0.5))
            .bottom(px(72_f32.min(height * 0.18) - p.drag_offset))
            .w(px(card_width))
            .child(card),
    )
}

impl Player {
    fn finish_resume_swipe(&mut self, token: &Arc<()>, y: f32, cx: &mut Context<Self>) {
        let idle = self.commands.is_none();
        let a = self.app();
        if !eligible(a, idle) || !a.resume_launch.current(a.data.as_ref(), token) {
            return;
        }
        let dismiss = a.resume_launch.visible.as_mut().is_some_and(|p| {
            p.drag_offset = 0.;
            p.drag.take().is_some_and(|start| y - start > SWIPE_THRESHOLD)
        });
        if dismiss {
            self.dismiss_resume_launch(token, cx);
            cx.stop_propagation();
        } else {
            cx.notify();
        }
    }
}
