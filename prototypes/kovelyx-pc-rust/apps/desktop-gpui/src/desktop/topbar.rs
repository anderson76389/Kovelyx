//! The desktop top bar (`DesktopNavigationBar.kt`, `NavBar.svelte`): four tabs, a pill that slides
//! between them, labels that grow, and the profile switcher under a held last tab.
use super::{jelly::Jelly, motion, profile_switcher::Place, shell, spatial, *};
use gpui::{
    Bounds, Div, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Role, Stateful, canvas, div, linear_color_stop, linear_gradient, px, rgb, rgba, svg,
};
use nuvio_core::settings::NavBarStyle;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

pub(super) const CHROME: f32 = 112.;
const INSET: f32 = 4.;
const LARGE: f32 = 1600.;
const NARROW: f32 = 800.;
/// What a label adds to its tab, and the space between it and the icon.
const LABEL: f32 = 64.;
const LABEL_GAP: f32 = 6.;
const LABEL_WIDEST: f32 = 62.;
const LABELS: Duration = Duration::from_millis(320);
const GLOW: Duration = Duration::from_millis(420);
const HOLD: Duration = Duration::from_millis(500);
/// A held tab that moves further than this is dragged instead.
const SLOP: f32 = 18.;
const GLOW_REACH: f32 = 300.;
const TABS: [(Section, &str); 4] = [
    (Section::Home, "top-home"),
    (Section::Search, "nav-search"),
    (Section::Library, "nav-library"),
    (Section::Settings, "top-person"),
];

/// The press that is moving the pill, or that opened the switcher.
struct Press {
    at: Point<Pixels>,
    switching: bool,
    _hold: Option<gpui::Task<()>>,
}

pub(super) struct Bar {
    jelly: RefCell<Jelly>,
    drawn: Cell<Option<Instant>>,
    labels: Cell<Option<motion::Glide>>,
    frost: Cell<Option<motion::Glide>>,
    glow: Cell<Option<motion::Glide>>,
    widths: Rc<RefCell<[f32; 4]>>,
    track: Rc<Cell<Bounds<Pixels>>>,
    press: Option<Press>,
}
impl Default for Bar {
    fn default() -> Self {
        Self {
            jelly: RefCell::new(Jelly::new(0)),
            drawn: Cell::new(None),
            labels: Cell::new(None),
            frost: Cell::new(None),
            glow: Cell::new(None),
            widths: Rc::new(RefCell::new([44.; 4])),
            track: Default::default(),
            press: None,
        }
    }
}

impl Bar {
    /// The bar disappeared before mouse-up. Drop any pending long-press timer.
    pub(super) fn cancel_hidden_press(&mut self) {
        if self.press.take().is_some() {
            self.jelly.get_mut().dragging = false;
        }
    }
}

fn icon_size(viewport: f32) -> f32 {
    if viewport < NARROW {
        26.
    } else if viewport > LARGE {
        30.
    } else {
        28.
    }
}
/// The bar's width at this share of its labels.
fn track_width(viewport: f32, labels: f32) -> f32 {
    ((icon_size(viewport) + 20. + LABEL * labels) * 4. + INSET * 2.).min((viewport - 32.).max(40.))
}

fn expanded(style: NavBarStyle, on_home: bool, hero: bool, hovered: bool, scrolled: bool) -> bool {
    match style {
        NavBarStyle::Expanded => true,
        NavBarStyle::Compact => false,
        _ => hovered || !on_home || (!hero && !scrolled),
    }
}

fn blend(from: u32, to: u32, share: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |result, shift| {
        let (a, b) = (((from >> shift) & 255) as f32, ((to >> shift) & 255) as f32);
        result | (((a + (b - a) * share).round() as u32) << shift)
    })
}

/// The glow's strength this far from the press: 43 % of the middle at 45 % of its reach.
fn glow_at(distance: f32) -> f32 {
    let t = distance.abs() / GLOW_REACH;
    if t < 0.45 {
        1. - 0.57 * t / 0.45
    } else {
        (0.43 * (1. - (t - 0.45) / 0.55)).max(0.)
    }
}

/// `drawJellyGlow` over one rounded shape. The bar is flat against the glow's reach, so the glow is
/// shaded along it only.
fn paint_glow(
    shape: Bounds<Pixels>,
    press: f32,
    radius: Pixels,
    accent: u32,
    alpha: f32,
    window: &mut Window,
) {
    let (left, right) = (f32::from(shape.left()), f32::from(shape.right()));
    let middle = press.clamp(left, right);
    let tone = |x: f32| rgba(accent << 8 | (alpha * glow_at(x - press) * 255.).round() as u32);
    for (from, to, first) in [(left, middle, true), (middle, right, false)] {
        if to - from < 0.5 {
            continue;
        }
        let part = Bounds::from_corners(
            gpui::point(px(from), shape.top()),
            gpui::point(px(to), shape.bottom()),
        );
        let round = |yes| if yes { radius } else { px(0.) };
        window.paint_quad(
            gpui::fill(
                part,
                linear_gradient(
                    90.,
                    linear_color_stop(tone(from), 0.),
                    linear_color_stop(tone(to), 1.),
                ),
            )
            .corner_radii(gpui::Corners {
                top_left: round(first || middle <= left),
                bottom_left: round(first || middle <= left),
                top_right: round(!first || middle >= right),
                bottom_right: round(!first || middle >= right),
            }),
        );
    }
}

/// Where the bar is, and where things in it are once they are on whole pixels of the screen. Each of them
/// is rounded once, from where it really is: rounded one after the other they tremble while the bar grows.
#[derive(Clone, Copy)]
struct Grid {
    left: f32,
    scale: f32,
}
impl Grid {
    fn whole(self, x: f32) -> f32 {
        (x * self.scale).round() / self.scale
    }
    fn origin(self) -> f32 {
        self.whole(self.left)
    }
    /// From the bar's left edge as it is drawn.
    fn at(self, x: f32) -> f32 {
        self.whole(self.left + x) - self.origin()
    }
}

pub(super) fn render(
    a: &Desktop,
    selected: Section,
    viewport: f32,
    scale: f32,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let bar = &a.topbar;
    let popup = a.switcher.shows(Place::TopBar);
    let hovered = a.topbar_hovered || popup;
    let offset = match &a.page {
        Page::Section(Section::Home) => f32::from(a.home.scroll.offset().y),
        Page::Section(Section::Settings) | Page::Setting(_) => a
            .panes
            .all()
            .iter()
            .map(|pane| f32::from(pane.offset().y))
            .fold(0., f32::min),
        _ => 0.,
    };
    let home = selected == Section::Home;
    let scrolled = offset < if selected == Section::Settings { -70. } else { -35. };
    let labelled = expanded(
        a.appearance.style,
        home,
        a.home.settings.hero_enabled,
        hovered,
        scrolled,
    );
    let share = |on: bool| if on { 1. } else { 0. };
    let (labels, growing) = motion::glide(&bar.labels, share(labelled), LABELS, motion::standard, cx);
    let frosted = hovered || (home || selected == Section::Settings) && scrolled;
    let (frost, frosting) = motion::glide(&bar.frost, share(frosted), LABELS, motion::standard, cx);
    let (glow, glowing) = motion::glide(
        &bar.glow,
        share(a.appearance.glow),
        GLOW,
        |x| motion::bezier(0.2, 0., 0., 1., x),
        cx,
    );

    let icon = icon_size(viewport);
    let (width, height) = (track_width(viewport, labels), icon + 20.);
    let index = TABS.iter().position(|(tab, _)| *tab == selected).unwrap_or(0);
    let mut jelly = bar.jelly.borrow_mut();
    jelly.resize(width, height);
    if !jelly.dragging && jelly.goal() != index as f32 {
        jelly.select(index);
    }
    let now = super::frame_clock::steady(cx.background_executor().now());
    if cx.reduce_motion() && !jelly.dragging {
        jelly.settle();
    } else if jelly.running {
        let before = bar.drawn.replace(Some(now)).unwrap_or(now);
        jelly.advance(now.saturating_duration_since(before).as_secs_f32());
    }
    if !jelly.running {
        bar.drawn.set(None);
    }
    let (frame, sliding) = (jelly.frame(), jelly.running);
    drop(jelly);

    let accent = shell::colors(a).secondary.to_rgb_u32();
    let slot = (width - INSET * 2.) / 4.;
    let grid = Grid {
        left: (viewport - width) / 2. + frame.lean,
        scale,
    };
    let pill = {
        let (w, h) = (slot * frame.pill_width, (height - INSET * 2.) * frame.pill_height);
        let middle = INSET + (frame.position + 0.5) * slot;
        (
            middle - w / 2. + grid.left - grid.origin(),
            (height - h) / 2.,
            w,
            h,
        )
    };
    let pill_radius = pill.2.min(pill.3) / 2.;
    let swell = (frame.track - 1.) / 2.;
    let strength = 0.15 * frame.glow * glow;
    let surface = blend(0x0f0f11, 0x1c1c1e, frost) << 8 | (51. + 25.5 * frost).round() as u32;
    let sheen = |alpha: f32| rgba(0xffffff00 | (alpha * frost * 255.).round() as u32);
    let track = div()
        .id("top-navigation-track")
        .role(Role::TabList)
        .absolute()
        .left(px(grid.origin()))
        .top(px(frame.drop))
        .w(px(grid.at(width)))
        .h(px(height))
        .occlude()
        .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
            let a = v.app();
            if a.topbar_hovered != *hovered {
                a.topbar_hovered = *hovered;
                cx.notify()
            }
        }))
        .child(
            div()
                .absolute()
                .left(px(-width * swell))
                .right(px(-width * swell))
                .top(px(-height * swell))
                .bottom(px(-height * swell))
                .rounded_full()
                .bg(rgba(surface)),
        )
        .when(frost > 0., |track| {
            track.child(div().absolute().inset_0().rounded_full().bg(linear_gradient(
                180.,
                linear_color_stop(sheen(0.12), 0.),
                linear_color_stop(sheen(0.), 1.),
            )))
        })
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let press = f32::from(bounds.left()) + grid.left - grid.origin() + frame.press_x;
                    if strength > 0. {
                        paint_glow(bounds, press, px(height / 2.), accent, strength, window);
                    }
                    let shape = Bounds::new(
                        bounds.origin + gpui::point(px(pill.0), px(pill.1)),
                        gpui::size(px(pill.2), px(pill.3)),
                    );
                    window
                        .paint_quad(gpui::fill(shape, rgba(accent << 8 | 38)).corner_radii(px(pill_radius)));
                    if strength > 0. {
                        paint_glow(shape, press, px(pill_radius), accent, strength, window);
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
    let can_switch = a.data.is_some() && !a.switcher.profiles.is_empty();
    let mut tabs = div().absolute().inset_0();
    for (i, (tab, asset)) in TABS.into_iter().enumerate() {
        let caption = tab.caption(cx);
        let profile_button = tab == Section::Settings && can_switch;
        let covered = (1. - (frame.position - i as f32).abs()).clamp(0., 1.);
        let grown = 1. + (frame.content - 1.) * covered;
        let label_width = bar.widths.borrow()[i].min(LABEL_WIDEST);
        let content = (icon + (label_width + LABEL_GAP) * labels).min((slot - 16.).max(0.)) * grown;
        let (from, to) = (INSET + slot * i as f32, INSET + slot * (i + 1) as f32);
        let tall = icon * grown;
        let tone = |to| rgb(blend(0x969ca3, to, covered));
        let picture = match a.topbar_profile.as_ref().filter(|_| tab == Section::Settings) {
            Some(profile) => {
                super::profile_switcher::avatar(profile, tab == selected, icon * grown, a).into_any_element()
            }
            None => svg()
                .path(asset)
                .size(px((icon - 10.) * grown))
                .text_color(tone(0xffffff))
                .into_any_element(),
        };
        let (widths, anchor) = (bar.widths.clone(), a.switcher.anchor.clone());
        let action = move |v: &mut Player, cx: &mut Context<Player>| v.tab_click(tab, cx);
        let item = div()
            .id(("top-tab", i))
            .role(Role::Tab)
            .aria_selected(tab == selected)
            .aria_label(if profile_button {
                format!(
                    "{caption}. {}",
                    crate::locale::tr(cx, "compose_settings_root_switch_profile_title", "Switch Profile")
                )
            } else {
                caption.to_owned()
            })
            .size_full()
            .rounded_full()
            .cursor_pointer()
            .focus_visible(|s| s.border_2().border_color(rgb(0xf5f7f8)))
            .child(
                div()
                    .absolute()
                    .left(px(grid.at((from + to - content) / 2.) - grid.at(from)))
                    .top(px(grid.whole((height - tall) / 2.)))
                    .w(px(content))
                    .h(px(tall))
                    .flex()
                    .items_center()
                    .gap(px(LABEL_GAP * grown))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_none()
                            .size(px(icon * grown))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(picture),
                    )
                    .child(
                        div()
                            .flex_none()
                            .relative()
                            .max_w(px(LABEL_WIDEST * grown))
                            .truncate()
                            .whitespace_nowrap()
                            .text_size(px(15.12 * grown))
                            .line_height(px(21.6 * grown))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tone(0xf5f7f8))
                            .opacity(labels)
                            .child(caption)
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        widths.borrow_mut()[i] = f32::from(bounds.size.width) / grown;
                                    },
                                    |_, (), _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            ),
                    ),
            )
            .when(profile_button, |item| {
                item.child(
                    canvas(move |bounds, _, _| anchor.set(bounds), |_, (), _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, _, _, cx| {
                        cx.stop_propagation();
                        v.app().switcher.open(Place::TopBar);
                        cx.notify();
                    }),
                )
            })
            // The pointer goes through `gestures`; this is the keyboard and assistive technology.
            .on_click(cx.listener(move |v, event: &gpui::ClickEvent, _, cx| {
                if event.is_keyboard() {
                    action(v, cx);
                }
            }))
            .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
                let key = event.keystroke.key.as_str();
                let modifiers = event.keystroke.modifiers;
                if event.is_held || modifiers.control || modifiers.platform || modifiers.alt {
                    return;
                }
                if profile_button && ((modifiers.shift && key == "enter") || key == "menu") {
                    cx.stop_propagation();
                    v.app().switcher.open(Place::TopBar);
                    cx.notify();
                } else if !modifiers.shift && key == "space" {
                    cx.stop_propagation();
                    action(v, cx);
                }
            }));
        let place = spatial::Place::Rail {
            chosen: tab == selected,
        };
        tabs = tabs.child(
            div()
                .absolute()
                .top_0()
                .left(px(grid.at(from)))
                .w(px(grid.at(to) - grid.at(from)))
                .h(px(height))
                .child(spatial::framed(item, format!("nav:{i}"), place, a, cx, action)),
        );
    }
    let track = track.child(tabs).child(gestures(bar, can_switch, cx));
    div()
        .id("top-navigation")
        .absolute()
        .top(px(10.))
        .left_0()
        .right_0()
        .h(px(height))
        .children(motion::next_frame(growing || frosting || glowing || sliding))
        .child(track)
}

/// `detectJellyTabGestures`: a press moves the pill under the pointer, a drag slides it, and the
/// release opens the tab under it. The pointer may leave the bar meanwhile.
fn gestures(bar: &Bar, can_switch: bool, cx: &Context<Player>) -> impl gpui::IntoElement {
    let track = bar.track.clone();
    let player = cx.weak_entity();
    canvas(
        move |bounds, window, _| {
            track.set(bounds);
            window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
        },
        move |_, hitbox, window, _| {
            let down = player.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                    let _ = down.update(cx, |v, cx| v.press_tabs(event.position, can_switch, cx));
                }
            });
            let moved = player.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() && moved.read_with(cx, |v, _| v.tabs_pressed()).unwrap_or(false) {
                    let held = event.pressed_button == Some(MouseButton::Left);
                    let _ = moved.update(cx, |v, cx| v.drag_tabs(event.position, held, cx));
                }
            });
            let player = player.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    let _ = player.update(cx, |v, cx| v.release_tabs(event.position, cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Player {
    fn tabs_pressed(&self) -> bool {
        self.desktop.as_ref().is_some_and(|a| a.topbar.press.is_some())
    }

    fn press_tabs(&mut self, at: Point<Pixels>, can_switch: bool, cx: &mut Context<Self>) {
        let bar = &mut self.app().topbar;
        let mut jelly = bar.jelly.borrow_mut();
        jelly.begin(f32::from(at.x - bar.track.get().left()));
        let last = jelly.goal() == (TABS.len() - 1) as f32;
        drop(jelly);
        let hold = (can_switch && last).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOLD).await;
                let _ = this.update(cx, |v, cx| {
                    let Some(a) = v.desktop.as_mut() else { return };
                    let Some(press) = a.topbar.press.as_mut() else {
                        return;
                    };
                    press.switching = true;
                    // The pill goes back to the selected tab.
                    a.topbar.jelly.borrow_mut().dragging = false;
                    a.switcher.open(Place::TopBar);
                    cx.notify();
                });
            })
        });
        self.app().topbar.press = Some(Press {
            at,
            switching: false,
            _hold: hold,
        });
        cx.notify();
    }

    fn drag_tabs(&mut self, at: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(press) = a.topbar.press.as_mut() else {
            return;
        };
        if !held {
            // The release went to another window.
            a.topbar.press = None;
            a.topbar.jelly.borrow_mut().dragging = false;
            a.switcher.held = None;
        } else if press.switching {
            if !a.switcher.hold(at) {
                return;
            }
        } else {
            let (dx, dy) = (f32::from(at.x - press.at.x), f32::from(at.y - press.at.y));
            if dx.hypot(dy) > SLOP {
                press._hold = None;
            }
            a.topbar.jelly.borrow_mut().drag(dx, dy);
        }
        cx.notify();
    }

    fn release_tabs(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(press) = a.topbar.press.take() else {
            return;
        };
        if press.switching {
            a.switcher.hold(at);
            let chosen = a.switcher.held.take();
            let profile = a
                .switcher
                .profiles
                .iter()
                .find(|p| Some(p.profile_index) == chosen)
                .cloned();
            if let Some(profile) = profile {
                self.choose_profile(profile, cx);
            }
        } else {
            let mut jelly = a.topbar.jelly.borrow_mut();
            jelly.drag(f32::from(at.x - press.at.x), f32::from(at.y - press.at.y));
            let index = jelly.finish();
            drop(jelly);
            self.tab_click(TABS[index].0, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn released_width_bands_and_labels() {
        for (window, labels, size) in [
            (720., 1., 448.),
            (1024., 0., 200.),
            (1024., 1., 456.),
            (1024., 0.5, 328.),
            (1920., 1., 464.),
        ] {
            assert_eq!(track_width(window, labels), size);
        }
        assert!(!expanded(NavBarStyle::Adaptive, true, true, false, false));
        assert!(expanded(NavBarStyle::Adaptive, true, true, true, false));
        assert!(expanded(NavBarStyle::Adaptive, false, true, false, false));
        assert!(!expanded(NavBarStyle::Compact, false, false, true, false));
        assert!(expanded(NavBarStyle::Expanded, true, true, false, false));
    }
    #[test]
    fn nothing_goes_back_while_the_bar_grows() {
        let places = |labels: f32| {
            let width = track_width(1_534., labels);
            let grid = Grid {
                left: (1_534. - width) / 2.,
                scale: 1.25,
            };
            let slot = (width - INSET * 2.) / 4.;
            [0., 1., 2., 3.].map(|i| ((grid.origin() + grid.at(INSET + slot * i)) * grid.scale).round())
        };
        let mut last = places(0.);
        for step in 1..=400 {
            let next = places(step as f32 / 400.);
            // The two on the left go left, the last one right, and the third stays in the middle.
            assert!(next[0] <= last[0] && next[1] <= last[1] && next[3] >= last[3]);
            assert!((next[2] - last[2]).abs() <= 1. && (next[2] - 959.).abs() <= 1.);
            last = next;
        }
    }
    #[test]
    fn disappearing_topbar_cancels_the_transient_press() {
        let mut bar = Bar::default();
        bar.jelly.get_mut().dragging = true;
        bar.press = Some(Press {
            at: Default::default(),
            switching: false,
            _hold: None,
        });
        bar.cancel_hidden_press();
        assert!(bar.press.is_none());
        assert!(!bar.jelly.get_mut().dragging);
    }
    #[test]
    fn the_glow_fades_out_at_its_reach() {
        assert_eq!(glow_at(0.), 1.);
        assert!((glow_at(-135.) - 0.43).abs() < 1e-4);
        assert_eq!(glow_at(301.), 0.);
        assert_eq!(blend(0x000000, 0xffffff, 0.5), 0x808080);
    }
}
