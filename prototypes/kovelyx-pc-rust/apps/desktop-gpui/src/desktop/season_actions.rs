//! Separate season-chip watched sheet. Earlier seasons have a one-way mark, not a toggle.
use super::*;
use crate::{
    locale::tr,
    locale_format::{Arg, text},
    services::details::{SeasonScope, scoped_season},
};
use gpui::{SharedString, Stateful, Window, svg};

pub(in crate::desktop) struct Open {
    pub(super) season: i32,
    first: gpui::FocusHandle,
    previous: gpui::FocusHandle,
}

type Expected = Vec<(String, bool)>;

fn expected(a: &Desktop, meta: &MetaDetails, season: i32, scope: SeasonScope) -> Option<Expected> {
    let episodes = scoped_season(meta, season, scope, services::now()).ok()?;
    (!episodes.is_empty()).then(|| {
        episodes
            .iter()
            .map(|ep| (ep.id.clone(), a.details.watched_episodes.contains(&ep.id)))
            .collect()
    })
}

pub(super) fn chip(item: Stateful<Div>, n: i32, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    if n <= 0 || a.data.is_none() {
        return item;
    }
    let item = zoom_menu::held(
        item,
        move |v, window, cx| v.open_season_actions(n, window, cx),
        cx,
    )
    .on_key_down(cx.listener(move |v, event: &KeyDownEvent, window, cx| {
        let mods = event.keystroke.modifiers;
        if !event.is_held
            && !mods.platform
            && !mods.alt
            && !mods.control
            && event.keystroke.key == "enter"
            && mods.shift
        {
            cx.stop_propagation();
            v.open_season_actions(n, window, cx);
        }
    }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let item = item.child(fixture::marker(format!("season-chip:{n}")));
    item
}

impl Player {
    pub(in crate::desktop) fn dismiss_season_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let a = self.app();
        if let Some(open) = a.series_ui.season_menu.take()
            && !a
                .spatial
                .focus_named(&format!("season:{}", open.season), window, cx)
        {
            a.spatial.reveal_focus(format!("season:{}", open.season));
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn open_season_actions(&mut self, season: i32, window: &mut Window, cx: &mut Context<Self>) {
        let a = self.app();
        let Page::Details(meta) = &a.page else { return };
        if a.data.is_none()
            || a.loading
            || a.zoom.is_some()
            || a.series_ui.season_menu.is_some()
            || a.comments.modal_open()
            || expected(a, meta, season, SeasonScope::Current).is_none()
        {
            return;
        }
        let scope = format!("details:{}:{}", meta.kind, meta.id);
        a.spatial
            .remember_details_focus(scope, format!("season:{season}"));
        let first = cx.focus_handle().tab_index(0).tab_stop(true);
        let previous = cx.focus_handle().tab_index(0).tab_stop(true);
        a.series_ui.season_menu = Some(Open {
            season,
            first: first.clone(),
            previous,
        });
        first.focus(window, cx);
        cx.notify();
    }

    fn set_season_actions_watched(
        &mut self,
        meta: Arc<MetaDetails>,
        season: i32,
        scope: SeasonScope,
        drawn: Expected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        if a.loading
            || !matches!(&a.page, Page::Details(m) if Arc::ptr_eq(m, &meta))
            || a.series_ui.season_menu.as_ref().map(|s| s.season) != Some(season)
        {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        self.dismiss_season_actions(window, cx);
        self.job(
            async move { data.update_season_watched(&meta, season, scope, &drawn) },
            cx,
            |v, state, _| v.app().details = state,
        );
    }
}

fn action_row(
    id: &'static str,
    caption: String,
    previous: bool,
    focus: &gpui::FocusHandle,
    activate: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + Clone + 'static,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let key_action = activate.clone();
    let icon = if previous {
        "episode-done-all"
    } else {
        "episode-playlist-check"
    };
    let control = row()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(caption.clone()))
        .reach_with(id.into(), focus, cx)
        .cursor_pointer()
        .relative()
        .flex_none()
        .w_full()
        .h(px(56.))
        .items_center()
        .gap(px(15.))
        .rounded(px(9.))
        .hover(|s| s.bg(rgb(0x282828)))
        .focus_visible(|s| s.border_1().border_color(rgb(0xbbbbbb)))
        .child(
            div()
                .size(px(36.))
                .rounded(px(11.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x3b3b3b))
                .child(svg().path(icon).size(px(20.)).text_color(rgb(0xf5f5f5))),
        )
        .child(
            div()
                .min_w_0()
                .text_size(px(16.18))
                .line_height(px(24.))
                .text_color(rgb(0xf5f7f8))
                .truncate()
                .child(caption),
        )
        .on_click(cx.listener(move |v, _, window, cx| activate(v, window, cx)))
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, window, cx| {
            if !event.is_held
                && !event.keystroke.modifiers.modified()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
                key_action(v, window, cx);
            }
        }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let control = control.child(fixture::marker(id.into()));
    control
}

pub(in crate::desktop) fn menu(a: &Desktop, cx: &Context<Player>) -> Option<Div> {
    let (Page::Details(meta), Some(open)) = (&a.page, &a.series_ui.season_menu) else {
        return None;
    };
    let season = open.season;
    let current = expected(a, meta, season, SeasonScope::Current)?;
    let previous =
        expected(a, meta, season, SeasonScope::Previous).filter(|ids| ids.iter().any(|(_, seen)| !seen));
    let marked = current.iter().all(|(_, marked)| *marked);
    let name = label(season, cx);
    let primary_label = if marked {
        text(
            cx,
            "episode_mark_season_unwatched",
            "Mark %1$s as unwatched",
            &[Arg::Text(&name)],
        )
    } else {
        text(
            cx,
            "episode_mark_season_watched",
            "Mark %1$s as watched",
            &[Arg::Text(&name)],
        )
    };
    let current_meta = meta.clone();
    let first = open.first.clone();
    let second = previous.as_ref().map(|_| open.previous.clone());
    let mut panel = col()
        .relative()
        .gap_0()
        .occlude()
        .id("season-watched-sheet")
        .role(Role::Dialog)
        .aria_label(name.clone())
        .w_full()
        .max_w(px(620.))
        .max_h(gpui::relative(1.))
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .rounded(px(28.))
        .border_1()
        .border_color(rgb(0x3f3f3f))
        .bg(rgb(0x1a1a1a))
        .text_color(rgb(0xf5f5f5))
        .px(px(15.))
        .pb(px(15.))
        .child(
            div()
                .absolute()
                .top(px(9.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().w(px(34.)).h(px(4.)).rounded_full().bg(rgb(0x3a4040))),
        )
        .child(
            div()
                .h(px(68.))
                .flex_none()
                .pt(px(31.))
                .line_height(px(24.))
                .text_size(px(19.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xf5f7f8))
                .truncate()
                .child(name),
        )
        .child(div().h(px(1.)).flex_none().bg(rgb(0x1d1f1f)))
        .child(action_row(
            "season-watched",
            primary_label,
            false,
            &open.first,
            move |v, w, cx| {
                v.set_season_actions_watched(
                    current_meta.clone(),
                    season,
                    SeasonScope::Current,
                    current.clone(),
                    w,
                    cx,
                )
            },
            cx,
        ));
    if let Some(previous) = previous {
        let meta = meta.clone();
        panel = panel.child(action_row(
            "season-previous-watched",
            tr(
                cx,
                "episode_mark_previous_seasons_watched",
                "Mark previous seasons as watched",
            )
            .into(),
            true,
            &open.previous,
            move |v, w, cx| {
                v.set_season_actions_watched(
                    meta.clone(),
                    season,
                    SeasonScope::Previous,
                    previous.clone(),
                    w,
                    cx,
                )
            },
            cx,
        ));
    }
    let panel = panel.on_key_down(cx.listener(move |_, event: &KeyDownEvent, w, cx| {
        let mods = event.keystroke.modifiers;
        if mods.platform || mods.control || mods.alt {
            return;
        }
        if matches!(event.keystroke.key.as_str(), "tab" | "up" | "down") {
            cx.stop_propagation();
            if let Some(second) = &second
                && first.is_focused(w)
            {
                second.focus(w, cx);
            } else {
                first.focus(w, cx);
            }
        }
    }));
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_end()
            .justify_center()
            .px(px(10.))
            .pb(px(10.))
            .bg(rgba(0x0000008f))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("season-sheet-dismiss")
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.dismiss_season_actions(w, cx);
                    })),
            )
            .child(panel),
    )
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[path = "season_actions_fixture.rs"]
mod fixture;
