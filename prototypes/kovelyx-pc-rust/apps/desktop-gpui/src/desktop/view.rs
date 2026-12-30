//! Native GPUI screen tree. Labels, interactions and section order follow the desktop release.
use super::*;
use gpui::{ClickEvent, Div, ElementId, FontWeight, Role, SharedString, Stateful, div, px, rgb};
pub(super) fn row() -> Div {
    div().flex().flex_row().items_center().gap_3()
}
pub(super) fn col() -> Div {
    div().flex().flex_col().gap_3()
}
pub(super) fn heading(t: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(30.))
        .font_weight(FontWeight::BOLD)
        .child(t.into())
}
pub(super) fn muted(t: impl Into<SharedString>) -> Div {
    div().text_color(rgb(0xbdbbc4)).child(t.into())
}
pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    // `--nuvio-overlay-hover` over the card color.
    plain_button(id, label, cx, action).hover(|s| s.bg(rgb(0x313131)))
}
/// A button whose own colors stay the same under the pointer.
pub(super) fn plain_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .reach(cx)
        .cursor_pointer()
        .flex_none()
        .px_4()
        .py_2()
        .rounded(px(12.))
        .bg(rgb(shell::palette().background_card.to_rgb_u32()))
        .focus_visible(|s| s.border_2().border_color(rgb(0xf5f7f8)))
        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| action(v, cx)))
        .child(label)
}
pub(super) use super::text_field::input;
pub(super) fn home_shelf(
    id: impl Into<ElementId>,
    key: super::home_scroll::ShelfKey,
    contents: Div,
    pad: f32,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let surface = shell::colors(a).background_card.to_rgb_u32();
    a.home.shelf_scroll.shelf(
        id,
        key,
        contents,
        &a.home.scroll,
        pad,
        surface,
        cx.listener(|v, _, _, cx| {
            v.app().hold = None;
            cx.notify();
        }),
    )
}

fn addons_inline(width: f32, rail: f32) -> bool {
    width - rail >= 960.
}

#[cfg(test)]
mod addons_shell_tests {
    use super::addons_inline;

    #[test]
    fn inline_addons_uses_available_settings_width() {
        assert!(!addons_inline(1024., 68.));
        assert!(addons_inline(1028., 68.));
        assert!(!addons_inline(1151., 192.));
        assert!(addons_inline(1152., 192.));
        assert!(!addons_inline(959., 0.));
        assert!(addons_inline(960., 0.));
    }
}

fn addons_standalone(content: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let rtl = crate::locale::is_rtl(cx);
    let back = crate::locale::tr(cx, "action_back", "Back");
    let fullscreen = crate::locale::tr(cx, "action_fullscreen", "Fullscreen");
    let header = row()
        .h(px(68.))
        .px(px(16.))
        .flex_none()
        .justify_between()
        .when(rtl, |r| r.flex_row_reverse())
        .child(
            row()
                .gap(px(8.))
                .when(rtl, |r| r.flex_row_reverse())
                .child(
                    div()
                        .id("addon-back")
                        .role(Role::Button)
                        .aria_label(back)
                        .reach(cx)
                        .size(px(48.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .rounded_full()
                        .hover(|r| r.bg(gpui::rgba(0xffffff16)))
                        .focus_visible(|r| r.border_1().border_color(rgb(0xf5f7f8)))
                        .child(
                            gpui::svg()
                                .path(if rtl { "settings-back-rtl" } else { "nav-back" })
                                .size(px(22.))
                                .text_color(rgb(0xf5f7f8)),
                        )
                        .on_click(cx.listener(|v, _, _, cx| super::settings::addons_back(v, cx)))
                        .on_key_down(cx.listener(|v, event, _, cx| {
                            if super::settings::activate_key(event) {
                                super::settings::addons_back(v, cx);
                                cx.stop_propagation();
                            }
                        })),
                )
                .child(
                    div()
                        .lines(38., 48.)
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xf5f7f8))
                        .child(crate::locale::tr(cx, "addons_overview_addons", "Addons")),
                ),
        )
        .child(
            div()
                .id("addon-fullscreen")
                .role(Role::Button)
                .aria_label(fullscreen)
                .reach(cx)
                .size(px(48.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded_full()
                .hover(|r| r.bg(gpui::rgba(0xffffff16)))
                .focus_visible(|r| r.border_1().border_color(rgb(0xf5f7f8)))
                .child(
                    gpui::svg()
                        .path("icon-fullscreen")
                        .size(px(24.))
                        .text_color(rgb(0xf5f7f8)),
                )
                .on_click(|_, window, _| window.toggle_fullscreen())
                .on_key_down(|event, window, cx| {
                    if super::settings::activate_key(event) {
                        window.toggle_fullscreen();
                        cx.stop_propagation();
                    }
                }),
        );
    let scroll = a.panes.handle("addons-standalone");
    let bar = super::scrollbar::vertical(
        "addons-standalone-scrollbar",
        &scroll,
        super::scrollbar::Tone::themed(a),
    );
    let list = div()
        .id("addons-standalone-scroll")
        .size_full()
        .px(px(16.))
        .pt(px(6.))
        .pb(px(24.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .child(content);
    col().size_full().min_h_0().gap_0().child(header).child(
        div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(bar),
    )
}

pub fn render(v: &mut Player, window: &mut Window, cx: &mut Context<Player>) -> Stateful<Div> {
    v.finish_hero_replacement(cx);
    v.reveal_refreshes(false);
    v.sync_home_preview(window, cx);
    super::controller::sync(v, window, cx);
    if !window.is_window_active() {
        v.app().hold = None;
    }
    v.apply_auth_blur(window, cx);
    super::toast::sync(v, cx);
    if v.app().zoom.is_none()
        && let Some(focus) = v.app().focus_return.take()
    {
        focus.focus(window, cx);
    }
    let player_idle = v.commands.is_none();
    let state = v.desktop.as_mut().unwrap();
    state.input_focus = Some(v.focus.clone());
    if state.input_handles.is_none() {
        state.input_handles = Some(super::focus::Inputs::new(window, cx));
    }
    let width = f32::from(window.viewport_size().width);
    let height = f32::from(crate::title_bar::room(window).height);
    let sidebar = super::shell::uses_sidebar(state, width);
    let rail = if sidebar { super::shell::reserved(state) } else { 0. };
    let narrow = width < 700.;
    let addon_page = matches!(state.page, Page::Section(Section::Addons));
    let inline_addons = addon_page && state.data.is_some() && addons_inline(width, rail);
    let standalone_addons = addon_page && !inline_addons;
    let full_calendar = matches!(state.page, Page::Calendar);
    let own_page = super::library::own_page(&state.page) || matches!(state.page, Page::EditProfile(_) | Page::Party);
    let own_header = full_calendar || own_page;
    let main = state
        .data
        .as_ref()
        .and_then(|_| super::shell::main_tab(&state.page))
        .filter(|_| !full_calendar && !own_page && !standalone_addons);
    let side = main.is_some() && sidebar;
    use super::profile_switcher::Place;
    let place = main.map(|_| if side { Place::Sidebar } else { Place::TopBar });
    state.switcher.keep_visible(place);
    if place != Some(Place::TopBar) {
        state.topbar.cancel_hidden_press();
    }
    let ground = if state.appearance.amoled {
        0
    } else {
        shell::colors(state).background.to_rgb_u32()
    };
    state.arrive();
    state
        .page_fade
        .draw(&state.page, ground, window, cx.reduce_motion());
    let a: &Desktop = state;
    a.dropdown.fits(height);
    let grown = |side: f32| side * (1. + super::poster_card::GROWTH);
    let look = super::poster_shelf::look(a);
    let posters = look.width.max(look.height);
    let watching = super::continue_watching::card::size(a, width);
    let cinematic = a.data.as_ref().is_some_and(|data| match a.page {
        Page::Section(Section::Home) => {
            a.home.settings.hero_enabled
                && super::home::background_mode(&data.poster.home_background_mode)
                    == nuvio_core::meta_screen::MetaScreenBackgroundMode::Cinematic
        }
        Page::Details(_) | Page::Opening(_) => {
            data.meta_screen.background_mode == nuvio_core::meta_screen::MetaScreenBackgroundMode::Cinematic
        }
        _ => false,
    });
    a.artwork
        .begin([posters, watching.0.max(watching.1)].map(grown), cinematic, window);
    if let Some(cache) = a.data.as_ref().and_then(|data| data.images.as_ref()) {
        a.artwork.look_again(cache, cx);
    }
    super::exact::begin();
    a.spatial.begin(a, window, cx);
    // Forward has no browsing action. Give Back to the focused sheet first, then
    // the page, exactly as for Escape. Recheck the route after mouse dispatch.
    let player = cx.weak_entity();
    let navigation = crate::navigation_buttons(move |direction, window, cx| {
        if *direction == gpui::NavigationDirection::Back {
            let player = player.clone();
            window.defer(cx, move |window, cx| {
                if player.upgrade().is_some_and(|entity| entity.read(cx).shows_app()) {
                    window.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("fixed key"), cx);
                }
            });
        }
    });
    let mut root = div()
        .id("nuvio-desktop")
        .size_full()
        .flex()
        .flex_col()
        .bg(rgb(ground))
        .text_color(rgb(0xf5f5f5))
        .font_family(crate::assets::ui_font_family())
        .tab_group()
        .tab_stop(false)
        .track_focus(&v.focus)
        .child(navigation)
        .on_key_down(cx.listener(|v, event: &gpui::KeyDownEvent, window, cx| {
            if v.switcher_key(event, cx) {
                cx.stop_propagation();
                return;
            }
            if v.app().zoom.is_some() {
                if event.keystroke.key == "escape" {
                    v.close_zoom_menu(cx);
                    cx.stop_propagation();
                } else {
                    v.spatial_key(event, window, cx);
                }
                return;
            }
            if v.detail_trailer_key(event, window, cx) {
                return;
            }
            if v.resume_launch_escape(event, cx) {
                return;
            }
            let size = window.viewport_size();
            if !v.catalog_key(event, size.width.into(), cx) {
                v.desktop_key(event, window, cx);
            }
        }));
    let person_page = matches!(a.page, Page::People(_));
    let mut page = match &a.page {
        Page::Calendar => super::calendar::render(a, (width, height), window, cx),
        Page::Party => super::party::render(a, window, cx),
        Page::LibraryExtras(s) => super::library::view(s, a, width, window, cx),
        Page::Starting => {
            col()
                .size_full()
                .items_center()
                .justify_center()
                .when_some(a.notice.clone(), |page, error| {
                    page.child(muted(error))
                        .child(button("retry", "Try again", cx, |v, cx| v.start_desktop(cx)))
                })
        }
        Page::Auth => super::auth::render(a, width, height, cx).children(super::auth_server::button(a, cx)),
        Page::People(page) => super::people::render(page, a, (width, height), window, cx),
        Page::Profiles(s) => super::profile_picker::render(s, a, window, cx),
        Page::EditProfile(d) => super::profile_editor::view(d, a, width, window, cx),
        Page::Section(s) => {
            let mut p = col().child(heading(s.caption(cx)));
            match s {
                Section::Home => {
                    let is_home = *s == Section::Home;
                    let content_width = (width - rail).max(1.);
                    let pad = super::home::padding(content_width);
                    if is_home {
                        let hero = super::home::hero(
                            a,
                            content_width,
                            (width - content_width).max(0.),
                            height,
                            window,
                            cx,
                        );
                        p = col()
                            .when(hero.is_none() && sidebar, |p| p.pt(px(10.)))
                            .gap(px(super::home::ROWS_GAP))
                            .when_some(hero, |p, hero| p.child(hero))
                    }

                    if is_home
                        && (!a.home.continue_rows.items.is_empty()
                            || !a.home.continue_rows.upcoming.is_empty())
                    {
                        p = p.child(super::continue_watching::shelf(a, content_width, pad, cx));
                    }
                    if is_home && let Some(empty) = super::home::empty_card(a, pad, cx) {
                        p = p.child(empty);
                    }
                    p = p.children(super::home::rows(a, content_width, pad, cx));
                    if a.home.awaiting_layout() {
                        for _ in 0..3 {
                            p = p.child(super::home::skeleton_row(a, content_width, pad, cx));
                        }
                    } else if !a.home.is_loading() {
                        a.home.skeleton_since.set(None);
                    }
                    p
                }
                Section::Search => super::catalog::search_view(a, width - rail, window, cx),
                Section::Library => super::library::saved::render(a, width - rail, height, window, cx),
                Section::Addons => {
                    let content = super::settings::addons::screen(a, cx);
                    if inline_addons {
                        content
                    } else {
                        addons_standalone(content, a, cx)
                    }
                }
                Section::Settings => super::settings::root(a, width - rail, cx),
            }
        }
        Page::Details(m) => super::details::screen(m, a, width, window, cx),
        Page::Opening(opening) => super::details::open::screen(opening, a, height, cx),
        Page::Streams { meta, video, rows } => {
            super::streams::screen(meta, video, rows, a, width, height, cx)
        }
        Page::Catalog(r) => super::catalog::screen(a, r, width, height, cx),
        Page::Setting(name) if super::settings::handles(name) => {
            super::settings::render(name, a, width - rail, cx)
        }
        Page::Setting(name) => col().child(heading(super::settings::page_caption(name, cx).to_owned())),
    };
    let settings = super::settings::is_settings_page(&a.page);
    if settings && !standalone_addons {
        page = super::settings::layout(
            page,
            a,
            width - if side { rail } else { 0. },
            side,
            cx,
        );
    }
    let top = main.filter(|_| !side);
    match top {
        // They go on under the bar when they scroll. The banner begins there.
        Some(Section::Home) if super::home::shows_hero_slot(a) => {}
        Some(Section::Home) => page = col().pt(px(super::topbar::CHROME)).child(page),
        Some(_) if settings && !standalone_addons => {}
        Some(_) => root = root.child(div().h(px(super::topbar::CHROME)).flex_none()),
        None => {}
    }
    if a.data.is_some() {
        if !a.back.is_empty()
            && !person_page
            && !settings
            && !own_header
            && !matches!(
                a.page,
                Page::Catalog(_)
                    | Page::Details(_)
                    | Page::Opening(_)
                    | Page::Streams { .. }
            )
        {
            let title = super::library::page_title(&a.page, cx);
            let pad = super::home::padding(width);
            root = root.child(
                super::shell::page_header(
                    title,
                    super::library::exchange::actions(&a.page, a, cx),
                    a,
                    pad,
                    cx,
                )
                .when(side, |header| header.ml(px(super::shell::reserved(a)))),
            )
        }
        if !person_page
            && !settings
            && !own_header
            && !matches!(
                a.page,
                Page::Section(Section::Home | Section::Search | Section::Library | Section::Addons)
                    | Page::Catalog(_)
                    | Page::Details(_)
                    | Page::Opening(_)
                    | Page::Streams { .. }
            )
        {
            page = if super::library::page_title(&a.page, cx).is_some() {
                page.px(px(super::home::padding(width))).pt(px(8.)).pb(px(18.))
            } else {
                page.p(px(if narrow { 16. } else { 32. }))
            };
        }
        if side && !settings {
            page = page.ml(px(super::shell::reserved(a)))
        }
    }
    let root = root.when_some(
        matches!(a.page, Page::Section(Section::Home))
            .then(|| super::home::persistent_background(a))
            .flatten(),
        |r, backdrop| r.relative().child(backdrop),
    );
    let root = match &a.page {
        Page::Details(m) => {
            root.relative()
                .child(super::details::backdrop(m, a, (width, height), window, cx))
        }
        _ => root,
    };
    let scrolls = !settings
        && !full_calendar
        && !own_page
        && !person_page
        && !matches!(
            a.page,
            Page::Catalog(_) | Page::Section(Section::Search | Section::Library)
        );
    let position = match &a.page {
        Page::Section(Section::Home) => &a.home.scroll,
        Page::Details(_) => &a.series_ui.page_scroll,
        _ => &a.page_scroll,
    };
    let locked = matches!(a.page, Page::Section(Section::Home) | Page::Details(_));
    let scroller = div()
        .id("page-scroll")
        .size_full()
        .when(scrolls, |e| e.overflow_y_scroll().track_scroll(position))
        .when(scrolls && locked, |e| e.restrict_scroll_to_axis())
        .when(settings && side, |e| e.pl(px(super::shell::reserved(a))))
        .when(matches!(a.page, Page::Section(Section::Home)), |e| {
            e.on_scroll(cx.listener(|v, event, _, cx| {
                let home = &mut v.app().home;
                home.shelf_scroll.observe_page_scroll(event);
                cx.notify();
            }))
        })
        .child(page);
    // The streams list and the wide panes carry their own bar.
    let bar = (scrolls && !matches!(a.page, Page::Streams { .. })).then(|| {
        let tone = match &a.page {
            Page::Details(m) => super::details::scrollbar_tone(m, a),
            _ => None,
        };
        let tone = tone.unwrap_or_else(|| super::scrollbar::Tone::themed(a));
        super::scrollbar::vertical("page-scrollbar", position, tone)
    });
    let drags = matches!(a.page, Page::Section(Section::Home) | Page::Details(_));
    let player = cx.weak_entity();
    let stretch = match &a.page {
        Page::Section(Section::Home) if super::home::shows_hero_slot(a) => Some(&a.home.stretch),
        Page::Details(_) => Some(&a.details_ui.stretch),
        _ => None,
    };
    let stretch = stretch.cloned();
    let wheel = stretch.as_ref().map(|stretch| stretch.area(position));
    let drag = (scrolls && drags).then(|| {
        a.page_mover
            .area_under(position, gpui::Axis::Vertical, stretch, move |_, cx| {
                let _ = player.update(cx, |v, cx| {
                    v.app().hold = None;
                    v.app().preview.clear();
                    cx.notify();
                });
            })
    });
    let root = root.child(
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .children(drag)
            .children(wheel)
            .child(scroller)
            .children(bar),
    );
    let back = match &a.page {
        Page::Details(_) | Page::Opening(_) => Some(super::home::padding(width)),
        Page::Streams { .. } => Some(super::home::padding(width)),
        _ => None,
    };
    let root = root.children(back.map(|pad| super::details::overlay(pad, cx)));
    let root = root
        .when_some(main.filter(|_| side), |r, selected| {
            r.relative().child(super::shell::sidebar(a, selected, height, window, cx))
        })
        .when_some(top, |r, selected| {
            r.relative().child(super::topbar::render(a, selected, width, window.scale_factor(), cx))
        });
    let root = root
        .relative()
        .children(modal(super::series::season_actions::menu(a, cx)))
        .children(modal(super::library::downloads_overlay(a, height, window, cx)))
        .children(modal(super::comments::overlay(a, height, cx)))
        .children(modal(super::shuffle::overlay(a, height, window, cx)))
        .children(modal(super::detail_trailer::overlay(
            a, width, height, window, cx,
        )));
    root.relative()
        .children(super::poster_preview::overlay(a, (width, height), window, cx))
        .children(modal(super::auth_server::overlay(a, window, cx)))
        .children(modal(super::streams::overlay(a, window, cx)))
        .children(modal(super::settings::trackers::overlay(a, window, cx)))
        .children(modal(super::settings::controls::overlay(a, window, cx)))
        .children(modal(super::rating_sheet::overlay(a, cx)))
        .children(modal(super::library_lists::overlay(a, window, cx)))
        .children(modal(super::party::overlay(a, window, cx)))
        .children(modal(super::rewatch::overlay(a, window, cx)))
        .when_some(super::resume_launch::overlay(a, player_idle, width, height, cx), |r, prompt| {
            r.child(prompt)
        })
        .children(modal(super::zoom_menu::overlay(a, window, cx)))
        .children(modal(super::library::manage::overlay(a, height, cx)))
        .children(modal(super::library::editor::overlay(a, height, cx)))
        .children(modal(super::library::editor::delete_dialog(a, window, cx)))
        .children(modal(super::profile_picker::overlay(a, cx)))
        .children(modal(super::profile_editor::overlay(a, window, cx)))
        .children(modal(super::profile_switcher::popup(a, width, height, cx)))
        .children(super::toast::busy(a))
        .children(super::toast::overlay(a))
        .children(super::spatial::hints::toolbar(a, cx))
        .child(a.wheel.area(&a.spatial))
        .child(a.spatial.finish())
}
