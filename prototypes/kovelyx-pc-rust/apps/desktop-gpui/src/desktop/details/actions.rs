//! What can be done with a title (`DetailActions.svelte`): the way to its streams, and behind the
//! dots what changes the profile.
use super::TEXT as INK;
use crate::desktop::*;
use crate::locale::tr;
use gpui::{Div, FontWeight, Role, Stateful, div, px, rgb, rgba, svg};
use nuvio_core::meta_screen::MetaScreenBackgroundMode as Mode;

const TEXT: f32 = 1.08;
const SIZE: f32 = 56.;
const GAP: f32 = 12.;
const OPEN: Duration = Duration::from_millis(240);

/// `seriesPrimaryActionLabel`: what the play button does, and with which episode.
fn series_action_label(
    action: &nuvio_trackers::primary_action::SeriesPrimaryAction,
    cx: &Context<Player>,
) -> String {
    use crate::locale_format::{Arg, text};
    use nuvio_trackers::primary_action::SeriesPrimaryActionKind as Kind;
    let code = match (action.season_number, action.episode_number) {
        (Some(season), Some(episode)) if action.kind == Kind::UpNext => {
            return text(
                cx,
                "continue_watching_up_next_episode",
                "Next Up • S%1$d E%2$d",
                &[Arg::Number(season), Arg::Number(episode)],
            );
        }
        _ if action.kind == Kind::UpNext => {
            return tr(cx, "continue_watching_up_next", "Next Up").into();
        }
        (Some(season), Some(episode)) => Some(text(
            cx,
            "compose_player_episode_code_full",
            "S%1$d E%2$d",
            &[Arg::Number(season), Arg::Number(episode)],
        )),
        (None, Some(episode)) => Some(text(
            cx,
            "compose_player_episode_code_episode_only",
            "E%1$d",
            &[Arg::Number(episode)],
        )),
        _ => None,
    };
    match (action.kind, code) {
        (Kind::Resume, Some(code)) => text(cx, "action_resume_episode", "Resume %1$s", &[Arg::Text(&code)]),
        (Kind::Resume, None) => tr(cx, "action_resume", "Resume").into(),
        (Kind::WatchAgain, Some(code)) => text(
            cx,
            "action_watch_again_episode",
            "Watch again %1$s",
            &[Arg::Text(&code)],
        ),
        (Kind::WatchAgain, None) => tr(cx, "action_watch_again", "Watch again").into(),
        (_, Some(code)) => text(cx, "action_play_episode", "Play %1$s", &[Arg::Text(&code)]),
        (_, None) => tr(cx, "action_play", "Play").into(),
    }
}

fn play(m: &Arc<MetaDetails>, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    // A shuffled series without an episode left first asks for others.
    let choose =
        a.details.series_action.is_none() && a.details.shuffle.is_some_and(|settings| settings.enabled);
    let ready = a.details.target.is_some() || choose;
    let label: gpui::SharedString = if !ready {
        tr(cx, "playback_unavailable", "Playback unavailable").into()
    } else if choose {
        tr(cx, "shuffle_change_selection", "Choose episodes").into()
    } else if let Some(action) = &a.details.series_action {
        series_action_label(action, cx).into()
    } else if a.details.movie_resume {
        tr(cx, "action_resume", "Resume").into()
    } else if a.details.watched && m.kind != "series" && m.videos.is_empty() {
        tr(cx, "action_watch_again", "Watch again").into()
    } else {
        tr(cx, "action_play", "Play").into()
    };
    let palette = shell::colors(a);
    let (ground, ink) = if ready {
        (rgb(INK), rgb(palette.background.to_rgb_u32()))
    } else {
        (rgb(palette.background_card.to_rgb_u32()), rgba(INK << 8 | 97))
    };
    let button = div()
        .id("show-streams")
        .role(Role::Button)
        .aria_label(label.clone())
        .flex_1()
        .min_w_0()
        .h(px(SIZE))
        .rounded(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .bg(ground)
        .text_color(ink)
        .child(svg().path("icon-play").size(px(20.)).text_color(ink))
        .child(
            div()
                .text_size(px(16. * TEXT))
                .line_height(px(20. * TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(label),
        );
    if choose {
        return button
            .cursor_pointer()
            .on_click(cx.listener(|v, _, _, cx| v.choose_shuffled(cx)));
    }
    let Some(video) = a.details.target.clone() else {
        return button;
    };
    let (title, held) = (m.clone(), (m.clone(), video.clone()));
    let open = move |v: &mut Player, cx: &mut Context<Player>| {
        v.streams(title.clone(), video.clone(), cx);
    };
    let clicked = open.clone();
    let ring = palette.focus_ring.to_rgb_u32();
    let bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>> = Default::default();
    let button = button
        .cursor_pointer()
        .child(a.spatial.ring("details:play".into(), 40., ring))
        .child(zoom_menu::measure(bounds.clone()))
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
    // Held, it shows every source of a profile that has the app choose one.
    let choosing = a.data.as_ref().is_some_and(|data| data.chooses_sources());
    let button = if choosing {
        zoom_menu::opens(
            button,
            bounds,
            move |v, _, cx| v.streams_by_hand(held.0.clone(), held.1.clone(), cx),
            cx,
        )
    } else {
        button
    };
    let button = spatial::bare_target(button, "details:play".into(), a, cx, open);
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let button = if nuvio_engines::servers::models::ServerItemRef::is_server_id(Some(&m.id)) {
        button
            .relative()
            .child(media_servers::tests::saved_provider_fixture::mark((
                "details-play",
                0,
            )))
    } else {
        button
    };
    button
}

struct Round {
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    size: f32,
    active: bool,
}

fn round(
    round: Round,
    a: &Desktop,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> Stateful<Div> {
    let palette = shell::colors(a);
    let card = palette.background_card.to_rgb_u32();
    let ground = match (round.active, stage_is_plain(a)) {
        (true, _) => rgb(INK),
        (_, true) if round.id == "details-more" => rgba(card << 8 | 209),
        (_, true) => rgb(card),
        _ => rgba(INK << 8 | 20),
    };
    let ink = if round.active {
        palette.background.to_rgb_u32()
    } else {
        INK
    };
    let clicked = action.clone();
    let key = format!("details:{}", round.id);
    let button = div()
        .id(round.id)
        .role(Role::Button)
        .aria_label(round.label)
        .cursor_pointer()
        .flex_none()
        .size(px(SIZE))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(ground)
        .child(svg().path(round.icon).size(px(round.size)).text_color(rgb(ink)))
        .child(
            a.spatial
                .ring(key.clone(), SIZE / 2., palette.focus_ring.to_rgb_u32()),
        )
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
    let button = tooltip::attach(button, round.id, round.label, a, cx);
    spatial::bare_target(button, key, a, cx, action)
}

/// `LocalOnBackdrop`: without a picture's color the buttons have the theme's.
pub(in crate::desktop) fn stage_is_plain(a: &Desktop) -> bool {
    super::stage::mode(a) == Mode::Normal
}

pub(super) fn row(m: &Arc<MetaDetails>, a: &Desktop, cx: &Context<Player>) -> Div {
    let goal = if a.details_menu { 1. } else { 0. };
    let (shown, moving) = motion::glide(&a.details_ui.menu, goal, OPEN, motion::standard, cx);
    let (seen, saved) = (m.clone(), m.clone());
    let mut hidden = Vec::new();
    let shuffles = a.details.shuffle.is_some_and(|settings| settings.enabled);
    let shuffle = a.details.shuffle.map(|settings| {
        let on = settings.enabled;
        let round_button = Round {
            id: "toggle-shuffle",
            label: if on {
                tr(cx, "shuffle_stop", "Stop shuffle")
            } else {
                tr(cx, "random_episode_title", "Shuffle")
            },
            icon: "material:shuffle",
            size: 21.,
            active: on,
        };
        round(round_button, a, cx, |v, cx| v.press_shuffle(cx))
    });
    let mut pinned = None;
    if shuffles {
        pinned = shuffle;
    } else {
        hidden.extend(shuffle);
    }
    hidden.push(round(
        Round {
            id: "toggle-watched",
            label: if a.details.watched {
                tr(cx, "hero_mark_unwatched", "Mark as unwatched")
            } else {
                tr(cx, "hero_mark_watched", "Mark as watched")
            },
            icon: if a.details.watched {
                "material:checkCircle"
            } else {
                "material:checkCircleOutline"
            },
            size: 21.,
            active: a.details.watched,
        },
        a,
        cx,
        move |v, cx| v.set_title_watched(seen.clone(), None, cx),
    ));
    let library = round(
        Round {
            id: "toggle-library",
            label: if a.saved {
                tr(cx, "hero_remove_from_library", "Remove from library")
            } else {
                tr(cx, "hero_add_to_library", "Add to library")
            },
            icon: if a.saved { "material:check" } else { "material:add" },
            size: 21.,
            active: a.saved,
        },
        a,
        cx,
        move |v, cx| v.toggle_saved(saved.clone(), cx),
    );
    // Held, it shows every list the title can be in.
    let title = m.clone();
    let lists = move |v: &mut Player, _: gpui::Bounds<gpui::Pixels>, cx: &mut Context<Player>| {
        let item = LibraryItem::from_details(&title, services::now());
        v.choose_lists(item, cx);
    };
    let bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>> = Default::default();
    let library = library.child(zoom_menu::measure(bounds.clone()));
    hidden.push(zoom_menu::opens(library, bounds, lists, cx));
    let count = hidden.len() as f32;
    let room = count * SIZE + (count - 1.) * GAP;
    let label = tr(cx, "details_actions_menu_label", "More actions");
    let dots = Round {
        id: "details-more",
        label,
        icon: if a.details_menu {
            "material:moreVert"
        } else {
            "details-more"
        },
        size: 24.,
        active: a.details_menu,
    };
    let more = round(dots, a, cx, |v, cx| {
        let a = v.app();
        a.details_menu = !a.details_menu;
        cx.notify();
    });
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let more = more.child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| localized_stream_details_fixture::record(label, bounds),
        )
        .absolute()
        .inset_0(),
    );
    let actions = div()
        .ml(px(GAP))
        .mr(px(GAP * shown))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(GAP))
        .w(px(room * shown))
        .h(px(SIZE))
        .opacity(shown)
        // The tooltips are above the buttons.
        .when(shown < 1., |actions| actions.overflow_hidden())
        .when(shown > 0., |actions| actions.children(hidden));
    div()
        .flex()
        .items_center()
        .w_full()
        .max_w(px(520.))
        .h(px(SIZE))
        .child(play(m, a, cx))
        .children(pinned.map(|button| div().ml(px(GAP)).child(button)))
        .child(actions)
        .child(more)
        .children(motion::next_frame(moving))
}
